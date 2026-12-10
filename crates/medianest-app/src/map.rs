//! A map of where photos were taken: tiles when online maps are on, the
//! outlines of land when not, and photos as markers on top. Drag to move,
//! scroll or double-click to zoom.
//!
//! Positions are in Web Mercator "world" coordinates, both from 0 to 1, so
//! the same numbers serve every zoom level.

use std::f64::consts::PI;
use std::time::{Duration, Instant};

use iced::advanced::image::{FilterMethod, Image};
use iced::advanced::layout::{Limits, Node};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::svg::Svg;
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::mouse::{self, Cursor, ScrollDelta};
use iced::{
    Border, Color, Element, Event, Length, Padding, Point, Rectangle, Renderer, Shadow, Size,
    Theme, Vector,
};

use crate::card::Picture;
use crate::grid::{draw_cover, label};
use crate::icons;
use crate::land;
use crate::theme::{self, size};
use crate::tiles::{self, TileId, Tiles};

/// How far out and in the map goes.
pub const MIN_ZOOM: f64 = 1.0;
pub const MAX_ZOOM: f64 = 18.0;
/// The edge of a marker, in pixels.
pub const MARKER: f32 = 56.0;
/// Markers closer than this, in pixels, become one.
pub const CLUSTER_DISTANCE: f64 = 64.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// A press that moves less than this is a click, not a drag.
const CLICK_SLOP: f32 = 4.0;
/// Tile levels looked through for a coarser stand-in.
const STAND_IN_LEVELS: u8 = 5;

/// What part of the world is shown, and how closely.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// The centre, in world coordinates.
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            x: 0.5,
            y: 0.4,
            zoom: 2.0,
        }
    }
}

impl Camera {
    /// The world's width in pixels at this zoom.
    #[must_use]
    pub fn world(&self) -> f64 {
        f64::from(tiles::SIZE) * self.zoom.exp2()
    }

    /// Where a world point falls in `bounds`, taking the copy of the world
    /// nearest the centre.
    fn to_screen(self, x: f64, y: f64, bounds: Rectangle) -> Point {
        let world = self.world();
        let dx = (x - self.x + 0.5).rem_euclid(1.0) - 0.5;
        let center = bounds.center();
        #[allow(clippy::cast_possible_truncation)]
        Point::new(
            center.x + (dx * world) as f32,
            center.y + ((y - self.y) * world) as f32,
        )
    }

    /// The world point under a screen point.
    fn to_world(self, point: Point, bounds: Rectangle) -> (f64, f64) {
        let world = self.world();
        let center = bounds.center();
        (
            self.x + f64::from(point.x - center.x) / world,
            self.y + f64::from(point.y - center.y) / world,
        )
    }

    /// Kept inside the world: wrapped east and west, stopped at the poles.
    #[must_use]
    pub fn settled(mut self) -> Self {
        self.zoom = self.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.x = self.x.rem_euclid(1.0);
        self.y = self.y.clamp(0.0, 1.0);
        self
    }

    /// Zoomed to `zoom`, keeping the world point under `anchor` in place.
    fn zoomed_at(&self, zoom: f64, anchor: Point, bounds: Rectangle) -> Self {
        let (x, y) = self.to_world(anchor, bounds);
        let next = Self {
            zoom: zoom.clamp(MIN_ZOOM, MAX_ZOOM),
            ..*self
        };
        let (moved_x, moved_y) = next.to_world(anchor, bounds);
        Self {
            x: next.x + x - moved_x,
            y: next.y + y - moved_y,
            ..next
        }
        .settled()
    }

