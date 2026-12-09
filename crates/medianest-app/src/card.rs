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

/// A picture of a card: its pixels and the quarter turns it is shown with.
pub type Picture = (Handle, u8);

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

pub struct Card<'a, Message> {
    picture: Option<Picture>,
    kicker: Option<&'a str>,
    title: &'a str,
    subtitle: &'a str,
    /// The hero's height; a card is as tall as its width sets.
    hero: Option<f32>,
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
    /// A card titled `title`, as wide as the space it is given. With no
    /// picture it shows its placeholder icon.
    pub fn new(title: &'a str) -> Self {
        Self {
            picture: None,
            kicker: None,
            title,
            subtitle: "",
            hero: None,
            placeholder: None,
            badge: None,
            on_press: None,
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
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &Limits) -> Node {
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
        let corner = if self.hero.is_some() {
            radius::XL
        } else {
            radius::LARGE
        };
        let caption = if self.hero.is_some() || self.title.is_empty() {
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
            Some((handle, turns)) => {
                draw_cover(renderer, handle, bounds, clip, *turns, corner);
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

            if self.hero.is_some() {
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
            label(self.title, size::BODY, theme::MEDIUM, width),
            Point::new(picture.x, y),
            tokens.text,
            clip,
        );
        y += size::BODY * 1.35;
        if !self.subtitle.is_empty() {
            renderer.fill_text(
                label(self.subtitle, size::SMALL, theme::FONT, width),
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
        let pad = HERO_PADDING;
        let title_size = size::HEADLINE;
        let line = |size: f32| size * 1.35;
        let mut block = line(title_size);
        if !self.subtitle.is_empty() {
            block += line(size::SMALL);
        }
        if self.kicker.is_some() {
            block += line(size::SMALL) + 2.0;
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
