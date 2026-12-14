//! Cards: a picture with its title and a line about it underneath. Home,
//! Tags and Similar show their collections as cards, so every collection
//! looks and behaves the same. The one card at the top of a page, the hero,
//! writes its title over the picture instead.

use iced::advanced::layout::{Limits, Node};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::svg::Svg;
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::border::Radius;
use iced::mouse::{self, Cursor};
use iced::widget::image::Handle;
use iced::{
    Background, Border, Color, Element, Event, Length, Point, Radians, Rectangle, Renderer, Size,
    Theme, Vector,
};

use crate::grid::{draw_cover, label};
use crate::icons::Icon;
use crate::theme::{self, radius, size};

/// Space between cards, in every collection.
pub const GAP: f32 = 10.0;
/// The widest a card in a collection grows before another column fits.
pub const MAX_WIDTH: f32 = 300.0;
/// A card's picture is this much as tall as it is wide.
const PICTURE_RATIO: f32 = 0.75;
/// The title and subtitle under a card's picture.
const CAPTION_HEIGHT: f32 = 46.0;
/// The space around the hero's words.
const HERO_PADDING: f32 = 28.0;
/// A tile at least this many square pixels is a large one: its words are
/// larger too.
const LARGE_TILE_AREA: f32 = 60_000.0;
/// Space between the pictures of a mosaic.
const MOSAIC_GAP: f32 = 3.0;
/// The share of a mosaic's width its large picture takes.
pub const MOSAIC_MAIN: f32 = 0.6;

/// A picture of a card: its pixels and the quarter turns it is shown with.
pub type Picture = (Handle, u8);

/// `text` cut short with an ellipsis if it is wider than `width`, so a long
/// title or a narrow card never runs over its edge.
fn fitted(text: &str, size: f32, font: iced::Font, width: f32) -> String {
    if theme::text_width(text, size, font) <= width {
        return text.to_owned();
    }
    let mut kept: Vec<char> = text.chars().collect();
    while !kept.is_empty() {
        kept.pop();
        let shortened: String = kept.iter().collect::<String>().trim_end().to_owned() + "…";
        if theme::text_width(&shortened, size, font) <= width {
            return shortened;
        }
    }
    String::new()
}

/// The height of a card `width` wide, with its caption.
#[must_use]
pub fn height(width: f32) -> f32 {
    (width * PICTURE_RATIO).round() + CAPTION_HEIGHT
}

/// Cards of one width in as many columns as fit, none wider than
/// [`MAX_WIDTH`].
pub fn grid<'a, Message: Clone + 'a>(
    cards: impl IntoIterator<Item = Card<'a, Message>>,
) -> Element<'a, Message> {
    iced::widget::grid(cards.into_iter().map(Element::from))
        .fluid(MAX_WIDTH)
        .spacing(GAP)
        .height(Length::Shrink)
        .into()
}

/// The cards of a [`grid`] of `count` cards, `width` wide with its top
/// `top` pixels down the page, that are within `reach` pixels of the screen,
/// which is `screen` tall and scrolled `scrolled` pixels. Cards are in
/// reading order, so the answer is a range of them.
#[must_use]
pub fn in_reach(
    count: usize,
    width: f32,
    top: f32,
    (scrolled, screen): (f32, f32),
    reach: f32,
) -> std::ops::Range<usize> {
    // The grid's own rule: as many columns as fit cards no wider than
    // `MAX_WIDTH`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let columns = (((width + GAP) / (MAX_WIDTH + GAP)).ceil() as usize).max(1);
    #[allow(clippy::cast_precision_loss)]
    let cell = (width - GAP * (columns - 1) as f32) / columns as f32;
    let row = height(cell) + GAP;
    let first = ((scrolled - reach - top) / row).floor().max(0.0);
    let last = ((scrolled + screen + reach - top) / row).ceil().max(0.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (first, last) = (first as usize * columns, last as usize * columns);
    first.min(count)..last.min(count)
}

pub struct Card<'a, Message> {
    picture: Option<Picture>,
    kicker: Option<&'a str>,
    title: &'a str,
    subtitle: &'a str,
    /// The hero's height; a card is as tall as its width sets.
    hero: Option<f32>,
    /// A tile of a fixed size with its words over the picture.
    tile: Option<Size>,
    /// The other pictures of a mosaic, after the first.
    more: Vec<Picture>,
    placeholder: Option<Icon>,
    badge: Option<Icon>,
    on_press: Option<Message>,
    /// Reached with the keyboard: drawn with a ring.
    focused: bool,
}

impl<Message> std::fmt::Debug for Card<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Card")
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

