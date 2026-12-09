//! A photo that fills its space and can be looked at closely: the wheel
//! zooms where the pointer is, dragging moves the photo, and a
//! double-click goes between the whole photo and its actual size.
//!
//! How far it is zoomed is kept by the viewer, not by the widget, so it
//! can be reset for each photo, answer the zoom keys (which a text field
//! may need first), and tell when to load full resolution.

use std::f32::consts::FRAC_PI_2;
use std::time::{Duration, Instant};

use iced::advanced::image::{FilterMethod, Image};
use iced::advanced::layout::{Limits, Node};
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::mouse::{self, Cursor, ScrollDelta};
use iced::widget::image::Handle;
use iced::{Element, Event, Length, Point, Radians, Rectangle, Renderer, Size, Theme, Vector};

use crate::shortcuts::Shortcut;

/// At most this many screen pixels for one pixel of the photo.
const MAX_MAGNIFICATION: f32 = 4.0;
/// Each zoom key or wheel notch zooms by this much.
const STEP: f32 = 1.25;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// A press that moves less than this is a click, not a drag.
const CLICK_SLOP: f32 = 4.0;

/// How a photo is shown: whole, or closer around one of its points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    /// 1 shows the whole photo; 2 shows it twice as large.
    pub scale: f32,
    /// The point of the photo at the middle of the view, from 0 to 1
    /// across and down the photo as shown.
    pub x: f32,
    pub y: f32,
}

impl Zoom {
    /// The whole photo.
    pub const FIT: Self = Self {
        scale: 1.0,
        x: 0.5,
        y: 0.5,
    };

    #[must_use]
    pub fn is_closer(self) -> bool {
        self.scale > 1.0
    }
}

impl Default for Zoom {
    fn default() -> Self {
        Self::FIT
    }
}

/// A photo of `size` pixels, as shown, in a view at `bounds`.
#[derive(Clone, Copy, Debug)]
struct Frame {
    bounds: Rectangle,
    size: Size,
}

impl Frame {
    /// The scale at which the whole photo just fits.
    fn fit(self) -> f32 {
        (self.bounds.width / self.size.width).min(self.bounds.height / self.size.height)
    }

    fn max_scale(self) -> f32 {
        (MAX_MAGNIFICATION / self.fit()).max(1.0)
    }

    /// The zoom at which one pixel of the photo is one pixel on screen.
    fn actual_size(self) -> f32 {
        (1.0 / self.fit()).clamp(1.0, self.max_scale())
    }

    fn drawn(self, zoom: Zoom) -> Size {
        self.size * (self.fit() * zoom.scale)
    }

    /// Where the photo lies.
    fn rect(self, zoom: Zoom) -> Rectangle {
        let drawn = self.drawn(zoom);
        let center = self.bounds.center();
        Rectangle {
            x: center.x - zoom.x * drawn.width,
            y: center.y - zoom.y * drawn.height,
            width: drawn.width,
            height: drawn.height,
        }
    }

    /// `zoom` within bounds: no smaller than the whole photo, and never
    /// moved so far that an edge comes away from the side of the view.
    fn clamp(self, zoom: Zoom) -> Zoom {
        let scale = zoom.scale.clamp(1.0, self.max_scale());
        let drawn = self.drawn(Zoom { scale, ..zoom });
        let axis = |at: f32, drawn: f32, room: f32| {
            if drawn <= room {
                0.5
            } else {
                let half = room / drawn / 2.0;
                at.clamp(half, 1.0 - half)
            }
        };
        Zoom {
            scale,
            x: axis(zoom.x, drawn.width, self.bounds.width),
            y: axis(zoom.y, drawn.height, self.bounds.height),
        }
    }

    /// Zoomed to `scale`, keeping the point of the photo under `anchor` in
    /// place.
    fn zoomed(self, zoom: Zoom, scale: f32, anchor: Point) -> Zoom {
        let center = self.bounds.center();
        let before = self.drawn(zoom);
        let point = (
            zoom.x + (anchor.x - center.x) / before.width,
            zoom.y + (anchor.y - center.y) / before.height,
        );
        let scale = scale.clamp(1.0, self.max_scale());
        let after = self.drawn(Zoom { scale, ..zoom });
        self.clamp(Zoom {
            scale,
            x: point.0 - (anchor.x - center.x) / after.width,
            y: point.1 - (anchor.y - center.y) / after.height,
        })
    }

