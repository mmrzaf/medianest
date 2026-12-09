//! Cards: a picture, or a mosaic of three, with its title and a line about
//! it underneath. Home, Tags, Places and Similar show their collections as
//! cards, so every collection looks and behaves the same. The one card at
//! the top of a page writes its title over the picture instead.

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
    Theme,
};

use crate::grid::{draw_cover, label};
use crate::icons::Icon;
use crate::theme::{self, radius, size};

/// Space between cards, in every collection.
pub const GAP: f32 = 10.0;
/// Space between the pictures of a mosaic, each rounded like a card.
const MOSAIC_GAP: f32 = 4.0;

/// How much a card says, which sets its type sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emphasis {
    /// One of many small cards.
    Small,
    Regular,
    /// The large card at the top of a page.
    Hero,
}

impl Emphasis {
    fn title_size(self) -> f32 {
        match self {
            Self::Small => size::BODY,
            Self::Regular => size::LEAD,
            Self::Hero => size::HEADLINE,
        }
    }

    fn padding(self) -> f32 {
        match self {
            Self::Small | Self::Regular => 0.0,
            Self::Hero => 28.0,
        }
    }

    /// The caption's height under the picture; the hero has none.
    fn caption_height(self) -> f32 {
        match self {
            Self::Small => 46.0,
            Self::Regular => 50.0,
            Self::Hero => 0.0,
        }
    }

    fn radius(self) -> f32 {
        match self {
            Self::Hero => radius::XL,
            _ => radius::LARGE,
        }
    }
}

/// A picture of a card: its pixels and the quarter turns it is shown with.
pub type Picture = (Handle, u8);

pub struct Card<'a, Message> {
    pictures: Vec<Picture>,
    kicker: Option<&'a str>,
    title: &'a str,
    subtitle: &'a str,
    height: Length,
    emphasis: Emphasis,
    placeholder: Option<Icon>,
    badge: Option<Icon>,
    on_press: Option<Message>,
}

impl<Message> std::fmt::Debug for Card<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Card")
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

impl<'a, Message> Card<'a, Message> {
    /// A card titled `title` that fills the space it is given. With no
    /// pictures it shows its placeholder icon.
    pub fn new(title: &'a str) -> Self {
        Self {
            pictures: Vec::new(),
            kicker: None,
            title,
            subtitle: "",
            height: Length::Fill,
            emphasis: Emphasis::Regular,
            placeholder: None,
            badge: None,
            on_press: None,
        }
    }

    /// One picture, or three for a mosaic; any other number shows the first.
    #[must_use]
    pub fn pictures(mut self, pictures: Vec<Picture>) -> Self {
        self.pictures = pictures;
        self
    }

    /// A fixed height, for a card that stands alone.
    #[must_use]
    pub fn height(mut self, height: f32) -> Self {
        self.height = Length::Fixed(height);
        self
    }

    #[must_use]
    pub fn subtitle(mut self, subtitle: &'a str) -> Self {
        self.subtitle = subtitle;
        self
    }

    /// A short line above the title, such as "On this day".
    #[must_use]
    pub fn kicker(mut self, kicker: &'a str) -> Self {
        self.kicker = Some(kicker);
        self
    }

    #[must_use]
    pub fn emphasis(mut self, emphasis: Emphasis) -> Self {
        self.emphasis = emphasis;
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

    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }
}