impl<'a, Message> Card<'a, Message> {
    /// A card titled `title`, as wide as the space it is given. With no
    /// picture it shows its placeholder icon.
    pub fn new(title: &'a str) -> Self {
        Self {
            picture: None,
            kicker: None,
            title,
            subtitle: "",
            hero: None,
            tile: None,
            more: Vec::new(),
            placeholder: None,
            badge: None,
            on_press: None,
            focused: false,
        }
    }

    /// The large card at the top of a page, `height` tall, with its words
    /// over the picture.
    pub fn hero(title: &'a str, height: f32) -> Self {
        Self {
            hero: Some(height),
            ..Self::new(title)
        }
    }

    /// A card exactly `size`, with its title and subtitle over the picture:
    /// the cards of a river, which differ in size by what they hold.
    pub fn tile(title: &'a str, size: Size) -> Self {
        Self {
            tile: Some(size),
            ..Self::new(title)
        }
    }

    /// Two more pictures after the first, which then shows as a mosaic: one
    /// large beside two stacked.
    #[must_use]
    pub fn mosaic(mut self, more: Vec<Picture>) -> Self {
        self.more = more;
        self
    }

    #[must_use]
    pub fn picture(mut self, picture: Option<Picture>) -> Self {
        self.picture = picture;
        self
    }

    #[must_use]
    pub fn subtitle(mut self, subtitle: &'a str) -> Self {
        self.subtitle = subtitle;
        self
    }

    /// A short line above the hero's title, such as "On this day".
    #[must_use]
    pub fn kicker(mut self, kicker: &'a str) -> Self {
        self.kicker = Some(kicker);
        self
    }

    #[must_use]
    pub fn placeholder(mut self, icon: Icon) -> Self {
        self.placeholder = Some(icon);
        self
    }

    /// A small round mark in the top corner.
    #[must_use]
    pub fn badge(mut self, icon: Icon) -> Self {
        self.badge = Some(icon);
        self
    }

    /// Whether the keyboard has reached the card.
    #[must_use]
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }
}

#[derive(Debug, Default)]
struct State {
    pressed: bool,
    /// What the card was last drawn as. A redraw is asked for only when
    /// hovering changes, not for every move of the pointer over the page.
    hovered: bool,
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Card<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        match self.tile {
            Some(size) => Size::new(Length::Fixed(size.width), Length::Fixed(size.height)),
            None => Size::new(Length::Fill, Length::Shrink),
        }
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &Limits) -> Node {
        if let Some(size) = self.tile {
            return Node::new(size);
        }
        let width = limits.max().width;
        let height = self.hero.unwrap_or_else(|| height(width));
        Node::new(limits.resolve(Length::Fill, Length::Fixed(height), Size::ZERO))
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
        let Some(message) = &self.on_press else {
            return;
        };
        let state = tree.state.downcast_mut::<State>();
        let over = cursor.is_over(layout.bounds());
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if over => {
                state.pressed = true;
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.pressed => {
                state.pressed = false;
                if over {
                    shell.publish(message.clone());
                    shell.capture_event();
                }
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
                if over != state.hovered =>
            {
                state.hovered = over;
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if self.on_press.is_some() && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::svg::Renderer as _;

        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let tokens = theme::tokens(theme);
        let over = self.hero.is_some() || self.tile.is_some();
        let corner = if self.hero.is_some() {
            radius::XL
        } else {
            radius::LARGE
        };
        let caption = if over || self.title.is_empty() {
            0.0
        } else {
            CAPTION_HEIGHT
        };
        let card = bounds;
        let bounds = Rectangle {
            height: (card.height - caption).max(0.0),
            ..card
        };

        renderer.with_layer(clip, |renderer| match &self.picture {
            None => {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border::default().rounded(corner),
                        ..Quad::default()
                    },
                    tokens.sunken,
                );
                if let Some(icon) = self.placeholder {
                    let edge = 32.0;
                    let at = bounds.center() - Vector::new(edge / 2.0, edge / 2.0);
                    renderer.draw_svg(
                        Svg::new(icon.handle()).color(tokens.faint),
                        Rectangle::new(at, Size::new(edge, edge)),
                        clip,
                    );
                }
            }
            // Drawn square: a picture cropped to fill its box would lose its
            // rounded corners, so the card rounds them itself, below.
            Some((handle, turns)) if self.more.len() >= 2 => {
                self.draw_mosaic(renderer, (handle, *turns), bounds, clip);
            }
            Some((handle, turns)) => {
                draw_cover(renderer, handle, bounds, clip, *turns, 0.0);
            }
        });

        // Above the pictures, which a layer draws over its shapes: the
        // corners they overflowed, painted over in the color behind the card.
        if self.picture.is_some()
            && let Some(rim) = bounds.expand(corner).intersection(viewport)
        {
            renderer.with_layer(rim, |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds: bounds.expand(corner),
                        border: Border {
                            color: tokens.canvas,
                            width: corner,
                            radius: (corner * 2.0).into(),
                        },
                        ..Quad::default()
                    },
                    Background::Color(Color::TRANSPARENT),
                );
            });
        }

        // Above the pictures, which a layer draws over its shapes.
        renderer.with_layer(clip, |renderer| {
            let hovered = self.on_press.is_some() && cursor.is_over(card);
            let pressed = tree.state.downcast_ref::<State>().pressed;
            if hovered || pressed {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border::default().rounded(corner),
                        ..Quad::default()
                    },
                    Color::from_rgba(0.0, 0.0, 0.0, if pressed { 0.18 } else { 0.08 }),
                );
            }

            if self.focused {
                // A light ring with the accent inside it, inside the card so
                // a neighbour's picture cannot cover it: seen on any photo.
                for (inset, width, color) in
                    [(2.5, 5.0, theme::ON_PHOTO), (5.5, 2.0, tokens.accent)]
                {
                    renderer.fill_quad(
                        Quad {
                            bounds: bounds.shrink(inset),
                            border: Border {
                                color,
                                width,
                                radius: (corner - inset + width / 2.0).max(0.0).into(),
                            },
                            ..Quad::default()
                        },
                        Color::TRANSPARENT,
                    );
                }
            }
            if over {
                self.draw_over(renderer, bounds, clip, corner, &tokens);
            } else if caption > 0.0 {
                self.draw_caption(renderer, bounds, clip, &tokens);
            }

            if let Some(icon) = self.badge {
                let mark = Rectangle::new(
                    Point::new(bounds.x + bounds.width - 38.0, bounds.y + 10.0),
                    Size::new(28.0, 28.0),
                );
                renderer.fill_quad(
                    Quad {
                        bounds: mark,
                        border: Border::default().rounded(radius::PILL),
                        ..Quad::default()
                    },
                    theme::SCRIM,
                );
                renderer.draw_svg(
                    Svg::new(icon.handle()).color(theme::ON_PHOTO),
                    mark.shrink(6.0),
                    clip,
                );
            }
        });
    }
}