    /// Moved with the pointer by `delta`.
    fn panned(self, zoom: Zoom, delta: Vector) -> Zoom {
        let drawn = self.drawn(zoom);
        self.clamp(Zoom {
            x: zoom.x - delta.x / drawn.width,
            y: zoom.y - delta.y / drawn.height,
            ..zoom
        })
    }
}

/// The zoom after a zoom key, for a photo of `natural` pixels (before it
/// is turned) in a view at `bounds`; `None` for any other key.
#[must_use]
pub fn zoom_key(
    zoom: Zoom,
    shortcut: Shortcut,
    bounds: Rectangle,
    natural: Size,
    quarter_turns: u8,
) -> Option<Zoom> {
    let size = if quarter_turns % 2 == 1 {
        Size::new(natural.height, natural.width)
    } else {
        natural
    };
    let frame = Frame { bounds, size };
    let zoom = frame.clamp(zoom);
    let center = bounds.center();
    match shortcut {
        Shortcut::PictureZoomIn => Some(frame.zoomed(zoom, zoom.scale * STEP, center)),
        Shortcut::PictureZoomOut => Some(frame.zoomed(zoom, zoom.scale / STEP, center)),
        Shortcut::BestFit => Some(Zoom::FIT),
        Shortcut::OriginalSize => Some(frame.zoomed(zoom, frame.actual_size(), center)),
        _ => None,
    }
}

pub struct Picture<'a, Message> {
    handle: &'a Handle,
    /// The photo's size in pixels before it is turned; the handle's own
    /// size when unknown.
    natural: Option<Size>,
    quarter_turns: u8,
    zoom: Zoom,
    on_zoom: Box<dyn Fn(Zoom) -> Message + 'a>,
}

impl<Message> std::fmt::Debug for Picture<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("zoom", &self.zoom)
            .finish_non_exhaustive()
    }
}

impl<'a, Message> Picture<'a, Message> {
    pub fn new(
        handle: &'a Handle,
        natural: Option<Size>,
        quarter_turns: u8,
        zoom: Zoom,
        on_zoom: impl Fn(Zoom) -> Message + 'a,
    ) -> Self {
        Self {
            handle,
            natural,
            quarter_turns: quarter_turns % 4,
            zoom,
            on_zoom: Box::new(on_zoom),
        }
    }

    fn sideways(&self) -> bool {
        self.quarter_turns % 2 == 1
    }

    fn frame(&self, bounds: Rectangle, renderer: &Renderer) -> Frame {
        let natural = self.natural.unwrap_or_else(|| {
            <Renderer as iced::advanced::image::Renderer>::measure_image(renderer, self.handle)
                .map_or(Size::new(1.0, 1.0), |size| {
                    #[allow(clippy::cast_precision_loss)]
                    Size::new(size.width as f32, size.height as f32)
                })
        });
        let natural = Size::new(natural.width.max(1.0), natural.height.max(1.0));
        Frame {
            bounds,
            size: if self.sideways() {
                Size::new(natural.height, natural.width)
            } else {
                natural
            },
        }
    }
}

#[derive(Debug, Default)]
struct State {
    press: Option<Press>,
    last_click: Option<(Instant, Point)>,
}

#[derive(Clone, Copy, Debug)]
struct Press {
    at: Point,
    zoom: Zoom,
    moved: bool,
}

