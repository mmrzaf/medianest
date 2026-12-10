//! Where a video's frames are drawn: a texture per player that each new
//! frame is written into, and a small shader that turns its luma and chroma
//! into color and fits the picture to the space it is given.
//!
//! A frame is never an image of its own. Images in iced are uploaded once
//! and cached by identity, and large ones are uploaded in the background,
//! drawing nothing until they arrive; a video made of them flickers.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use iced::mouse::Cursor;
use iced::widget::shader::{self, Viewport};
use iced::{Rectangle, wgpu};
use medianest_service::media::player::{Colors, Frame, Matrix};

/// A video frame to show, and which player it belongs to.
#[derive(Clone, Debug)]
pub struct Shown {
    surface: u64,
    serial: u64,
    frame: Arc<Frame>,
}

/// One player's place on the GPU. Each player takes a new one.
#[derive(Debug)]
pub struct Surface {
    id: u64,
    serial: u64,
    shown: Option<Shown>,
}

impl Surface {
    #[must_use]
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            serial: 0,
            shown: None,
        }
    }

    pub fn show(&mut self, frame: Frame) {
        self.serial += 1;
        self.shown = Some(Shown {
            surface: self.id,
            serial: self.serial,
            frame: Arc::new(frame),
        });
    }

    #[must_use]
    pub fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }
}

impl Default for Surface {
    fn default() -> Self {
        Self::new()
    }
}

impl<Message> shader::Program<Message> for Shown {
    type State = ();
    type Primitive = Primitive;

    fn draw(&self, _state: &(), _cursor: Cursor, _bounds: Rectangle) -> Primitive {
        Primitive(self.clone())
    }
}

#[derive(Debug)]
pub struct Primitive(Shown);

impl shader::Primitive for Primitive {
    type Pipeline = Pipeline;

    fn prepare(
        &self,
        pipeline: &mut Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
        let Shown {
            surface,
            serial,
            frame,
        } = &self.0;
        let size = (frame.width, frame.height);
        let target = pipeline
            .targets
            .entry(*surface)
            .and_modify(|target| {
                if target.size != size {
                    *target = Target::new(device, &pipeline.layout, &pipeline.sampler, size);
                }
            })
            .or_insert_with(|| Target::new(device, &pipeline.layout, &pipeline.sampler, size));
        target.used = true;
        if target.serial != *serial {
            target.serial = *serial;
            write_plane(
                queue,
                &target.luma,
                &frame.luma,
                frame.width,
                frame.height,
                1,
            );
            write_plane(
                queue,
                &target.chroma,
                &frame.chroma,
                frame.chroma_width(),
                frame.chroma_height(),
                2,
            );
        }
        let uniforms = uniforms(
            fitted(*bounds, frame.width, frame.height),
            frame.colors,
            pipeline.linear,
        );
        let bytes: Vec<u8> = uniforms
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect();
        queue.write_buffer(&target.uniforms, 0, &bytes);
    }

    fn draw(&self, pipeline: &Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some(target) = pipeline.targets.get(&self.0.surface) else {
            return true;
        };
        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, &target.bind_group, &[]);
        render_pass.draw(0..4, 0..1);
        true
    }
}

