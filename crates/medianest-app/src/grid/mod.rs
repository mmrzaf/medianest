//! The photo grid: a scrolling, virtualised view of a timeline.
//!
//! The grid draws every tile itself instead of making a widget per photo, so
//! it stays smooth with hundreds of thousands of items: only the rows on
//! screen are looked at. Geometry lives in [`layout`] and is computed once
//! per width.
//!
//! What the grid remembers (scroll position, selection, the keyboard cursor)
//! lives in a [`GridState`] its page owns, so that it survives the window
//! being rebuilt, as when the viewer opens over the grid and closes again.

pub mod layout;

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::advanced::image::{FilterMethod, Image};
use iced::advanced::layout::{Limits, Node};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::svg::Svg;
use iced::advanced::text::{self, LineHeight, Shaping, Text, Wrapping};
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Layout as WidgetLayout, Shell, Widget};
use iced::alignment::Vertical;
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::mouse::{self, Cursor, ScrollDelta};
use iced::{
    Background, Border, Color, Element, Event, Length, Pixels, Point, Radians, Rectangle, Renderer,
    Size, Theme, Vector,
};
use medianest_service::catalog::{TimelineItem, flags};
use medianest_service::core::AssetId;

use self::layout::{Cell, Grouping, Layout, Params, Rect, RowKind};
use crate::format;
use crate::icons;
use crate::theme::{self, size};
use crate::thumbnails::Thumbnails;

/// Tile sizes of the zoom levels, in logical pixels.
pub const ZOOM_SIZES: [f32; 5] = [88.0, 136.0, 192.0, 256.0, 328.0];
const HEADER_HEIGHT: f32 = 52.0;
/// The size of a section's date.
const HEADER_SIZE: f32 = 15.0;
const CHECK_SIZE: f32 = 24.0;
/// Distance before a press on empty space becomes a selection band.
const BAND_THRESHOLD: f32 = 6.0;
/// Pixels scrolled per wheel line.
const LINE: f32 = 56.0;
const SCROLLBAR_WIDTH: f32 = 8.0;
/// The strip along the right edge where the scrollbar can be grabbed.
const SCROLLBAR_ZONE: f32 = 18.0;
/// How long the scrollbar stays after scrolling stops.
const SCROLLBAR_LINGER: Duration = Duration::from_millis(900);

/// How the grid chooses its section headers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sections {
    /// Days when zoomed in, months when zoomed out.
    #[default]
    ByDate,
    /// One continuous run without headers.
    None,
}

/// Something the grid tells its page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GridEvent {
    /// The item at this index was chosen to be opened.
    Open(usize),
    /// The selection changed.
    Selection,
    /// A secondary click, on an item or on empty space, at a window point.
    Menu(Option<usize>, Point),
    /// The reader asked for another zoom level.
    Zoom(usize),
    /// Delete was pressed with items selected.
    Delete,
    /// Escape was pressed with nothing to clear.
    Escape,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LayoutKey {
    width: f32,
    zoom: usize,
    square: bool,
    grouping: Grouping,
    generation: u64,
}

#[derive(Clone, Copy, Debug)]
struct Press {
    /// In content coordinates.
    at: Point,
    item: Option<usize>,
    on_check: bool,
}

#[derive(Clone, Copy, Debug)]
struct Band {
    /// In content coordinates.
    from: Point,
    to: Point,
    /// What was selected before the band began, kept for adding to it.
    additive: bool,
}

#[derive(Debug, Default)]
struct Inner {
    items: Arc<Vec<TimelineItem>>,
    generation: u64,
    zoom: usize,
    square: bool,
    sections: Sections,
    layout: Layout,
    key: Option<LayoutKey>,
    offset: f32,
    viewport: f32,
    /// Keeps an item at a distance from the top through the next layout.
    anchor: Option<(AssetId, f32)>,
    selected: HashSet<AssetId>,
    selection_mode: bool,
    cursor: Option<usize>,
    /// Where a shift-click range starts.
    range_start: Option<usize>,
    focused: bool,
    hover: Option<usize>,
    /// The filmstrip frame under the pointer, on a hovered video.
    hover_frame: usize,
    modifiers: Modifiers,
    press: Option<Press>,
    band: Option<Band>,
    /// Grabbed scrollbar: the pointer's distance from the thumb's top.
    dragging_scrollbar: Option<f32>,
    scrolled_at: Option<Instant>,
}

/// What a grid remembers. Owned by its page.
#[derive(Debug, Default)]
pub struct GridState {
    inner: RefCell<Inner>,
}

impl GridState {
    #[must_use]
    pub fn new(zoom: usize, square: bool, sections: Sections) -> Self {
        Self {
            inner: RefCell::new(Inner {
                zoom: zoom.min(ZOOM_SIZES.len() - 1),
                square,
                sections,
                ..Inner::default()
            }),
        }
    }

    /// Shows these items, keeping the reader's place and the selection of
    /// items still present.
    pub fn set_items(&self, items: Arc<Vec<TimelineItem>>) {
        let mut inner = self.inner.borrow_mut();
        inner.anchor = inner.top_anchor();
        let cursor_id = inner
            .cursor
            .and_then(|index| inner.items.get(index).map(|item| item.id));
        let present: HashSet<AssetId> = items.iter().map(|item| item.id).collect();
        // When everything chosen has gone (trashed, hidden, restored), so
        // has the reason to keep choosing.
        let had = !inner.selected.is_empty();
        inner.selected.retain(|id| present.contains(id));
        if had && inner.selected.is_empty() {
            inner.selection_mode = false;
        }
        inner.cursor = cursor_id.and_then(|id| items.iter().position(|item| item.id == id));
        inner.range_start = None;
        inner.hover = None;
        inner.items = items;
        inner.generation += 1;
        inner.key = None;
    }

    #[must_use]
    pub fn items(&self) -> Arc<Vec<TimelineItem>> {
        Arc::clone(&self.inner.borrow().items)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.borrow().items.len()
    }

    #[must_use]
    pub fn zoom(&self) -> usize {
        self.inner.borrow().zoom
    }