    /// The camera that shows every point inside the part of a map of
    /// `size` that `room` leaves clear, where nothing floats over it, no
    /// closer than `max_zoom`.
    #[must_use]
    pub fn framing(
        points: &[(f64, f64)],
        size: Size,
        room: Padding,
        max_zoom: f64,
    ) -> Option<Self> {
        let (&(first_x, first_y), rest) = points.split_first()?;
        let (mut west, mut east, mut north, mut south) = (first_x, first_x, first_y, first_y);
        for &(x, y) in rest {
            west = west.min(x);
            east = east.max(x);
            north = north.min(y);
            south = south.max(y);
        }
        let clear =
            |extent: f32, before: f32, after: f32| f64::from((extent - before - after).max(80.0));
        let fit = |span: f64, clear: f64| {
            if span > 0.0 {
                (clear / (span * f64::from(tiles::SIZE))).log2()
            } else {
                max_zoom
            }
        };
        let zoom = fit(east - west, clear(size.width, room.left, room.right))
            .min(fit(
                south - north,
                clear(size.height, room.top, room.bottom),
            ))
            .clamp(MIN_ZOOM, max_zoom);
        // The clear part's centre lies off the map's centre by half the
        // difference of the room on either side.
        let world = f64::from(tiles::SIZE) * zoom.exp2();
        Some(Self {
            x: (west + east) / 2.0 - f64::from(room.left - room.right) / 2.0 / world,
            y: (north + south) / 2.0 - f64::from(room.top - room.bottom) / 2.0 / world,
            zoom,
        })
    }

    /// The tiles that cover a map of `size`, from the centre out.
    #[must_use]
    pub fn tiles(&self, size: Size) -> Vec<TileId> {
        let level = tile_level(self.zoom);
        let count = 1u32 << level;
        let tile = f64::from(tiles::SIZE) * (self.zoom - f64::from(level)).exp2();
        let world = f64::from(count) * tile;
        let (half_width, half_height) = (f64::from(size.width) / 2.0, f64::from(size.height) / 2.0);
        let left = ((self.x * world - half_width) / tile).floor();
        let right = ((self.x * world + half_width) / tile).floor();
        let top = ((self.y * world - half_height) / tile).floor().max(0.0);
        let bottom = ((self.y * world + half_height) / tile)
            .floor()
            .min(f64::from(count) - 1.0);
        let (center_x, center_y) = (self.x * world / tile, self.y * world / tile);
        let mut found = Vec::new();
        let mut row = top;
        while row <= bottom {
            let mut column = left;
            while column <= right {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let x = (column.rem_euclid(f64::from(count))) as u32;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let y = row as u32;
                let distance = (column + 0.5 - center_x).powi(2) + (row + 0.5 - center_y).powi(2);
                found.push((distance, TileId { zoom: level, x, y }));
                column += 1.0;
            }
            row += 1.0;
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.dedup_by_key(|(_, id)| *id);
        found.into_iter().map(|(_, id)| id).collect()
    }
}

/// The tile level drawn at `zoom`.
fn tile_level(zoom: f64) -> u8 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let level = zoom.round().clamp(0.0, f64::from(tiles::MAX_ZOOM)) as u8;
    level
}

/// Degrees to world coordinates.
#[must_use]
pub fn project(latitude: f64, longitude: f64) -> (f64, f64) {
    let latitude = latitude.clamp(-85.05, 85.05).to_radians();
    let x = (longitude + 180.0) / 360.0;
    let y = (1.0 - (latitude.tan() + 1.0 / latitude.cos()).ln() / PI) / 2.0;
    (x, y)
}

/// World coordinates to degrees.
#[cfg(test)]
fn unproject(x: f64, y: f64) -> (f64, f64) {
    let longitude = x * 360.0 - 180.0;
    let latitude = (PI * (1.0 - 2.0 * y)).sinh().atan().to_degrees();
    (latitude, longitude)
}

/// Photos at one spot on the map.
#[derive(Clone, Debug)]
pub struct Marker {
    pub x: f64,
    pub y: f64,
    pub count: u64,
    pub picture: Option<Picture>,
}

#[derive(Debug, Default)]
struct State {
    press: Option<Press>,
    last_click: Option<(Instant, Point)>,
}

#[derive(Clone, Copy, Debug)]
struct Press {
    at: Point,
    camera: Camera,
    marker: Option<usize>,
    moved: bool,
}