#[derive(Debug, Default)]
struct State {
    pressed: bool,
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Card<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, self.height)
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &Limits) -> Node {
        Node::new(limits.resolve(Length::Fill, self.height, Size::ZERO))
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
            Event::Mouse(mouse::Event::CursorMoved { .. }) => shell.request_redraw(),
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
        let corner = self.emphasis.radius();
        let caption = if self.title.is_empty() {
            0.0
        } else {
            self.emphasis.caption_height()
        };
        let card = bounds;
        let bounds = Rectangle {
            height: (card.height - caption).max(0.0),
            ..card
        };

        renderer.with_layer(clip, |renderer| {
            match self.pictures.as_slice() {
                [] => {
                    renderer.fill_quad(
                        Quad {
                            bounds,
                            border: Border::default().rounded(corner),
                            ..Quad::default()
                        },
                        tokens.sunken,
                    );
                    if let Some(icon) = self.placeholder {
                        let edge = if self.emphasis == Emphasis::Small {
                            32.0
                        } else {
                            48.0
                        };
                        let center = bounds.center();
                        // Above the hero's title, so the two never overlap.
                        let lift = if caption > 0.0 { 0.0 } else { 12.0 };
                        let y = (center.y - edge / 2.0 - lift).max(bounds.y + 12.0);
                        renderer.draw_svg(
                            Svg::new(icon.handle()).color(tokens.faint),
                            Rectangle::new(
                                Point::new(center.x - edge / 2.0, y),
                                Size::new(edge, edge),
                            ),
                            clip,
                        );
                    }
                }
                [first, second, third] if bounds.width > 3.0 * MOSAIC_GAP => {
                    let left = ((bounds.width - MOSAIC_GAP) * 2.0 / 3.0).round();
                    let right = bounds.width - left - MOSAIC_GAP;
                    let half = ((bounds.height - MOSAIC_GAP) / 2.0).round();
                    let big = Rectangle {
                        width: left,
                        ..bounds
                    };
                    let top = Rectangle {
                        x: bounds.x + left + MOSAIC_GAP,
                        width: right,
                        height: half,
                        ..bounds
                    };
                    let bottom = Rectangle {
                        y: bounds.y + half + MOSAIC_GAP,
                        height: bounds.height - half - MOSAIC_GAP,
                        ..top
                    };
                    draw_cover(renderer, &first.0, big, clip, first.1, corner);
                    draw_cover(renderer, &second.0, top, clip, second.1, corner);
                    draw_cover(renderer, &third.0, bottom, clip, third.1, corner);
                }
                [first, ..] => draw_cover(renderer, &first.0, bounds, clip, first.1, corner),
            }
        });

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

            if caption > 0.0 {
                self.draw_caption(renderer, bounds, clip, &tokens);
            } else {
                self.draw_text(renderer, bounds, clip, corner, &tokens);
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

        let title_size = self.emphasis.title_size();
        let width = picture.width;
        let mut y = picture.y + picture.height + 8.0;
        renderer.fill_text(
            label(self.title, title_size, theme::MEDIUM, width),
            Point::new(picture.x, y),
            tokens.text,
            clip,
        );
        y += title_size * 1.35;
        if !self.subtitle.is_empty() {
            renderer.fill_text(
                label(self.subtitle, size::SMALL, theme::FONT, width),
                Point::new(picture.x, y),
                tokens.muted,
                clip,
            );
        }
    }

    /// The title, subtitle and kicker over a shade at the bottom.
    fn draw_text(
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
        let pad = self.emphasis.padding();
        let title_size = self.emphasis.title_size();
        let line = |size: f32| size * 1.35;
        let mut block = line(title_size);
        if !self.subtitle.is_empty() {
            block += line(size::SMALL);
        }
        if self.kicker.is_some() {
            block += line(size::SMALL) + 2.0;
        }
        let on_picture = !self.pictures.is_empty();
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
            let shade_height = (block + pad * 2.0 + 56.0).min(bounds.height);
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
                        .add_stop(0.4, Color::from_rgba(0.0, 0.0, 0.0, 0.32))
                        .add_stop(1.0, Color::from_rgba(0.0, 0.0, 0.0, 0.74)),
                )),
            );
        }
        let width = (bounds.width - pad * 2.0).max(0.0);
        let mut y = bounds.y + bounds.height - pad - block;
        let x = bounds.x + pad;
        if let Some(kicker) = self.kicker {
            renderer.fill_text(
                label(kicker, size::SMALL, theme::MEDIUM, width),
                Point::new(x, y),
                soft_color,
                clip,
            );
            y += line(size::SMALL) + 2.0;
        }
        renderer.fill_text(
            label(self.title, title_size, theme::SEMIBOLD, width),
            Point::new(x, y),
            text_color,
            clip,
        );
        y += line(title_size);
        if !self.subtitle.is_empty() {
            renderer.fill_text(
                label(self.subtitle, size::SMALL, theme::FONT, width),
                Point::new(x, y),
                soft_color,
                clip,
            );
        }
    }
}

impl<'a, Message: Clone + 'a> From<Card<'a, Message>> for Element<'a, Message> {
    fn from(card: Card<'a, Message>) -> Self {
        Element::new(card)
    }
}

/// Places cards of the given `(width, height)` spans in a grid `columns`
/// wide, each in the first free spot from the top, and returns their
/// `(column, row)`.
#[must_use]
pub fn pack(spans: &[(usize, usize)], columns: usize) -> Vec<(usize, usize)> {
    let columns = columns.max(1);
    let mut taken: Vec<Vec<bool>> = Vec::new();
    spans
        .iter()
        .map(|&(width, height)| {
            let width = width.clamp(1, columns);
            let height = height.max(1);
            let mut row = 0;
            loop {
                while taken.len() < row + height {
                    taken.push(vec![false; columns]);
                }
                let free = (0..=columns - width).find(|&column| {
                    (row..row + height).all(|r| (column..column + width).all(|c| !taken[r][c]))
                });
                if let Some(column) = free {
                    for line in &mut taken[row..row + height] {
                        for cell in &mut line[column..column + width] {
                            *cell = true;
                        }
                    }
                    return (column, row);
                }
                row += 1;
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::pack;

    #[test]
    fn cards_fill_the_first_free_spot() {
        // A large card, then small ones beside it, then a wide card below.
        let spots = pack(&[(2, 2), (1, 1), (1, 1), (1, 1), (1, 1), (2, 1)], 4);
        assert_eq!(spots, [(0, 0), (2, 0), (3, 0), (2, 1), (3, 1), (0, 2)]);
    }

    #[test]
    fn a_wide_card_waits_for_a_row_it_fits_in() {
        let spots = pack(&[(1, 1), (1, 1), (1, 1), (2, 1), (1, 1)], 4);
        assert_eq!(spots, [(0, 0), (1, 0), (2, 0), (0, 1), (3, 0)]);
    }

    #[test]
    fn spans_wider_than_the_grid_are_narrowed() {
        let spots = pack(&[(2, 2), (1, 1), (2, 1)], 1);
        assert_eq!(spots, [(0, 0), (0, 2), (0, 3)]);
    }
}