    pub fn set_zoom(&self, zoom: usize) {
        let mut inner = self.inner.borrow_mut();
        let zoom = zoom.min(ZOOM_SIZES.len() - 1);
        if inner.zoom != zoom {
            inner.anchor = inner.top_anchor_whole();
            inner.zoom = zoom;
            inner.key = None;
        }
    }

    pub fn set_square(&self, square: bool) {
        let mut inner = self.inner.borrow_mut();
        if inner.square != square {
            inner.anchor = inner.top_anchor_whole();
            inner.square = square;
            inner.key = None;
        }
    }

    #[must_use]
    pub fn is_square(&self) -> bool {
        self.inner.borrow().square
    }

    /// Selects or unselects the item at an index.
    pub fn toggle_index(&self, index: usize) {
        self.inner.borrow_mut().toggle(index);
    }

    #[must_use]
    pub fn selection(&self) -> Vec<AssetId> {
        let inner = self.inner.borrow();
        inner
            .items
            .iter()
            .filter(|item| inner.selected.contains(&item.id))
            .map(|item| item.id)
            .collect()
    }

    #[must_use]
    pub fn selection_count(&self) -> usize {
        self.inner.borrow().selected.len()
    }

    /// The rating every selected item has, or 0 when they differ.
    #[must_use]
    pub fn common_rating(&self) -> u8 {
        let inner = self.inner.borrow();
        let mut ratings = inner
            .items
            .iter()
            .filter(|item| inner.selected.contains(&item.id))
            .map(|item| item.rating);
        let first = ratings.next().unwrap_or(0);
        if ratings.all(|rating| rating == first) {
            first
        } else {
            0
        }
    }

    /// Whether every selected item has `flag`.
    #[must_use]
    pub fn all_selected_have(&self, flag: u16) -> bool {
        let inner = self.inner.borrow();
        let mut selected = inner
            .items
            .iter()
            .filter(|item| inner.selected.contains(&item.id))
            .peekable();
        selected.peek().is_some() && selected.all(|item| item.has(flag))
    }

    #[must_use]
    pub fn is_selection_mode(&self) -> bool {
        let inner = self.inner.borrow();
        inner.selection_mode || !inner.selected.is_empty()
    }

    pub fn set_selection_mode(&self, enabled: bool) {
        let mut inner = self.inner.borrow_mut();
        inner.selection_mode = enabled;
        if !enabled {
            inner.selected.clear();
        }
    }

    pub fn select_all(&self) {
        let mut inner = self.inner.borrow_mut();
        let ids: Vec<AssetId> = inner.items.iter().map(|item| item.id).collect();
        inner.selected.extend(ids);
    }

    pub fn clear_selection(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.selected.clear();
        inner.selection_mode = false;
    }

    /// The item an index names, if any.
    #[must_use]
    pub fn item(&self, index: usize) -> Option<TimelineItem> {
        self.inner.borrow().items.get(index).copied()
    }

    #[must_use]
    pub fn index_of(&self, id: AssetId) -> Option<usize> {
        self.inner
            .borrow()
            .items
            .iter()
            .position(|item| item.id == id)
    }

    /// Scrolls so the item is on screen and makes it the keyboard cursor.
    pub fn reveal(&self, index: usize) {
        let mut inner = self.inner.borrow_mut();
        if index >= inner.items.len() {
            return;
        }
        inner.cursor = Some(index);
        if let Some(id) = inner.items.get(index).map(|item| item.id) {
            if let Some(rect) = inner
                .layout
                .rects
                .get(index)
                .copied()
                .filter(|_| inner.key.is_some())
            {
                inner.scroll_into_view(rect);
            } else {
                inner.anchor = Some((id, HEADER_HEIGHT));
            }
        }
    }

    pub fn scroll_to_top(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.offset = 0.0;
        inner.anchor = None;
    }

    /// The date of the topmost visible row, for a header to show.
    #[must_use]
    pub fn top_title(&self) -> Option<String> {
        let inner = self.inner.borrow();
        let index = inner.first_visible()?;
        let local_ms = inner.items.get(index)?.local_ms?;
        Some(format::month_title(local_ms))
    }
}

impl Inner {
    fn grouping(&self) -> Grouping {
        match self.sections {
            Sections::None => Grouping::None,
            Sections::ByDate if self.zoom == 0 => Grouping::Month,
            Sections::ByDate => Grouping::Day,
        }
    }

    fn params(&self, width: f32) -> Params {
        let small = self.zoom == 0;
        Params {
            width,
            target: ZOOM_SIZES[self.zoom],
            gap: if small { 3.0 } else { 6.0 },
            padding: if small { 6.0 } else { 24.0 },
            header_height: HEADER_HEIGHT,
            section_gap: if small { 12.0 } else { 20.0 },
            min_section_width: 112.0,
            square: self.square,
            grouping: self.grouping(),
        }
    }

    fn radius(&self) -> f32 {
        if self.zoom == 0 { 4.0 } else { 10.0 }
    }

    /// Lays the items out for `width`, if anything changed since last time.
    fn ensure_layout(&mut self, width: f32, viewport: f32) {
        self.viewport = viewport;
        let key = LayoutKey {
            width,
            zoom: self.zoom,
            square: self.square,
            grouping: self.grouping(),
            generation: self.generation,
        };
        if self.key != Some(key) {
            let anchor = self.anchor.take().or_else(|| self.top_anchor());
            let cells: Vec<Cell> = self
                .items
                .iter()
                .map(|item| Cell {
                    aspect: item.aspect,
                    local_ms: item.local_ms,
                })
                .collect();
            self.layout = Layout::compute(&cells, &self.params(width));
            self.key = Some(key);
            if let Some((id, distance)) = anchor
                && let Some(index) = self.items.iter().position(|item| item.id == id)
            {
                self.offset = self.layout.rects[index].y - distance;
            }
        } else if let Some((id, distance)) = self.anchor.take()
            && let Some(index) = self.items.iter().position(|item| item.id == id)
        {
            self.offset = self.layout.rects[index].y - distance;
        }
        self.clamp();
    }