pub struct Map<'a, Message> {
    camera: Camera,
    tiles: Option<&'a Tiles>,
    markers: Vec<Marker>,
    on_camera: Box<dyn Fn(Camera) -> Message + 'a>,
    on_marker: Box<dyn Fn(usize) -> Message + 'a>,
}

impl<Message> std::fmt::Debug for Map<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Map")
            .field("camera", &self.camera)
            .field("markers", &self.markers.len())
            .finish_non_exhaustive()
    }
}

impl<'a, Message> Map<'a, Message> {
    /// A map seen through `camera`, with tiles when given them.
    pub fn new(
        camera: Camera,
        tiles: Option<&'a Tiles>,
        markers: Vec<Marker>,
        on_camera: impl Fn(Camera) -> Message + 'a,
        on_marker: impl Fn(usize) -> Message + 'a,
    ) -> Self {
        Self {
            camera,
            tiles,
            markers,
            on_camera: Box::new(on_camera),
            on_marker: Box::new(on_marker),
        }
    }

    /// The square each marker takes, topmost last.
    fn marker_areas(
        &self,
        bounds: Rectangle,
    ) -> impl DoubleEndedIterator<Item = (usize, Rectangle)> {
        self.markers.iter().enumerate().map(move |(index, marker)| {
            let at = self.camera.to_screen(marker.x, marker.y, bounds);
            (
                index,
                Rectangle::new(
                    Point::new(at.x - MARKER / 2.0, at.y - MARKER / 2.0),
                    Size::new(MARKER, MARKER),
                ),
            )
        })
    }

    fn marker_at(&self, point: Point, bounds: Rectangle) -> Option<usize> {
        self.marker_areas(bounds)
            .rev()
            .find(|(_, area)| area.contains(point))
            .map(|(index, _)| index)
    }

    fn draw_tiles(&self, renderer: &mut Renderer, bounds: Rectangle) {
        use iced::advanced::Renderer as _;
        use iced::advanced::image::Renderer as _;
        let Some(tiles) = self.tiles else { return };
        let level = tile_level(self.camera.zoom);
        let tile = tiles::SIZE * (self.camera.zoom - f64::from(level)).exp2() as f32;
        for id in self.camera.tiles(bounds.size()) {
            let area = self.tile_area(id, tile, bounds);
            if let Some(handle) = tiles.get(id) {
                renderer.draw_image(tile_image(handle), area, bounds);
                continue;
            }
            // A coarser tile, enlarged and cut to this one, until it comes.
            let mut stand_in = id;
            for _ in 0..STAND_IN_LEVELS {
                let Some(parent) = stand_in.parent() else {
                    break;
                };
                stand_in = parent;
                if let Some(handle) = tiles.get(stand_in) {
                    let scale = f32::from(1u16 << (id.zoom - stand_in.zoom));
                    let enlarged = Rectangle::new(
                        Point::new(
                            area.x
                                - (id.x - (stand_in.x << (id.zoom - stand_in.zoom))) as f32 * tile,
                            area.y
                                - (id.y - (stand_in.y << (id.zoom - stand_in.zoom))) as f32 * tile,
                        ),
                        Size::new(tile * scale, tile * scale),
                    );
                    if let Some(clip) = area.intersection(&bounds) {
                        renderer.with_layer(clip, |renderer| {
                            renderer.draw_image(tile_image(handle), enlarged, clip);
                        });
                    }
                    break;
                }
            }
        }
    }