impl<Message> Card<'_, Message> {
    /// The title and subtitle under the picture, which ends at
    /// `picture.y + picture.height`.
    fn draw_caption(
        &self,
        renderer: &mut Renderer,
        picture: Rectangle,
        clip: Rectangle,
        tokens: &theme::Tokens,
    ) {
        use iced::advanced::text::Renderer as _;

        let width = picture.width;
        let mut y = picture.y + picture.height + 8.0;
        renderer.fill_text(
            label(
                &fitted(self.title, size::BODY, theme::MEDIUM, width),
                size::BODY,
                theme::MEDIUM,
                width,
            ),
            Point::new(picture.x, y),
            tokens.text,
            clip,
        );
        y += size::BODY * 1.35;
        if !self.subtitle.is_empty() {
            renderer.fill_text(
                label(
                    &fitted(self.subtitle, size::SMALL, theme::FONT, width),
                    size::SMALL,
                    theme::FONT,
                    width,
                ),
                Point::new(picture.x, y),
                tokens.muted,
                clip,
            );
        }
    }

    /// The hero's kicker, title and subtitle over a shade at the bottom.
    fn draw_over(
        &self,
        renderer: &mut Renderer,
        bounds: Rectangle,
        clip: Rectangle,
        corner: f32,
        tokens: &theme::Tokens,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::text::Renderer as _;

        if self.title.is_empty() {
            return;
        }
        // The hero speaks loudest; a tile's words follow the room it has.
        let (pad, title_size, small) = match self.tile {
            None => (HERO_PADDING, size::HEADLINE, size::SMALL),
            Some(tile) if tile.width * tile.height >= LARGE_TILE_AREA => {
                (18.0, size::TITLE, size::SMALL)
            }
            Some(_) => (12.0, size::BODY, size::CAPTION),
        };
        let line = |size: f32| size * 1.35;
        let mut block = line(title_size);
        if !self.subtitle.is_empty() {
            block += line(small);
        }
        if self.kicker.is_some() {
            block += line(small) + 2.0;
        }
        let on_picture = self.picture.is_some();
        let text_color = if on_picture {
            theme::ON_PHOTO
        } else {
            tokens.text
        };
        let soft_color = if on_picture {
            Color::from_rgba(1.0, 1.0, 1.0, 0.85)
        } else {
            tokens.muted
        };
        if on_picture {
            // Tall and eased, so the words read on a white page or sky too.
            let shade_height = (block + pad * 2.0 + pad * 2.0).min(bounds.height);
            let shade = Rectangle {
                y: bounds.y + bounds.height - shade_height,
                height: shade_height,
                ..bounds
            };
            renderer.fill_quad(
                Quad {
                    bounds: shade,
                    border: Border::default().rounded(Radius {
                        top_left: 0.0,
                        top_right: 0.0,
                        bottom_right: corner,
                        bottom_left: corner,
                    }),
                    ..Quad::default()
                },
                Background::Gradient(iced::Gradient::Linear(
                    iced::gradient::Linear::new(Radians(std::f32::consts::PI))
                        .add_stop(0.0, Color::from_rgba(0.0, 0.0, 0.0, 0.0))
                        .add_stop(0.3, Color::from_rgba(0.0, 0.0, 0.0, 0.56))
                        .add_stop(1.0, Color::from_rgba(0.0, 0.0, 0.0, 0.76)),
                )),
            );
        }
        let width = (bounds.width - pad * 2.0).max(0.0);
        let mut y = bounds.y + bounds.height - pad - block;
        let x = bounds.x + pad;
        if let Some(kicker) = self.kicker {
            renderer.fill_text(
                label(
                    &fitted(kicker, small, theme::MEDIUM, width),
                    small,
                    theme::MEDIUM,
                    width,
                ),
                Point::new(x, y),
                text_color,
                clip,
            );
            y += line(small) + 2.0;
        }
        renderer.fill_text(
            label(
                &fitted(self.title, title_size, theme::SEMIBOLD, width),
                title_size,
                theme::SEMIBOLD,
                width,
            ),
            Point::new(x, y),
            text_color,
            clip,
        );
        y += line(title_size);
        if !self.subtitle.is_empty() {
            renderer.fill_text(
                label(
                    &fitted(self.subtitle, small, theme::FONT, width),
                    small,
                    theme::FONT,
                    width,
                ),
                Point::new(x, y),
                soft_color,
                clip,
            );
        }
    }

    /// The first picture large on the left, the other two stacked beside it.
    fn draw_mosaic(
        &self,
        renderer: &mut Renderer,
        first: (&Handle, u8),
        area: Rectangle,
        clip: Rectangle,
    ) {
        let wide = ((area.width - MOSAIC_GAP) * MOSAIC_MAIN).round();
        let side = area.width - MOSAIC_GAP - wide;
        let half = ((area.height - MOSAIC_GAP) / 2.0).round();
        let cells = [
            (
                first,
                Rectangle {
                    width: wide,
                    ..area
                },
                0.0,
            ),
            (
                (&self.more[0].0, self.more[0].1),
                Rectangle {
                    x: area.x + wide + MOSAIC_GAP,
                    width: side,
                    height: half,
                    ..area
                },
                0.0,
            ),
            (
                (&self.more[1].0, self.more[1].1),
                Rectangle {
                    x: area.x + wide + MOSAIC_GAP,
                    y: area.y + half + MOSAIC_GAP,
                    width: side,
                    height: area.height - half - MOSAIC_GAP,
                },
                0.0,
            ),
        ];
        for ((handle, turns), cell, radius) in cells {
            draw_cover(renderer, handle, cell, clip, turns, radius);
        }
    }
}

