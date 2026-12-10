//! Turns image files into pixels, orientation applied.
//!
//! Pure-Rust decoders handle JPEG, PNG, WebP, GIF, TIFF and JPEG XL. RAW
//! files show their embedded preview. HEIF and AVIF need the libheif C
//! library and are decoded by the media worker (see `worker.rs`), so that a
//! malformed file can at worst crash a helper, never MediaNest.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use image::imageops;
use image::{DynamicImage, ImageReader, Limits, RgbaImage};
use medianest_core::{Format, PathBytes};
use serde::{Deserialize, Serialize};

use crate::jpeg;
use crate::worker::{Isolation, Reply, Request, WorkerError};

/// Largest image MediaNest will decode, in pixels.
pub const MAX_PIXELS: u64 = 250_000_000;

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("could not read the file: {0}")]
    Io(#[from] std::io::Error),
    #[error("the image is damaged or uses an unsupported variant: {0}")]
    Corrupt(String),
    #[error("the image is too large to open ({0} megapixels)")]
    TooLarge(u64),
    #[error("{0} images cannot be displayed")]
    Unsupported(&'static str),
    #[error(transparent)]
    Worker(#[from] WorkerError),
}

/// How large a decoded image needs to be. Decoders may return more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Size {
    /// Full resolution.
    Full,
    /// At least this many pixels on the shorter side, for cropped thumbnails.
    ShortSide(u32),
    /// At least this many pixels on the longer side, for previews.
    LongSide(u32),
}

impl Size {
    /// Whether an image of this size already satisfies the request.
    #[must_use]
    pub fn fits(self, width: u32, height: u32) -> bool {
        match self {
            Self::Full => true,
            Self::ShortSide(target) => width.min(height) >= target,
            Self::LongSide(target) => width.max(height) >= target,
        }
    }
}

/// Applies an EXIF orientation (1-8) to an image.
#[must_use]
pub fn orient(image: DynamicImage, orientation: u8) -> DynamicImage {
    match orientation {
        2 => image.fliph(),
        3 => image.rotate180(),
        4 => image.flipv(),
        5 => image.rotate90().fliph(),
        6 => image.rotate90(),
        7 => image.rotate270().fliph(),
        8 => image.rotate270(),
        _ => image,
    }
}

/// Scales an image down so its shorter side is `short`, keeping the aspect ratio.
#[must_use]
pub fn shrink_short_side(image: &RgbaImage, short: u32) -> RgbaImage {
    let (width, height) = image.dimensions();
    let current = width.min(height);
    if current <= short {
        return image.clone();
    }
    let scale = f64::from(short) / f64::from(current);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (new_w, new_h) = (
        ((f64::from(width) * scale).round() as u32).max(1),
        ((f64::from(height) * scale).round() as u32).max(1),
    );
    shrink(image, new_w, new_h)
}

/// Scales an image down so its longer side is at most `long`.
#[must_use]
pub fn shrink_long_side(image: &RgbaImage, long: u32) -> RgbaImage {
    let (width, height) = image.dimensions();
    let current = width.max(height);
    if current <= long {
        return image.clone();
    }
    let scale = f64::from(long) / f64::from(current);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (new_w, new_h) = (
        ((f64::from(width) * scale).round() as u32).max(1),
        ((f64::from(height) * scale).round() as u32).max(1),
    );
    shrink(image, new_w, new_h)
}

/// Scales an image down by averaging the pixels each new pixel covers. Unlike
/// a filtered resize it keeps no buffer beyond the result, where a filtered
/// resize of a camera photo holds about 100 MB while it works.
#[must_use]
pub fn shrink(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    imageops::thumbnail(image, width, height)
}

fn check_pixels(width: u32, height: u32) -> Result<(), DecodeError> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_PIXELS {
        return Err(DecodeError::TooLarge(pixels / 1_000_000));
    }
    Ok(())
}