    /// Where tile `id` is drawn, in the copy of the world nearest the centre.
    /// The land, as many copies of the world as the map shows side by side.
    fn draw_land(&self, renderer: &mut Renderer, bounds: Rectangle, color: Color) {
        use iced::advanced::Renderer as _;
        use iced::advanced::graphics::geometry::Renderer as _;
        use iced::widget::canvas::{Frame, Path};

        let world = self.camera.world();
        let half_width = f64::from(bounds.width) / 2.0 / world;
        let half_height = f64::from(bounds.height) / 2.0 / world;
        let (left, right) = (self.camera.x - half_width, self.camera.x + half_width);
        let (top, bottom) = (self.camera.y - half_height, self.camera.y + half_height);
        let mut frame = Frame::new(renderer, bounds.size());
        for outline in land::outlines() {
            if outline.max.1 < top || outline.min.1 > bottom {
                continue;
            }
            #[allow(clippy::cast_possible_truncation)]
            let (first, last) = (
                (left - outline.max.0).ceil() as i64,
                (right - outline.min.0).floor() as i64,
            );
            for copy in first..=last {
                #[allow(clippy::cast_precision_loss)]
                let shift = copy as f64;
                let path = Path::new(|builder| {
                    for (index, &(x, y)) in outline.points.iter().enumerate() {
                        #[allow(clippy::cast_possible_truncation)]
                        let point = Point::new(
                            ((x + shift - left) * world) as f32,
                            ((y - top) * world) as f32,
                        );
                        if index == 0 {
                            builder.move_to(point);
                        } else {
                            builder.line_to(point);
                        }
                    }
                    builder.close();
                });
                frame.fill(&path, color);
            }
        }
        renderer.with_translation(Vector::new(bounds.x, bounds.y), |renderer| {
            renderer.draw_geometry(frame.into_geometry());
        });
    }

    fn tile_area(&self, id: TileId, tile: f32, bounds: Rectangle) -> Rectangle {
        let count = f64::from(1u32 << id.zoom);
        let corner =
            self.camera
                .to_screen(f64::from(id.x) / count, f64::from(id.y) / count, bounds);
        // Rounded so neighbouring tiles meet without a seam.
        Rectangle::new(
            Point::new(corner.x.round(), corner.y.round()),
            Size::new(tile.ceil() + 1.0, tile.ceil() + 1.0),
        )
    }

    fn draw_marker(
        &self,
        renderer: &mut Renderer,
        marker: &Marker,
        area: Rectangle,
        clip: Rectangle,
        tokens: &theme::Tokens,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::svg::Renderer as _;
        renderer.fill_quad(
            Quad {
                bounds: area,
                border: Border::default().rounded(14.0),
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
                    offset: Vector::new(0.0, 3.0),
                    blur_radius: 10.0,
                },
                snap: true,
            },
            Color::WHITE,
        );
        let inner = area.shrink(3.0);
        match &marker.picture {
            Some((handle, turns)) => draw_cover(renderer, handle, inner, clip, *turns, 11.0),
            None => {
                renderer.fill_quad(
                    Quad {
                        bounds: inner,
                        border: Border::default().rounded(11.0),
                        ..Quad::default()
                    },
                    tokens.sunken,
                );
                renderer.draw_svg(
                    Svg::new(icons::PHOTO.handle()).color(tokens.faint),
                    inner.shrink(14.0),
                    clip,
                );
            }
        }
    }
}

/// How many photos a marker stands for, on a pill at its corner.
fn draw_count(
    renderer: &mut Renderer,
    count: u64,
    area: Rectangle,
    clip: Rectangle,
    tokens: &theme::Tokens,
) {
    use iced::advanced::Renderer as _;
    use iced::advanced::text::Renderer as _;
    if count > 1 {
        let text = crate::format::number(count);
        let width = theme::text_width(&text, size::CAPTION, theme::SEMIBOLD) + 12.0;
        let pill = Rectangle::new(
            Point::new(area.x + area.width - width + 6.0, area.y - 7.0),
            Size::new(width.max(22.0), 22.0),
        );
        renderer.fill_quad(
            Quad {
                bounds: pill,
                border: Border {
                    color: Color::WHITE,
                    width: 2.0,
                    radius: theme::radius::PILL.into(),
                },
                ..Quad::default()
            },
            tokens.accent,
        );
        let mut caption = label(&text, size::CAPTION, theme::SEMIBOLD, pill.width);
        caption.align_x = iced::widget::text::Alignment::Center;
        renderer.fill_text(
            caption,
            Point::new(pill.center_x(), pill.y + 3.0),
            tokens.on_accent,
            clip,
        );
    }
}