impl<'a, Message: Clone + 'a> From<Card<'a, Message>> for Element<'a, Message> {
    fn from(card: Card<'a, Message>) -> Self {
        Element::new(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_rows_near_the_screen_are_in_reach() {
        // 1000 wide: four columns of 242.5, rows of about 238.
        let all = in_reach(100, 1000.0, 0.0, (0.0, 600.0), 0.0);
        assert_eq!(all.start, 0);
        assert!(
            all.end.is_multiple_of(4) && (12..=16).contains(&all.end),
            "{all:?}"
        );
        let scrolled = in_reach(200, 1000.0, 0.0, (5000.0, 600.0), 300.0);
        assert!(scrolled.start > 60 && scrolled.end < 120, "{scrolled:?}");
        assert!(scrolled.start.is_multiple_of(4));
        // Short collections are whole, and the range never passes the end.
        assert_eq!(in_reach(3, 1000.0, 0.0, (0.0, 600.0), 300.0), 0..3);
        assert_eq!(in_reach(10, 1000.0, 0.0, (9000.0, 600.0), 300.0), 10..10);
    }

    #[test]
    fn text_that_fits_is_left_alone_and_the_rest_ends_in_an_ellipsis() {
        let font = theme::FONT;
        assert_eq!(fitted("Paris", size::BODY, font, 400.0), "Paris");
        let cut = fitted(
            "A very long title for a very small card",
            size::BODY,
            font,
            90.0,
        );
        assert!(cut.ends_with('…'), "{cut}");
        assert!(theme::text_width(&cut, size::BODY, font) <= 90.0);
        assert_eq!(fitted("Paris", size::BODY, font, 1.0), "");
    }
}