    fn max_offset(&self) -> f32 {
        (self.layout.height + self.params(0.0).padding - self.viewport).max(0.0)
    }

    fn clamp(&mut self) {
        self.offset = self.offset.clamp(0.0, self.max_offset());
    }

    fn scroll_by(&mut self, delta: f32) {
        self.offset += delta;
        self.clamp();
        self.scrolled_at = Some(Instant::now());
    }

    fn first_visible(&self) -> Option<usize> {
        let rows = self.layout.rows_between(self.offset, self.offset + 1.0e6);
        self.layout.rows[rows]
            .iter()
            .find_map(|row| match &row.kind {
                RowKind::Items(items) if row.y + row.height > self.offset => Some(items.start),
                _ => None,
            })
    }

    /// The first visible item and its distance below the top of the view.
    fn top_anchor(&self) -> Option<(AssetId, f32)> {
        self.key?;
        let index = self.first_visible()?;
        let rect = self.layout.rects.get(index)?;
        Some((self.items.get(index)?.id, rect.y - self.offset))
    }

    /// The top item, to be shown whole once the tiles change size: a row
    /// cut off at the top would otherwise grow further out of view.
    fn top_anchor_whole(&self) -> Option<(AssetId, f32)> {
        self.top_anchor()
            .map(|(id, distance)| (id, distance.max(0.0)))
    }

    fn scroll_into_view(&mut self, rect: Rect) {
        let margin = 12.0;
        if rect.y - margin < self.offset {
            self.offset = rect.y - margin - HEADER_HEIGHT.min(rect.y);
        } else if rect.bottom() + margin > self.offset + self.viewport {
            self.offset = rect.bottom() + margin - self.viewport;
        }
        self.clamp();
    }

    fn content_point(&self, local: Point) -> Point {
        Point::new(local.x, local.y + self.offset)
    }

    fn on_check(&self, index: usize, point: Point) -> bool {
        self.layout
            .rects
            .get(index)
            .is_some_and(|tile| check_rect(tile).contains(point.x, point.y))
    }

    fn toggle(&mut self, index: usize) {
        let Some(id) = self.items.get(index).map(|item| item.id) else {
            return;
        };
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
        self.range_start = Some(index);
        self.cursor = Some(index);
    }

    fn select_range(&mut self, from: usize, to: usize, replace: bool) {
        if replace {
            self.selected.clear();
        }
        let (low, high) = (from.min(to), from.max(to));
        let ids: Vec<AssetId> = self.items[low..=high.min(self.items.len() - 1)]
            .iter()
            .map(|item| item.id)
            .collect();
        self.selected.extend(ids);
        self.cursor = Some(to);
    }

    fn section_selected(&self, section: usize) -> bool {
        self.layout.sections.get(section).is_some_and(|section| {
            !section.items.is_empty()
                && self.items[section.items.clone()]
                    .iter()
                    .all(|item| self.selected.contains(&item.id))
        })
    }

    fn toggle_section(&mut self, section: usize) {
        let Some(range) = self.layout.sections.get(section).map(|s| s.items.clone()) else {
            return;
        };
        let all = self.section_selected(section);
        for item in &self.items[range] {
            if all {
                self.selected.remove(&item.id);
            } else {
                self.selected.insert(item.id);
            }
        }
    }

    fn apply_band(&mut self, band: Band, before: &HashSet<AssetId>) {
        let area = Rect {
            x: band.from.x.min(band.to.x),
            y: band.from.y.min(band.to.y),
            width: (band.to.x - band.from.x).abs(),
            height: (band.to.y - band.from.y).abs(),
        };
        let inside = self.layout.items_in(area);
        let mut selected = if band.additive {
            before.clone()
        } else {
            HashSet::new()
        };
        selected.extend(inside.into_iter().map(|index| self.items[index].id));
        self.selected = selected;
    }

    fn scrollbar(&self, bounds: Rectangle) -> Option<Rectangle> {
        let total = self.layout.height + self.params(0.0).padding;
        if total <= self.viewport || self.viewport <= 0.0 {
            return None;
        }
        let height = (self.viewport / total * bounds.height).max(36.0);
        let travel = bounds.height - height;
        let fraction = self.offset / self.max_offset();
        Some(Rectangle {
            x: bounds.x + bounds.width - SCROLLBAR_WIDTH - 4.0,
            y: bounds.y + travel * fraction,
            width: SCROLLBAR_WIDTH,
            height,
        })
    }

    /// Moves the keyboard cursor; returns whether it moved.
    fn move_cursor(&mut self, key: &Key, shift: bool) -> bool {
        let count = self.items.len();
        if count == 0 {
            return false;
        }
        let current = self.cursor.unwrap_or(0).min(count - 1);
        let page = (self.viewport / ZOOM_SIZES[self.zoom]).max(1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let rows = page as usize;
        let next = match key {
            Key::Named(Named::ArrowLeft) => current.checked_sub(1),
            Key::Named(Named::ArrowRight) => (current + 1 < count).then_some(current + 1),
            Key::Named(Named::ArrowUp) => self.layout.vertical_neighbour(current, false),
            Key::Named(Named::ArrowDown) => self.layout.vertical_neighbour(current, true),
            Key::Named(Named::Home) => Some(0),
            Key::Named(Named::End) => Some(count - 1),
            Key::Named(Named::PageUp) => {
                let mut index = current;
                for _ in 0..rows {
                    index = self
                        .layout
                        .vertical_neighbour(index, false)
                        .unwrap_or(index);
                }
                Some(index)
            }
            Key::Named(Named::PageDown) => {
                let mut index = current;
                for _ in 0..rows {
                    index = self.layout.vertical_neighbour(index, true).unwrap_or(index);
                }
                Some(index)
            }
            _ => return false,
        };
        let Some(next) = next else {
            return true;
        };
        if shift {
            let start = self.range_start.unwrap_or(current);
            self.range_start = Some(start);
            self.select_range(start, next, true);
        } else {
            self.range_start = Some(next);
        }
        self.cursor = Some(next);
        if let Some(rect) = self.layout.rects.get(next).copied() {
            self.scroll_into_view(rect);
        }
        true
    }
}

/// Where a tile's selection check sits.
fn check_rect(tile: &Rect) -> Rect {
    let inset = 8.0_f32.min(tile.width / 8.0);
    Rect {
        x: tile.x + inset,
        y: tile.y + inset,
        width: CHECK_SIZE,
        height: CHECK_SIZE,
    }
}

fn rgb(color: u32) -> Color {
    let [_, r, g, b] = color.to_be_bytes();
    Color::from_rgb8(r, g, b)
}

/// The grid widget.
pub struct Grid<'a, Message> {
    state: &'a GridState,
    thumbnails: &'a Thumbnails,
    on_event: Box<dyn Fn(GridEvent) -> Message + 'a>,
}