fn tile_image(handle: &iced::widget::image::Handle) -> Image {
    Image {
        filter_method: FilterMethod::Linear,
        snap: true,
        ..Image::new(handle.clone())
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Map<'_, Message> {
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
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(at) = cursor.position_over(bounds) {
                    state.press = Some(Press {
                        at,
                        camera: self.camera,
                        marker: self.marker_at(at, bounds),
                        moved: false,
                    });
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some(press) = &mut state.press {
                    let delta = *position - press.at;
                    if !press.moved && delta.x.hypot(delta.y) < CLICK_SLOP {
                        return;
                    }
                    press.moved = true;
                    let world = press.camera.world();
                    let camera = Camera {
                        x: press.camera.x - f64::from(delta.x) / world,
                        y: press.camera.y - f64::from(delta.y) / world,
                        ..press.camera
                    }
                    .settled();
                    shell.publish((self.on_camera)(camera));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let Some(press) = state.press.take() else {
                    return;
                };
                shell.capture_event();
                if press.moved {
                    return;
                }
                if let Some(marker) = press.marker {
                    shell.publish((self.on_marker)(marker));
                    return;
                }
                let now = Instant::now();
                let double = state.last_click.is_some_and(|(at, point)| {
                    now.duration_since(at) < DOUBLE_CLICK
                        && point.distance(press.at) < CLICK_SLOP * 2.0
                });
                if double {
                    state.last_click = None;
                    let camera =
                        self.camera
                            .zoomed_at(self.camera.zoom.floor() + 1.0, press.at, bounds);
                    shell.publish((self.on_camera)(camera));
                } else {
                    state.last_click = Some((now, press.at));
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(at) = cursor.position_over(bounds) else {
                    return;
                };
                let steps = match delta {
                    ScrollDelta::Lines { y, .. } => f64::from(*y) * 0.5,
                    ScrollDelta::Pixels { y, .. } => f64::from(*y) / 240.0,
                };
                if steps != 0.0 {
                    let camera = self.camera.zoomed_at(self.camera.zoom + steps, at, bounds);
                    shell.publish((self.on_camera)(camera));
                }
                shell.capture_event();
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
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<State>();
        if state.press.is_some_and(|press| press.moved) {
            return mouse::Interaction::Grabbing;
        }
        match cursor.position_over(bounds) {
            Some(at) if self.marker_at(at, bounds).is_some() => mouse::Interaction::Pointer,
            Some(_) => mouse::Interaction::Grab,
            None => mouse::Interaction::default(),
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let tokens = theme::tokens(theme);
        renderer.with_layer(clip, |renderer| {
            renderer.fill_quad(
                Quad {
                    bounds,
                    ..Quad::default()
                },
                tokens.water,
            );
            self.draw_land(renderer, bounds, tokens.land);
            self.draw_tiles(renderer, bounds);
        });
        // Each pass in a layer of its own, since a layer draws its pictures
        // over its shapes: markers over the tiles, counts over the markers.
        let hovered = cursor
            .position_over(bounds)
            .and_then(|at| self.marker_at(at, bounds));
        let shown: Vec<(usize, Rectangle)> = self
            .marker_areas(bounds)
            .filter(|(_, area)| area.intersects(&bounds.expand(MARKER)))
            .map(|(index, area)| {
                (
                    index,
                    if hovered == Some(index) {
                        area.expand(3.0)
                    } else {
                        area
                    },
                )
            })
            .collect();
        renderer.with_layer(clip, |renderer| {
            for &(index, area) in &shown {
                self.draw_marker(renderer, &self.markers[index], area, clip, &tokens);
            }
        });
        renderer.with_layer(clip, |renderer| {
            for &(index, area) in &shown {
                draw_count(renderer, self.markers[index].count, area, clip, &tokens);
            }
        });
    }
}

impl<'a, Message: 'a> From<Map<'a, Message>> for Element<'a, Message> {
    fn from(map: Map<'a, Message>) -> Self {
        Element::new(map)
    }
}

/// Points that would overlap at `zoom`, gathered into groups: each the
/// indices of its points, first point first. Points fall into cells
/// [`CLUSTER_DISTANCE`] pixels wide, so this takes one pass however many
/// photos there are.
#[must_use]
pub fn cluster(points: &[(f64, f64)], zoom: f64) -> Vec<Vec<usize>> {
    let cell = CLUSTER_DISTANCE / (f64::from(tiles::SIZE) * zoom.floor().exp2());
    let mut cells: std::collections::HashMap<(i64, i64), usize> = std::collections::HashMap::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (index, &(x, y)) in points.iter().enumerate() {
        #[allow(clippy::cast_possible_truncation)]
        let key = ((x / cell).floor() as i64, (y / cell).floor() as i64);
        let group = *cells.entry(key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[group].push(index);
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projecting_and_back_gives_the_same_place() {
        for (latitude, longitude) in [(0.0, 0.0), (41.38, 2.17), (-33.86, 151.2), (64.1, -21.9)] {
            let (x, y) = project(latitude, longitude);
            let (back_latitude, back_longitude) = unproject(x, y);
            assert!((back_latitude - latitude).abs() < 1e-9);
            assert!((back_longitude - longitude).abs() < 1e-9);
        }
        assert_eq!(project(0.0, 0.0), (0.5, 0.5));
    }

    #[test]
    fn near_points_share_a_marker_and_far_ones_do_not() {
        let near = project(41.380, 2.170);
        let next_door = project(41.381, 2.171);
        let far = project(48.85, 2.35);
        let groups = cluster(&[near, next_door, far], 4.0);
        assert_eq!(groups.len(), 2);
        assert!(groups.iter().any(|group| group == &vec![0, 1]));
        // Close in, the two neighbours come apart too.
        assert_eq!(cluster(&[near, next_door, far], 18.0).len(), 3);
    }

    #[test]
    fn framing_shows_every_point() {
        let points = [project(41.38, 2.17), project(48.85, 2.35)];
        let size = Size::new(800.0, 600.0);
        let bounds = Rectangle::new(Point::ORIGIN, size);
        let even = Padding::new(60.0);
        let camera = Camera::framing(&points, size, even, 13.0).expect("camera");
        for &(x, y) in &points {
            let at = camera.to_screen(x, y, bounds);
            assert!(bounds.shrink(59.0).contains(at), "{at:?} is outside");
        }
        // With a panel over the left, the points stay right of it.
        let panel = Padding {
            left: 360.0,
            ..even
        };
        let camera = Camera::framing(&points, size, panel, 13.0).expect("camera");
        let clear = Rectangle::new(Point::new(359.0, 59.0), Size::new(382.0, 482.0));
        for &(x, y) in &points {
            let at = camera.to_screen(x, y, bounds);
            assert!(clear.contains(at), "{at:?} is under the panel");
        }
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 600.0));
        let camera = Camera::default();
        let anchor = Point::new(600.0, 150.0);
        let before = camera.to_world(anchor, bounds);
        let after = camera
            .zoomed_at(5.0, anchor, bounds)
            .to_world(anchor, bounds);
        assert!((before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9);
    }

    #[test]
    fn the_tiles_on_screen_start_at_the_centre() {
        let camera = Camera {
            x: 0.5,
            y: 0.5,
            zoom: 3.0,
        };
        let tiles = camera.tiles(Size::new(512.0, 512.0));
        assert_eq!(tiles.first().map(|tile| tile.zoom), Some(3));
        assert!(tiles.len() >= 4 && tiles.len() <= 9, "{}", tiles.len());
        assert!(tiles.iter().all(|tile| tile.x < 8 && tile.y < 8));
    }
}