/// What every video surface shares, and each one's textures.
#[derive(Debug)]
pub struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// The window stores linear light, so colors are converted on the way.
    linear: bool,
    targets: HashMap<u64, Target>,
}

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("video"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("video"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("video"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("video"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("video"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            pipeline,
            layout,
            sampler,
            linear: format.is_srgb(),
            targets: HashMap::new(),
        }
    }

    /// Lets go of the textures of players no longer on screen.
    fn trim(&mut self) {
        self.targets
            .retain(|_, target| std::mem::take(&mut target.used));
    }
}

#[derive(Debug)]
struct Target {
    size: (u32, u32),
    serial: u64,
    used: bool,
    luma: wgpu::Texture,
    chroma: wgpu::Texture,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl Target {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        (width, height): (u32, u32),
    ) -> Self {
        let texture = |label, width: u32, height: u32, format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let luma = texture("video luma", width, height, wgpu::TextureFormat::R8Unorm);
        let chroma = texture(
            "video chroma",
            width.div_ceil(2),
            height.div_ceil(2),
            wgpu::TextureFormat::Rg8Unorm,
        );
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("video"),
            size: UNIFORMS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let luma_view = luma.create_view(&wgpu::TextureViewDescriptor::default());
        let chroma_view = chroma.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("video"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&luma_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&chroma_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        Self {
            size: (width, height),
            serial: 0,
            used: true,
            luma,
            chroma,
            uniforms,
            bind_group,
        }
    }
}

fn write_plane(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    bytes: &[u8],
    width: u32,
    height: u32,
    bytes_per_pixel: u32,
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * bytes_per_pixel),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

/// Four rows of four: the picture's corners in the drawing area's own
/// coordinates (from -1 to 1), the three rows that turn luma, chroma and
/// one into red, green and blue, and whether to convert to linear light.
const UNIFORMS: usize = 20;
const UNIFORMS_BYTES: u64 = (UNIFORMS * 4) as u64;

/// The largest rectangle of the frame's shape inside `bounds`, centered,
/// as left, top, right and bottom from -1 to 1 within `bounds`.
fn fitted(bounds: Rectangle, width: u32, height: u32) -> [f32; 4] {
    #[allow(clippy::cast_precision_loss)]
    let aspect = width.max(1) as f32 / height.max(1) as f32;
    let fits_width = bounds.width / bounds.height.max(1.0) < aspect;
    let (x, y) = if fits_width {
        (1.0, bounds.width / aspect / bounds.height.max(1.0))
    } else {
        (bounds.height * aspect / bounds.width.max(1.0), 1.0)
    };
    [-x, y, x, -y]
}

/// The uniforms for a frame: where it goes, and its color conversion as an
/// affine map from stored luma and chroma (from 0 to 1) to red, green and
/// blue.
fn uniforms(rect: [f32; 4], colors: Colors, linear: bool) -> [f32; UNIFORMS] {
    let rows = conversion(colors);
    let mut values = [0.0; UNIFORMS];
    values[..4].copy_from_slice(&rect);
    for (index, row) in rows.iter().enumerate() {
        values[4 + index * 4..8 + index * 4].copy_from_slice(row);
    }
    values[16] = if linear { 1.0 } else { 0.0 };
    values
}

/// Rows mapping `(luma, blue chroma, red chroma, 1)` to red, green, blue.
fn conversion(colors: Colors) -> [[f32; 4]; 3] {
    let (red, blue) = match colors.matrix {
        Matrix::Bt601 => (0.299, 0.114),
        Matrix::Bt709 => (0.2126, 0.0722),
        Matrix::Bt2020 => (0.2627, 0.0593),
    };
    let green = 1.0 - red - blue;
    // Stored value × scale + offset gives luma from 0 to 1 and chroma from
    // -0.5 to 0.5.
    let (luma_scale, luma_offset, chroma_scale, chroma_offset) = if colors.full_range {
        (1.0, 0.0, 1.0, -128.0 / 255.0)
    } else {
        (255.0 / 219.0, -16.0 / 219.0, 255.0 / 224.0, -128.0 / 224.0)
    };
    let red_from_red = 2.0 * (1.0 - red);
    let blue_from_blue = 2.0 * (1.0 - blue);
    let green_from_blue = 2.0 * blue * (1.0 - blue) / green;
    let green_from_red = 2.0 * red * (1.0 - red) / green;
    [
        [
            luma_scale,
            0.0,
            red_from_red * chroma_scale,
            luma_offset + red_from_red * chroma_offset,
        ],
        [
            luma_scale,
            -green_from_blue * chroma_scale,
            -green_from_red * chroma_scale,
            luma_offset - (green_from_blue + green_from_red) * chroma_offset,
        ],
        [
            luma_scale,
            blue_from_blue * chroma_scale,
            0.0,
            luma_offset + blue_from_blue * chroma_offset,
        ],
    ]
}

const SHADER: &str = r"
struct Uniforms {
    rect: vec4<f32>,
    red: vec4<f32>,
    green: vec4<f32>,
    blue: vec4<f32>,
    linear: vec4<f32>,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var luma: texture_2d<f32>;
@group(0) @binding(2) var chroma: texture_2d<f32>;
@group(0) @binding(3) var picture: sampler;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Corner {
    let uv = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    var corner: Corner;
    corner.position = vec4<f32>(
        mix(uniforms.rect.x, uniforms.rect.z, uv.x),
        mix(uniforms.rect.y, uniforms.rect.w, uv.y),
        0.0,
        1.0,
    );
    corner.uv = uv;
    return corner;
}

fn to_linear(color: vec3<f32>) -> vec3<f32> {
    let low = color / 12.92;
    let high = pow((color + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, color <= vec3<f32>(0.04045));
}

@fragment
fn fragment(corner: Corner) -> @location(0) vec4<f32> {
    let stored = vec4<f32>(
        textureSample(luma, picture, corner.uv).r,
        textureSample(chroma, picture, corner.uv).rg,
        1.0,
    );
    var color = clamp(
        vec3<f32>(dot(uniforms.red, stored), dot(uniforms.green, stored), dot(uniforms.blue, stored)),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    if (uniforms.linear.x > 0.5) {
        color = to_linear(color);
    }
    return vec4<f32>(color, 1.0);
}
";

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(colors: Colors, stored: [u8; 3]) -> [f32; 3] {
        let input = [
            f32::from(stored[0]) / 255.0,
            f32::from(stored[1]) / 255.0,
            f32::from(stored[2]) / 255.0,
            1.0,
        ];
        conversion(colors).map(|row| row.iter().zip(input).map(|(a, b)| a * b).sum())
    }

    fn close(found: [f32; 3], expected: [f32; 3]) -> bool {
        found
            .iter()
            .zip(expected)
            .all(|(found, expected)| (found - expected).abs() < 0.01)
    }

    #[test]
    fn broadcast_range_black_white_and_red_convert_exactly() {
        let colors = Colors {
            matrix: Matrix::Bt709,
            full_range: false,
        };
        assert!(close(rgb(colors, [16, 128, 128]), [0.0, 0.0, 0.0]));
        assert!(close(rgb(colors, [235, 128, 128]), [1.0, 1.0, 1.0]));
        // Pure red in BT.709 broadcast range.
        assert!(close(rgb(colors, [63, 102, 240]), [1.0, 0.0, 0.0]));
    }

    #[test]
    fn full_range_grey_stays_grey() {
        let colors = Colors {
            matrix: Matrix::Bt601,
            full_range: true,
        };
        assert!(close(rgb(colors, [128, 128, 128]), [0.502, 0.502, 0.502]));
    }

    #[test]
    fn the_shader_is_valid() {
        use wgpu::naga::valid::{Capabilities, ValidationFlags, Validator};
        let module = wgpu::naga::front::wgsl::parse_str(SHADER).expect("parses");
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .expect("validates");
    }

    #[test]
    fn pictures_keep_their_shape_inside_any_area() {
        let wide = Rectangle::new(iced::Point::ORIGIN, iced::Size::new(400.0, 100.0));
        assert_eq!(fitted(wide, 200, 100), [-0.5, 1.0, 0.5, -1.0]);
        let tall = Rectangle::new(iced::Point::ORIGIN, iced::Size::new(100.0, 400.0));
        assert_eq!(fitted(tall, 200, 100), [-1.0, 0.125, 1.0, -0.125]);
    }
}