/// Decodes JPEG bytes, using DCT scaling to skip work when less is needed.
pub fn decode_jpeg(reader: impl Read, size: Size) -> Result<DynamicImage, DecodeError> {
    let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(reader));
    decoder
        .read_info()
        .map_err(|error| DecodeError::Corrupt(error.to_string()))?;
    let info = decoder
        .info()
        .ok_or_else(|| DecodeError::Corrupt("missing frame header".into()))?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    check_pixels(width, height)?;
    let request = match size {
        Size::Full => None,
        Size::ShortSide(target) => {
            let scale = f64::from(target) / f64::from(width.min(height).max(1));
            Some(scale)
        }
        Size::LongSide(target) => Some(f64::from(target) / f64::from(width.max(height).max(1))),
    };
    if let Some(scale) = request.filter(|scale| *scale < 1.0) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (w, h) = (
            (f64::from(width) * scale).ceil().max(1.0) as u16,
            (f64::from(height) * scale).ceil().max(1.0) as u16,
        );
        decoder
            .scale(w, h)
            .map_err(|error| DecodeError::Corrupt(error.to_string()))?;
    }
    let pixels = decoder
        .decode()
        .map_err(|error| DecodeError::Corrupt(error.to_string()))?;
    let info = decoder
        .info()
        .ok_or_else(|| DecodeError::Corrupt("missing frame header".into()))?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    let corrupt = || DecodeError::Corrupt("pixel data does not match the frame size".into());
    Ok(match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => {
            DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, pixels).ok_or_else(corrupt)?)
        }
        jpeg_decoder::PixelFormat::L16 => {
            let samples: Vec<u16> = pixels
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .collect();
            DynamicImage::ImageLuma16(
                image::ImageBuffer::from_raw(w, h, samples).ok_or_else(corrupt)?,
            )
        }
        jpeg_decoder::PixelFormat::RGB24 => {
            DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, pixels).ok_or_else(corrupt)?)
        }
        jpeg_decoder::PixelFormat::CMYK32 => {
            let rgb: Vec<u8> = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|cmyk| {
                    let k = u16::from(cmyk[3]);
                    [cmyk[0], cmyk[1], cmyk[2]].map(|channel| {
                        u8::try_from(u16::from(channel) * k / 255).unwrap_or(u8::MAX)
                    })
                })
                .collect();
            DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, rgb).ok_or_else(corrupt)?)
        }
    })
}

fn decode_with_image_crate(path: &Path) -> Result<DynamicImage, DecodeError> {
    let mut reader = ImageReader::open(path)?
        .with_guessed_format()
        .map_err(DecodeError::Io)?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(2 * 1024 * 1024 * 1024);
    limits.max_image_width = Some(65_535);
    limits.max_image_height = Some(65_535);
    reader.limits(limits);
    let (width, height) = reader
        .into_dimensions()
        .map_err(|error| DecodeError::Corrupt(error.to_string()))?;
    check_pixels(width, height)?;
    let mut reader = ImageReader::open(path)?
        .with_guessed_format()
        .map_err(DecodeError::Io)?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(2 * 1024 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|error| DecodeError::Corrupt(error.to_string()))
}

fn decode_jxl(path: &Path) -> Result<DynamicImage, DecodeError> {
    let decoder = jxl_oxide::integration::JxlDecoder::new(BufReader::new(File::open(path)?))
        .map_err(|error| DecodeError::Corrupt(error.to_string()))?;
    DynamicImage::from_decoder(decoder).map_err(|error| DecodeError::Corrupt(error.to_string()))
}

/// Size of a JPEG XL image as displayed, from its header.
#[must_use]
pub fn jxl_size(path: &Path) -> Option<(u32, u32)> {
    let image = jxl_oxide::JxlImage::builder().open(path).ok()?;
    Some((image.width(), image.height()))
}

fn decode_raw_preview(path: &Path, size: Size) -> Result<DynamicImage, DecodeError> {
    let data = std::fs::read(path)?;
    let preview = jpeg::largest_embedded(&data).ok_or(DecodeError::Unsupported(
        "RAW files without an embedded preview",
    ))?;
    decode_jpeg(&data[preview.offset..], size)
}

/// Decodes HEIF or AVIF with libheif in this process. Only the media worker
/// calls this.
pub(crate) fn decode_heif(path: &Path) -> Result<RgbaImage, DecodeError> {
    use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma};
    let name = path
        .to_str()
        .ok_or_else(|| DecodeError::Corrupt("path is not valid UTF-8".into()))?;
    let library = LibHeif::new();
    let context = HeifContext::read_from_file(name)
        .map_err(|error| DecodeError::Corrupt(error.to_string()))?;
    let handle = context
        .primary_image_handle()
        .map_err(|error| DecodeError::Corrupt(error.to_string()))?;
    check_pixels(handle.width(), handle.height())?;
    let decoded = library
        .decode(&handle, ColorSpace::Rgb(RgbChroma::Rgba), None)
        .map_err(|error| DecodeError::Corrupt(error.to_string()))?;
    let planes = decoded.planes();
    let plane = planes
        .interleaved
        .ok_or_else(|| DecodeError::Corrupt("no interleaved plane".into()))?;
    let (width, height) = (plane.width, plane.height);
    let row = usize::try_from(width).map_err(|_| DecodeError::TooLarge(0))? * 4;
    let mut pixels = Vec::with_capacity(row * usize::try_from(height).unwrap_or(0));
    for line in plane
        .data
        .chunks(plane.stride)
        .take(usize::try_from(height).unwrap_or(0))
    {
        pixels.extend_from_slice(
            line.get(..row)
                .ok_or_else(|| DecodeError::Corrupt("short row".into()))?,
        );
    }
    RgbaImage::from_raw(width, height, pixels)
        .ok_or_else(|| DecodeError::Corrupt("pixel size mismatch".into()))
}