impl<Message> Widget<Message, Theme, Renderer> for Picture<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &Limits) -> Node {
        Node::new(limits.max())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let frame = self.frame(layout.bounds(), renderer);
        let zoom = frame.clamp(self.zoom);
        let state = tree.state.downcast_mut::<State>();
        let publish = |next: Zoom, shell: &mut Shell<'_, Message>| {
            if next != self.zoom {
                shell.publish((self.on_zoom)(next));
            }
            shell.capture_event();
        };
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(at) = cursor.position_over(frame.bounds) {
                    state.press = Some(Press {
                        at,
                        zoom,
                        moved: false,
                    });
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some(press) = &mut state.press {
                    let delta = *position - press.at;
                    if !press.moved && delta.x.hypot(delta.y) < CLICK_SLOP {
                        return;
                    }
                    press.moved = true;
                    if press.zoom.is_closer() {
                        let next = frame.panned(press.zoom, delta);
                        publish(next, shell);
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let Some(press) = state.press.take() else {
                    return;
                };
                if press.moved {
                    shell.capture_event();
                    return;
                }
                let now = Instant::now();
                let double = state.last_click.is_some_and(|(at, point)| {
                    now.duration_since(at) < DOUBLE_CLICK
                        && point.distance(press.at) < CLICK_SLOP * 2.0
                });
                if double {
                    state.last_click = None;
                    let next = if zoom.is_closer() {
                        Zoom::FIT
                    } else {
                        frame.zoomed(zoom, frame.actual_size().max(2.0), press.at)
                    };
                    publish(next, shell);
                } else {
                    state.last_click = Some((now, press.at));
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(at) = cursor.position_over(frame.bounds) else {
                    return;
                };
                let notches = match delta {
                    ScrollDelta::Lines { y, .. } => *y,
                    ScrollDelta::Pixels { y, .. } => *y / 60.0,
                };
                if notches != 0.0 {
                    let next = frame.zoomed(zoom, zoom.scale * STEP.powf(notches), at);
                    publish(next, shell);
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        let closer = state
            .press
            .map_or(self.zoom, |press| press.zoom)
            .is_closer();
        if !closer || !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        if state.press.is_some_and(|press| press.moved) {
            mouse::Interaction::Grabbing
        } else {
            mouse::Interaction::Grab
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: Cursor,
        _viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::image::Renderer as _;
        let bounds = layout.bounds();
        let frame = self.frame(bounds, renderer);
        let shown = frame.rect(frame.clamp(self.zoom));
        // Drawn unturned about the same centre, then turned.
        let center = shown.center();
        let (width, height) = if self.sideways() {
            (shown.height, shown.width)
        } else {
            (shown.width, shown.height)
        };
        let drawn = Rectangle {
            x: center.x - width / 2.0,
            y: center.y - height / 2.0,
            width,
            height,
        };
        let image = Image {
            rotation: Radians(f32::from(self.quarter_turns) * FRAC_PI_2),
            filter_method: if self.zoom.scale * frame.fit() >= 2.0 {
                FilterMethod::Nearest
            } else {
                FilterMethod::Linear
            },
            ..Image::new(self.handle.clone())
        };
        renderer.with_layer(bounds, |renderer| {
            renderer.draw_image(image, drawn, bounds);
        });
    }
}

impl<'a, Message: 'a> From<Picture<'a, Message>> for Element<'a, Message> {
    fn from(picture: Picture<'a, Message>) -> Self {
        Element::new(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Frame {
        Frame {
            bounds: Rectangle::new(Point::ORIGIN, Size::new(1000.0, 500.0)),
            size: Size::new(4000.0, 3000.0),
        }
    }

    #[test]
    fn the_whole_photo_fits_and_sits_in_the_middle() {
        let frame = frame();
        let rect = frame.rect(Zoom::FIT);
        assert!((rect.height - 500.0).abs() < 0.01);
        assert!((rect.center_x() - 500.0).abs() < 0.01);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let frame = frame();
        let anchor = Point::new(600.0, 300.0);
        let before = frame.rect(Zoom::FIT);
        let zoomed = frame.zoomed(Zoom::FIT, 3.0, anchor);
        let after = frame.rect(zoomed);
        let across = |rect: Rectangle| (anchor.x - rect.x) / rect.width;
        let down = |rect: Rectangle| (anchor.y - rect.y) / rect.height;
        assert!((across(before) - across(after)).abs() < 1e-4);
        assert!((down(before) - down(after)).abs() < 1e-4);
    }

    #[test]
    fn a_zoomed_photo_never_leaves_an_edge_inside_the_view() {
        let frame = frame();
        let zoomed = frame.zoomed(Zoom::FIT, 4.0, frame.bounds.center());
        let far = frame.panned(zoomed, Vector::new(100_000.0, -100_000.0));
        let rect = frame.rect(far);
        assert!(rect.x <= 0.01 && rect.y + rect.height >= 499.99);
    }

    #[test]
    fn zoom_stops_at_its_bounds() {
        let frame = frame();
        assert_eq!(
            frame
                .clamp(Zoom {
                    scale: 0.2,
                    ..Zoom::FIT
                })
                .scale,
            1.0
        );
        let most = frame.clamp(Zoom {
            scale: 1e6,
            ..Zoom::FIT
        });
        assert!((most.scale * frame.fit() - MAX_MAGNIFICATION).abs() < 1e-3);
    }
}