impl<Message> std::fmt::Debug for Grid<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grid").finish_non_exhaustive()
    }
}

impl<'a, Message> Grid<'a, Message> {
    pub fn new(
        state: &'a GridState,
        thumbnails: &'a Thumbnails,
        on_event: impl Fn(GridEvent) -> Message + 'a,
    ) -> Self {
        Self {
            state,
            thumbnails,
            on_event: Box::new(on_event),
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Grid<'_, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &Limits) -> Node {
        let size = limits.max();
        self.state
            .inner
            .borrow_mut()
            .ensure_layout(size.width, size.height);
        Node::new(size)
    }

    #[allow(clippy::too_many_lines)]
    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        layout: WidgetLayout<'_>,
        cursor: Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let mut inner = self.state.inner.borrow_mut();
        let local = cursor
            .position_in(bounds)
            .map(|point| Point::new(point.x, point.y));
        let publish = |shell: &mut Shell<'_, Message>, event| shell.publish((self.on_event)(event));
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                inner.modifiers = *modifiers;
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(_) = local else { return };
                let lines = match delta {
                    ScrollDelta::Lines { y, .. } => *y,
                    ScrollDelta::Pixels { y, .. } => *y / LINE,
                };
                if inner.modifiers.command() {
                    let zoom = if lines > 0.0 {
                        (inner.zoom + 1).min(ZOOM_SIZES.len() - 1)
                    } else {
                        inner.zoom.saturating_sub(1)
                    };
                    if zoom != inner.zoom {
                        publish(shell, GridEvent::Zoom(zoom));
                    }
                } else {
                    inner.scroll_by(-lines * LINE);
                    inner.hover = None;
                }
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(grab) = inner.dragging_scrollbar {
                    if let Some(position) = cursor.position() {
                        let thumb = inner.scrollbar(bounds).map_or(36.0, |thumb| thumb.height);
                        let travel = (bounds.height - thumb).max(1.0);
                        let fraction = ((position.y - grab - bounds.y) / travel).clamp(0.0, 1.0);
                        inner.offset = fraction * inner.max_offset();
                        inner.scrolled_at = Some(Instant::now());
                        shell.request_redraw();
                    }
                    return;
                }
                let hover = local.and_then(|point| {
                    let point = inner.content_point(point);
                    inner.layout.item_at(point.x, point.y)
                });
                if let (Some(press), Some(point)) = (inner.press, local) {
                    let point = inner.content_point(point);
                    let moved = point.distance(press.at) > BAND_THRESHOLD;
                    if press.item.is_none() && moved {
                        let band = Band {
                            from: press.at,
                            to: point,
                            additive: inner.modifiers.command() || inner.modifiers.shift(),
                        };
                        let before = if inner.band.is_none() {
                            inner.selected.clone()
                        } else {
                            HashSet::new()
                        };
                        let before = if band.additive {
                            before
                        } else {
                            HashSet::new()
                        };
                        inner.band = Some(band);
                        inner.apply_band(band, &before);
                        publish(shell, GridEvent::Selection);
                    }
                }
                let frame = match (hover, local) {
                    (Some(index), Some(point)) if inner.items[index].has(flags::VIDEO) => {
                        let rect = &inner.layout.rects[index];
                        let x = inner.content_point(point).x;
                        strip_frame((x - rect.x) / rect.width.max(1.0))
                    }
                    _ => 0,
                };
                if hover != inner.hover || frame != inner.hover_frame {
                    inner.hover = hover;
                    inner.hover_frame = frame;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                inner.hover = None;
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                let Some(point) = local else {
                    inner.focused = false;
                    return;
                };
                inner.focused = true;
                if *button == mouse::Button::Left
                    && point.x > bounds.width - SCROLLBAR_ZONE
                    && let Some(thumb) = inner.scrollbar(bounds)
                {
                    let y = point.y + bounds.y;
                    let grab = if thumb.contains(Point::new(thumb.x + 1.0, y)) {
                        y - thumb.y
                    } else {
                        thumb.height / 2.0
                    };
                    inner.dragging_scrollbar = Some(grab);
                    let travel = (bounds.height - thumb.height).max(1.0);
                    let fraction = ((y - grab - bounds.y) / travel).clamp(0.0, 1.0);
                    inner.offset = fraction * inner.max_offset();
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
                let content = inner.content_point(point);
                let item = inner.layout.item_at(content.x, content.y);
                match button {
                    mouse::Button::Left => {
                        if let Some(section) = inner.layout.header_at(content.x, content.y)
                            && inner.selection_mode_or_selected()
                        {
                            inner.toggle_section(section);
                            publish(shell, GridEvent::Selection);
                        }
                        inner.press = Some(Press {
                            at: content,
                            item,
                            on_check: item.is_some_and(|index| inner.on_check(index, content)),
                        });
                    }
                    mouse::Button::Right => {
                        if let Some(index) = item
                            && !inner
                                .items
                                .get(index)
                                .is_some_and(|i| inner.selected.contains(&i.id))
                        {
                            inner.cursor = Some(index);
                        }
                        if let Some(position) = cursor.position() {
                            publish(shell, GridEvent::Menu(item, position));
                        }
                    }
                    _ => return,
                }
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if inner.dragging_scrollbar.take().is_some() {
                    inner.scrolled_at = Some(Instant::now());
                    shell.request_redraw();
                    return;
                }
                let press = inner.press.take();
                if inner.band.take().is_some() {
                    shell.request_redraw();
                    return;
                }
                let (Some(press), Some(point)) = (press, local) else {
                    return;
                };
                let content = inner.content_point(point);
                let Some(index) = inner.layout.item_at(content.x, content.y) else {
                    if press.item.is_none()
                        && !inner.modifiers.command()
                        && !inner.selected.is_empty()
                    {
                        inner.selected.clear();
                        publish(shell, GridEvent::Selection);
                    }
                    return;
                };
                if press.item != Some(index) {
                    return;
                }
                let modifiers = inner.modifiers;
                if modifiers.shift() {
                    let start = inner.range_start.or(inner.cursor).unwrap_or(index);
                    inner.select_range(start, index, !modifiers.command());
                    publish(shell, GridEvent::Selection);
                } else if modifiers.command()
                    || press.on_check
                    || inner.selection_mode_or_selected()
                {
                    inner.toggle(index);
                    publish(shell, GridEvent::Selection);
                } else {
                    inner.cursor = Some(index);
                    inner.range_start = Some(index);
                    publish(shell, GridEvent::Open(index));
                }
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
                if inner.focused =>
            {
                let handled = match key {
                    Key::Named(Named::Enter) => {
                        if let Some(index) = inner.cursor {
                            publish(shell, GridEvent::Open(index));
                        }
                        true
                    }
                    Key::Named(Named::Space) => {
                        if let Some(index) = inner.cursor {
                            inner.toggle(index);
                            publish(shell, GridEvent::Selection);
                        }
                        true
                    }
                    Key::Named(Named::Escape) => {
                        if inner.selection_mode_or_selected() {
                            inner.selected.clear();
                            inner.selection_mode = false;
                            publish(shell, GridEvent::Selection);
                        } else {
                            publish(shell, GridEvent::Escape);
                        }
                        true
                    }
                    Key::Named(Named::Delete) => {
                        if !inner.selected.is_empty() {
                            publish(shell, GridEvent::Delete);
                        }
                        true
                    }
                    Key::Character(c) if modifiers.command() && c.as_str() == "a" => {
                        let ids: Vec<AssetId> = inner.items.iter().map(|item| item.id).collect();
                        inner.selected.extend(ids);
                        publish(shell, GridEvent::Selection);
                        true
                    }
                    Key::Character(c) if modifiers.command() && (c == "+" || c == "=") => {
                        publish(
                            shell,
                            GridEvent::Zoom((inner.zoom + 1).min(ZOOM_SIZES.len() - 1)),
                        );
                        true
                    }
                    Key::Character(c) if modifiers.command() && c == "-" => {
                        publish(shell, GridEvent::Zoom(inner.zoom.saturating_sub(1)));
                        true
                    }
                    other => {
                        let moved = inner.move_cursor(other, modifiers.shift());
                        if moved && modifiers.shift() {
                            publish(shell, GridEvent::Selection);
                        }
                        moved
                    }
                };
                if handled {
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Window(iced::window::Event::RedrawRequested(now)) => {
                // Keep drawing while the scrollbar fades out.
                if let Some(at) = inner.scrolled_at {
                    if now.duration_since(at) < SCROLLBAR_LINGER + Duration::from_millis(300) {
                        shell.request_redraw();
                    } else {
                        inner.scrolled_at = None;
                    }
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: WidgetLayout<'_>,
        cursor: Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let inner = self.state.inner.borrow();
        if inner.hover.is_some() && inner.band.is_none() && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    #[allow(clippy::too_many_lines)]
    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: WidgetLayout<'_>,
        cursor: Cursor,
        _viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::svg::Renderer as _;
        use iced::advanced::text::Renderer as _;

        let bounds = layout.bounds();
        let tokens = theme::tokens(theme);
        let inner = self.state.inner.borrow();
        let top = inner.offset;
        let bottom = top + bounds.height;
        let radius = inner.radius();
        let selection_mode = inner.selection_mode_or_selected();
        let origin = Vector::new(bounds.x, bounds.y - top);
        let place = |rect: &Rect| Rectangle {
            x: rect.x + origin.x,
            y: rect.y + origin.y,
            width: rect.width,
            height: rect.height,
        };

        // Pictures first, in a layer of their own: within a layer every
        // picture is drawn over every shape, and the marks drawn next must
        // lie over the pictures.
        let mut wanted = Vec::new();
        renderer.with_layer(bounds, |renderer| {
            for row in &inner.layout.rows[inner.layout.rows_between(top, bottom)] {
                let RowKind::Items(range) = &row.kind else {
                    continue;
                };
                for index in range.clone() {
                    let item = &inner.items[index];
                    let rect = inner.layout.rects[index];
                    wanted.push((item.id, item.uuid, rect.width.max(rect.height)));
                    let tile = place(&inner.layout.rects[index]);
                    let shown = shown_rect(tile, inner.selected.contains(&item.id));
                    let clip = shown.intersection(&bounds).unwrap_or(shown);
                    renderer.fill_quad(
                        Quad {
                            bounds: shown,
                            border: Border::default().rounded(radius),
                            ..Quad::default()
                        },
                        Background::Color(if item.color == 0 {
                            tokens.sunken
                        } else {
                            rgb(item.color)
                        }),
                    );
                    let strip = (inner.hover == Some(index)
                        && inner.band.is_none()
                        && item.has(flags::VIDEO))
                    .then(|| {
                        self.thumbnails
                            .filmstrip_frame(item.id, item.uuid, inner.hover_frame)
                    })
                    .flatten();
                    if let Some(handle) = strip.as_ref().or_else(|| self.thumbnails.get(item.uuid))
                    {
                        draw_cover(renderer, handle, shown, clip, item.quarter_turns, radius);
                    } else if item.has(flags::THUMB_FAILED) || self.thumbnails.is_failed(item.uuid)
                    {
                        let icon = if item.has(flags::VIDEO) {
                            icons::VIDEO
                        } else {
                            icons::PHOTO
                        };
                        let size = 24.0_f32.min(shown.width / 3.0);
                        renderer.draw_svg(
                            Svg::new(icon.handle()).color(tokens.faint),
                            Rectangle {
                                x: shown.center_x() - size / 2.0,
                                y: shown.center_y() - size / 2.0,
                                width: size,
                                height: size,
                            },
                            clip,
                        );
                    }
                }
            }
        });

        renderer.with_layer(bounds, |renderer| {
            for row in &inner.layout.rows[inner.layout.rows_between(top, bottom)] {
                match &row.kind {
                    RowKind::Header(sections) => {
                        for section_index in sections.clone() {
                            let section = &inner.layout.sections[section_index];
                            let header = place(&section.header);
                            let first = inner.items.get(section.items.start);
                            let mut x = header.x;
                            if selection_mode {
                                let selected = inner.section_selected(section_index);
                                let check = Rectangle {
                                    x,
                                    y: header.y + header.height - 33.0,
                                    width: 20.0,
                                    height: 20.0,
                                };
                                draw_mark(renderer, check, bounds, selected, tokens.faint, &tokens);
                                x += 28.0;
                            }
                            let room = header.x + header.width - x;
                            let titles = match first.and_then(|item| item.local_ms) {
                                Some(ms) if inner.grouping() == Grouping::Month => {
                                    vec![format::month_title(ms)]
                                }
                                Some(ms) => format::day_titles(ms),
                                None => vec!["No date".to_owned()],
                            };
                            let measured: Vec<(String, f32)> = titles
                                .into_iter()
                                .map(|title| {
                                    let width =
                                        theme::text_width(&title, HEADER_SIZE, theme::SEMIBOLD);
                                    (title, width)
                                })
                                .collect();
                            let (title, title_width) = measured
                                .iter()
                                .find(|(_, width)| *width <= room)
                                .or(measured.last())
                                .cloned()
                                .unwrap_or_default();
                            let baseline = header.y + header.height - 34.0;
                            // Laid out as wide as it is, so it never wraps;
                            // a title that does not fit even at its shortest
                            // is cut at the edge of its column.
                            let column = Rectangle {
                                x,
                                width: room,
                                ..header
                            };
                            renderer.fill_text(
                                label(&title, HEADER_SIZE, theme::SEMIBOLD, title_width + 1.0),
                                Point::new(x, baseline),
                                tokens.text,
                                column.intersection(&bounds).unwrap_or(column),
                            );
                            let count = format::items(section.items.len() as u64);
                            let count_x = x + title_width + 8.0;
                            if count_x + theme::text_width(&count, size::SMALL, theme::FONT)
                                <= x + room
                            {
                                renderer.fill_text(
                                    label(&count, size::SMALL, theme::FONT, room),
                                    Point::new(count_x, baseline + 1.5),
                                    tokens.muted,
                                    bounds,
                                );
                            }
                        }
                    }
                    RowKind::Items(range) => {
                        for index in range.clone() {
                            let item = &inner.items[index];
                            let tile = place(&inner.layout.rects[index]);
                            let selected = inner.selected.contains(&item.id);
                            let shown = shown_rect(tile, selected);
                            let clip = shown.intersection(&bounds).unwrap_or(shown);
                            draw_badges(renderer, item, shown, clip, inner.zoom);
                            if selected {
                                renderer.fill_quad(
                                    Quad {
                                        bounds: tile,
                                        border: Border {
                                            color: tokens.accent,
                                            width: 3.0,
                                            radius: (radius + 2.0).into(),
                                        },
                                        ..Quad::default()
                                    },
                                    Background::Color(Color::TRANSPARENT),
                                );
                            }
                            let hovered = inner.hover == Some(index);
                            if inner.band.is_none() && (selection_mode || hovered) {
                                let check = place(&check_rect(&inner.layout.rects[index]));
                                if !selected {
                                    renderer.fill_quad(
                                        Quad {
                                            bounds: check.shrink(2.0),
                                            border: Border::default().rounded(CHECK_SIZE),
                                            ..Quad::default()
                                        },
                                        Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.25)),
                                    );
                                }
                                draw_mark(
                                    renderer,
                                    check,
                                    clip,
                                    selected,
                                    theme::ON_PHOTO,
                                    &tokens,
                                );
                            }
                            if inner.focused && inner.cursor == Some(index) && !hovered {
                                renderer.fill_quad(
                                    Quad {
                                        bounds: tile.expand(3.0),
                                        border: Border {
                                            color: tokens.accent,
                                            width: 2.0,
                                            radius: (radius + 3.0).into(),
                                        },
                                        ..Quad::default()
                                    },
                                    Background::Color(Color::TRANSPARENT),
                                );
                            }
                        }
                    }
                }
            }

            if let Some(band) = inner.band {
                let area = Rectangle {
                    x: band.from.x.min(band.to.x) + origin.x,
                    y: band.from.y.min(band.to.y) + origin.y,
                    width: (band.to.x - band.from.x).abs(),
                    height: (band.to.y - band.from.y).abs(),
                };
                renderer.fill_quad(
                    Quad {
                        bounds: area,
                        border: Border {
                            color: tokens.accent,
                            width: 1.0,
                            radius: 4.0.into(),
                        },
                        ..Quad::default()
                    },
                    Background::Color(tokens.accent_soft),
                );
            }

            let near_edge = cursor
                .position_in(bounds)
                .is_some_and(|point| point.x > bounds.width - SCROLLBAR_ZONE * 2.0);
            let recent = inner
                .scrolled_at
                .is_some_and(|at| at.elapsed() < SCROLLBAR_LINGER);
            if (near_edge || recent || inner.dragging_scrollbar.is_some())
                && let Some(thumb) = inner.scrollbar(bounds)
            {
                let color = if inner.dragging_scrollbar.is_some() {
                    tokens.muted
                } else {
                    tokens.faint
                };
                renderer.fill_quad(
                    Quad {
                        bounds: thumb,
                        border: Border::default().rounded(SCROLLBAR_WIDTH),
                        ..Quad::default()
                    },
                    Background::Color(color),
                );
                if inner.dragging_scrollbar.is_some()
                    && let Some(title) = inner
                        .first_visible()
                        .and_then(|index| inner.items.get(index)?.local_ms)
                        .map(format::month_title)
                {
                    let width = theme::text_width(&title, size::BODY, theme::MEDIUM) + 28.0;
                    let pill = Rectangle {
                        x: thumb.x - width - 10.0,
                        y: thumb.center_y() - 16.0,
                        width,
                        height: 32.0,
                    };
                    renderer.fill_quad(
                        Quad {
                            bounds: pill,
                            border: Border::default().rounded(16.0),
                            shadow: iced::Shadow {
                                color: tokens.shadow,
                                offset: Vector::new(0.0, 4.0),
                                blur_radius: 14.0,
                            },
                            ..Quad::default()
                        },
                        Background::Color(tokens.surface),
                    );
                    renderer.fill_text(
                        label(&title, size::BODY, theme::MEDIUM, width),
                        Point::new(pill.x + 14.0, pill.y + 7.0),
                        tokens.text,
                        bounds,
                    );
                }
            }

            // On screen first, then a screen ahead and one behind.
            let screen = bounds.height;
            for range in [
                inner.layout.rows_between(bottom, bottom + screen),
                inner.layout.rows_between(top - screen, top),
            ] {
                for row in &inner.layout.rows[range] {
                    if let RowKind::Items(items) = &row.kind {
                        wanted.extend(items.clone().map(|index| {
                            let rect = inner.layout.rects[index];
                            let item = &inner.items[index];
                            (item.id, item.uuid, rect.width.max(rect.height))
                        }));
                    }
                }
            }
            self.thumbnails.want(wanted);
        });
    }
}

impl Inner {
    fn selection_mode_or_selected(&self) -> bool {
        self.selection_mode || !self.selected.is_empty()
    }
}

pub fn label(content: &str, size: f32, font: iced::Font, width: f32) -> Text<String> {
    Text {
        content: content.to_owned(),
        bounds: Size::new(width, size * 1.6),
        size: Pixels(size),
        line_height: LineHeight::default(),
        font,
        align_x: text::Alignment::Left,
        align_y: Vertical::Top,
        shaping: Shaping::Auto,
        wrapping: Wrapping::None,
    }
}

/// Draws a picture to fill `area`, cropping what overflows, turned by the
/// user's quarter turns.
pub fn draw_cover(
    renderer: &mut Renderer,
    handle: &iced::widget::image::Handle,
    area: Rectangle,
    clip: Rectangle,
    quarter_turns: u8,
    radius: impl Into<iced::border::Radius>,
) {
    use iced::advanced::Renderer as _;
    use iced::advanced::image::Renderer as _;
    let Size { width, height } = <Renderer as iced::advanced::image::Renderer>::measure_image(
        renderer, handle,
    )
    .map_or(Size::new(1.0, 1.0), |size| {
        #[allow(clippy::cast_precision_loss)]
        Size::new(size.width as f32, size.height as f32)
    });
    let sideways = quarter_turns % 2 == 1;
    // The picture's size once turned.
    let (shown_width, shown_height) = if sideways {
        (height, width)
    } else {
        (width, height)
    };
    let scale = (area.width / shown_width).max(area.height / shown_height);
    // Drawn unturned, centred, then turned about its centre.
    let drawn = Size::new(width * scale, height * scale);
    let center = area.center();
    let bounds = Rectangle {
        x: center.x - drawn.width / 2.0,
        y: center.y - drawn.height / 2.0,
        width: drawn.width,
        height: drawn.height,
    };
    let image = Image {
        rotation: Radians(f32::from(quarter_turns % 4) * std::f32::consts::FRAC_PI_2),
        border_radius: radius.into(),
        filter_method: FilterMethod::Linear,
        ..Image::new(handle.clone())
    };
    let Some(visible) = area.intersection(&clip) else {
        return;
    };
    let (covered_width, covered_height) = if sideways {
        (drawn.height, drawn.width)
    } else {
        (drawn.width, drawn.height)
    };
    if covered_width <= area.width + 0.5 && covered_height <= area.height + 0.5 {
        renderer.draw_image(image, bounds, visible);
    } else {
        // Cropped: a layer cuts it to the area, which every renderer honours.
        renderer.with_layer(visible, |renderer| {
            renderer.draw_image(image, bounds, visible)
        });
    }
}

/// The filmstrip frame for a pointer `fraction` of the way across a tile.
fn strip_frame(fraction: f32) -> usize {
    let frames = medianest_service::media::FILMSTRIP_FRAMES as f32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let frame = (fraction.clamp(0.0, 1.0) * frames).min(frames - 1.0) as usize;
    frame
}

/// A round mark that shows whether something is chosen: a ring in
/// `ring` when not, a filled accent disc with a tick when it is.
fn draw_mark(
    renderer: &mut Renderer,
    area: Rectangle,
    clip: Rectangle,
    selected: bool,
    ring: Color,
    tokens: &theme::Tokens,
) {
    use iced::advanced::Renderer as _;
    use iced::advanced::svg::Renderer as _;
    if selected {
        // A shape and a tick, since an icon takes a single color.
        renderer.fill_quad(
            Quad {
                bounds: area.shrink(area.width / 12.0),
                border: Border::default().rounded(area.width),
                ..Quad::default()
            },
            Background::Color(tokens.accent),
        );
        renderer.draw_svg(
            Svg::new(icons::CHECK.handle()).color(tokens.on_accent),
            area.shrink(area.width / 5.0),
            clip,
        );
    } else {
        renderer.draw_svg(Svg::new(icons::UNSELECTED.handle()).color(ring), area, clip);
    }
}

/// Where a tile's picture goes: inset when selected, so the ring around
/// it shows.
fn shown_rect(tile: Rectangle, selected: bool) -> Rectangle {
    if selected {
        tile.shrink((tile.width.min(tile.height) * 0.06).min(10.0))
    } else {
        tile
    }
}

/// Favorite, Live Photo and video length, over the bottom of a tile.
fn draw_badges(
    renderer: &mut Renderer,
    item: &TimelineItem,
    tile: Rectangle,
    clip: Rectangle,
    zoom: usize,
) {
    use iced::advanced::Renderer as _;
    use iced::advanced::svg::Renderer as _;
    use iced::advanced::text::Renderer as _;
    if zoom == 0 || tile.width < 64.0 {
        return;
    }
    let video = item.has(flags::VIDEO);
    let favorite = item.has(flags::FAVORITE);
    let live = item.has(flags::LIVE) && !video;
    if !(video || favorite || live) {
        return;
    }
    // A soft shade so white marks read on light photos.
    let shade = Rectangle {
        y: tile.y + tile.height - 34.0,
        height: 34.0,
        ..tile
    };
    renderer.fill_quad(
        Quad {
            bounds: shade,
            ..Quad::default()
        },
        Background::Gradient(iced::Gradient::Linear(
            iced::gradient::Linear::new(Radians(std::f32::consts::PI))
                .add_stop(0.0, Color::from_rgba(0.0, 0.0, 0.0, 0.0))
                .add_stop(1.0, Color::from_rgba(0.0, 0.0, 0.0, 0.45)),
        )),
    );
    let mut x = tile.x + 8.0;
    let y = tile.y + tile.height - 24.0;
    if favorite {
        renderer.draw_svg(
            Svg::new(icons::HEART_FILLED.handle()).color(theme::ON_PHOTO),
            Rectangle::new(Point::new(x, y), Size::new(16.0, 16.0)),
            clip,
        );
        x += 22.0;
    }
    if live {
        renderer.draw_svg(
            Svg::new(icons::LIVE.handle()).color(theme::ON_PHOTO),
            Rectangle::new(Point::new(x, y), Size::new(16.0, 16.0)),
            clip,
        );
    }
    if video {
        let text = format::duration(u64::from(item.duration_ms));
        let width = theme::text_width(&text, size::CAPTION, theme::MEDIUM);
        renderer.draw_svg(
            Svg::new(icons::PLAY.handle()).color(theme::ON_PHOTO),
            Rectangle::new(
                Point::new(tile.x + tile.width - width - 24.0, y + 2.0),
                Size::new(12.0, 12.0),
            ),
            clip,
        );
        renderer.fill_text(
            label(&text, size::CAPTION, theme::MEDIUM, width + 8.0),
            Point::new(tile.x + tile.width - width - 8.0, y),
            theme::ON_PHOTO,
            clip,
        );
    }
}

impl<'a, Message: 'a> From<Grid<'a, Message>> for Element<'a, Message> {
    fn from(grid: Grid<'a, Message>) -> Self {
        Element::new(grid)
    }
}

#[cfg(test)]
mod tests {
    use medianest_service::core::AssetUuid;

    use super::*;

    fn items(count: usize) -> Arc<Vec<TimelineItem>> {
        Arc::new(
            (0..count)
                .map(|index| TimelineItem {
                    id: AssetId(i64::try_from(index).expect("index") + 1),
                    uuid: AssetUuid::new(),
                    local_ms: Some(
                        1_700_000_000_000 - i64::try_from(index).expect("index") * 3_600_000,
                    ),
                    aspect: 1.5,
                    color: 0x80_80_80,
                    flags: 0,
                    rating: 0,
                    quarter_turns: 0,
                    duration_ms: 0,
                })
                .collect(),
        )
    }

    #[test]
    fn the_reader_keeps_their_place_when_items_change() {
        let state = GridState::new(2, false, Sections::ByDate);
        state.set_items(items(500));
        state.inner.borrow_mut().ensure_layout(1000.0, 700.0);
        state.inner.borrow_mut().scroll_by(4000.0);
        let (id, distance) = state.inner.borrow().top_anchor().expect("anchor");
        // A new item arrives at the top.
        let mut more = (*items(1)).clone();
        more[0].id = AssetId(9999);
        more[0].local_ms = Some(1_800_000_000_000);
        more.extend(state.items().iter().copied());
        state.set_items(Arc::new(more));
        state.inner.borrow_mut().ensure_layout(1000.0, 700.0);
        let inner = state.inner.borrow();
        let index = inner
            .items
            .iter()
            .position(|item| item.id == id)
            .expect("kept");
        assert!((inner.layout.rects[index].y - inner.offset - distance).abs() < 0.5);
    }

    #[test]
    fn zooming_keeps_the_top_item_on_screen() {
        let state = GridState::new(2, false, Sections::ByDate);
        state.set_items(items(500));
        state.inner.borrow_mut().ensure_layout(1000.0, 700.0);
        state.inner.borrow_mut().scroll_by(6000.0);
        let first = state.inner.borrow().first_visible().expect("visible");
        state.set_zoom(4);
        state.inner.borrow_mut().ensure_layout(1000.0, 700.0);
        let inner = state.inner.borrow();
        let rect = inner.layout.rects[first];
        assert!(rect.y >= inner.offset - 1.0 && rect.y < inner.offset + 700.0);
    }

    #[test]
    fn selection_follows_items_that_remain() {
        let state = GridState::new(2, false, Sections::ByDate);
        state.set_items(items(10));
        state.inner.borrow_mut().toggle(3);
        state.inner.borrow_mut().toggle(7);
        assert_eq!(state.selection_count(), 2);
        let remaining: Vec<_> = state.items().iter().take(5).copied().collect();
        state.set_items(Arc::new(remaining));
        assert_eq!(state.selection(), vec![AssetId(4)]);
    }

    #[test]
    fn keyboard_moves_and_extends_the_selection() {
        let state = GridState::new(2, true, Sections::None);
        state.set_items(items(30));
        let mut inner = state.inner.borrow_mut();
        inner.ensure_layout(1000.0, 700.0);
        inner.cursor = Some(0);
        assert!(inner.move_cursor(&Key::Named(Named::ArrowRight), false));
        assert_eq!(inner.cursor, Some(1));
        assert!(inner.move_cursor(&Key::Named(Named::ArrowDown), true));
        let below = inner.cursor.expect("cursor");
        assert!(below > 1);
        assert_eq!(inner.selected.len(), below);
    }
}