/// Scales a decoded image down to what `size` asks for.
pub(crate) fn fit(image: RgbaImage, size: Size) -> RgbaImage {
    match size {
        Size::Full => image,
        Size::ShortSide(target) => shrink_short_side(&image, target),
        Size::LongSide(target) => shrink_long_side(&image, target),
    }
}

/// Decodes images of every supported format.
#[derive(Clone, Debug)]
pub struct Decoder {
    isolation: Isolation,
}

impl Decoder {
    /// A decoder that runs libheif where `isolation` says.
    #[must_use]
    pub fn new(isolation: Isolation) -> Self {
        Self { isolation }
    }

    /// Decodes an image with its orientation applied.
    ///
    /// `orientation` is the EXIF orientation recorded in the catalog. Formats
    /// whose decoders orient by themselves (HEIF, AVIF, JPEG XL) are stored
    /// with orientation 1, so they are never rotated twice.
    pub fn decode(
        &self,
        path: &Path,
        format: Format,
        orientation: u8,
        size: Size,
    ) -> Result<RgbaImage, DecodeError> {
        let decoded = match format {
            Format::Jpeg => decode_jpeg(File::open(path)?, size)?,
            Format::Png | Format::Webp | Format::Gif | Format::Tiff => {
                decode_with_image_crate(path)?
            }
            Format::Jxl => decode_jxl(path)?,
            Format::Heic | Format::Avif => {
                let request = Request::DecodeHeif {
                    path: PathBytes::from_path(path),
                    size,
                };
                match self.isolation.run(request)? {
                    Reply::Images(mut images) if images.len() == 1 => {
                        DynamicImage::ImageRgba8(images.remove(0))
                    }
                    _ => return Err(DecodeError::Corrupt("unexpected worker reply".into())),
                }
            }
            format if format.is_raw() => decode_raw_preview(path, size)?,
            _ => return Err(DecodeError::Unsupported("Video")),
        };
        Ok(orient(decoded, orientation).into_rgba8())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_jpeg(path: &Path, width: u32, height: u32) {
        let image = RgbaImage::from_fn(width, height, |x, y| {
            image::Rgba([
                u8::try_from(x % 256).unwrap_or(0),
                u8::try_from(y % 256).unwrap_or(0),
                128,
                255,
            ])
        });
        DynamicImage::ImageRgba8(image)
            .to_rgb8()
            .save_with_format(path, image::ImageFormat::Jpeg)
            .expect("save");
    }

    #[test]
    fn jpeg_scaled_decode_satisfies_request_cheaply() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("big.jpg");
        write_jpeg(&path, 1600, 1200);
        let decoder = Decoder::new(Isolation::InProcess);
        let thumb = decoder
            .decode(&path, Format::Jpeg, 1, Size::ShortSide(300))
            .expect("decode");
        assert!(
            thumb.height() >= 300 && thumb.height() <= 600,
            "got {}x{}",
            thumb.width(),
            thumb.height()
        );
        let full = decoder
            .decode(&path, Format::Jpeg, 1, Size::Full)
            .expect("decode");
        assert_eq!(full.dimensions(), (1600, 1200));
    }

    #[test]
    fn orientation_rotates_dimensions() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("wide.jpg");
        write_jpeg(&path, 64, 32);
        let decoder = Decoder::new(Isolation::InProcess);
        for (orientation, expected) in [
            (1, (64, 32)),
            (3, (64, 32)),
            (6, (32, 64)),
            (8, (32, 64)),
            (5, (32, 64)),
        ] {
            let image = decoder
                .decode(&path, Format::Jpeg, orientation, Size::Full)
                .expect("decode");
            assert_eq!(image.dimensions(), expected, "orientation {orientation}");
        }
    }

    #[test]
    fn raw_files_use_their_largest_preview() {
        let dir = tempfile::tempdir().expect("tempdir");
        let jpeg_path = dir.path().join("preview.jpg");
        write_jpeg(&jpeg_path, 300, 200);
        let mut raw = b"II*\0 fake raw header ".to_vec();
        raw.extend(std::fs::read(&jpeg_path).expect("read"));
        raw.extend_from_slice(b" sensor data");
        let raw_path = dir.path().join("photo.nef");
        std::fs::write(&raw_path, raw).expect("write");
        let image = Decoder::new(Isolation::InProcess)
            .decode(&raw_path, Format::Nef, 6, Size::Full)
            .expect("decode");
        assert_eq!(image.dimensions(), (200, 300));
    }

    #[test]
    fn corrupt_files_fail_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("broken.jpg");
        std::fs::write(&path, b"\xff\xd8\xff\xe0 not really").expect("write");
        assert!(
            Decoder::new(Isolation::InProcess)
                .decode(&path, Format::Jpeg, 1, Size::Full)
                .is_err()
        );
        let png = dir.path().join("broken.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nnope").expect("write");
        assert!(
            Decoder::new(Isolation::InProcess)
                .decode(&png, Format::Png, 1, Size::Full)
                .is_err()
        );
    }
}
