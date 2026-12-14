//! Menus: short lists of actions floating over the page, opened from a
//! button or by a secondary click, closed by a click anywhere else.

use iced::widget::{Space, button, column, container, mouse_area, opaque, pin, row, stack, text};
use iced::{Alignment, Color, Element, Length, Padding, Point, Size, Theme};

use crate::icons::{self, Icon};
use crate::theme::{self, size, space};
use crate::widgets::{self, HEADER_HEIGHT};

/// The narrowest a menu is; it widens to fit its longest entry.
const MIN_WIDTH: f32 = 272.0;
const ICON_SIZE: f32 = 18.0;
const CHECK_SIZE: f32 = 16.0;
/// Each row's padding on the left and on the right.
const ROW_PADDING: f32 = 12.0;
const ROW_HEIGHT: f32 = 36.0;
const ROW_SPACING: f32 = 2.0;
/// The line between groups, with the space around it.
const DIVIDER_HEIGHT: f32 = 9.0;

/// One action in a menu.
#[derive(Clone, Debug)]
pub struct Entry<Message> {
    icon: Icon,
    label: String,
    /// Said on the right: a count or a shortcut.
    detail: Option<String>,
    message: Message,
    destructive: bool,
    /// For a setting: whether it is on, shown as a check on the right.
    checked: Option<bool>,
    /// For a rating: the current one, and what each of 0 to 5 stars sends.
    stars: Option<(u8, Vec<Message>)>,
}

impl<Message> Entry<Message> {
    pub fn new(icon: Icon, label: impl Into<String>, message: Message) -> Self {
        Self {
            icon,
            label: label.into(),
            detail: None,
            message,
            destructive: false,
            checked: None,
            stars: None,
        }
    }

    /// A row of five stars showing `current`; pressing the current one
    /// clears the rating.
    pub fn rating(current: u8, rate: impl Fn(u8) -> Message) -> Self {
        Self {
            stars: Some((current, (0..=5).map(&rate).collect())),
            ..Self::new(icons::STAR, "Rating", rate(current))
        }
    }

    /// A setting that the entry turns on or off.
    #[must_use]
    pub fn checked(self, on: bool) -> Self {
        Self {
            checked: Some(on),
            ..self
        }
    }

    #[must_use]
    pub fn destructive(self) -> Self {
        Self {
            destructive: true,
            ..self
        }
    }

    /// A count or shortcut on the right of the entry.
    #[must_use]
    pub fn detail(self, detail: impl Into<String>) -> Self {
        Self {
            detail: Some(detail.into()),
            ..self
        }
    }

    fn map<B>(self, f: &impl Fn(Message) -> B) -> Entry<B> {
        Entry {
            icon: self.icon,
            label: self.label,
            detail: self.detail,
            message: f(self.message),
            destructive: self.destructive,
            checked: self.checked,
            stars: self
                .stars
                .map(|(current, messages)| (current, messages.into_iter().map(f).collect())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Anchor {
    /// Under the header's buttons on the right.
    TopRight,
    /// At a point in the window, as for a secondary click.
    At(Point),
}

/// Groups of entries, with a line between groups.
#[derive(Clone, Debug)]
pub struct Menu<Message> {
    anchor: Anchor,
    groups: Vec<Vec<Entry<Message>>>,
}

impl<Message> Menu<Message> {
    /// A menu opened from a header button on the right.
    pub fn top_right(entries: Vec<Entry<Message>>) -> Self {
        Self {
            anchor: Anchor::TopRight,
            groups: vec![entries],
        }
    }

    /// A menu at a point in the window.
    pub fn at(point: Point, entries: Vec<Entry<Message>>) -> Self {
        Self {
            anchor: Anchor::At(point),
            groups: vec![entries],
        }
    }

    /// The menu with another group of entries after a line.
    #[must_use]
    pub fn group(mut self, entries: Vec<Entry<Message>>) -> Self {
        if !entries.is_empty() {
            self.groups.push(entries);
        }
        self
    }

    pub fn map<B>(self, f: impl Fn(Message) -> B) -> Menu<B> {
        Menu {
            anchor: self.anchor,
            groups: self
                .groups
                .into_iter()
                .map(|group| group.into_iter().map(|entry| entry.map(&f)).collect())
                .collect(),
        }
    }

    /// As wide as the longest entry needs, with a clear gap before any
    /// shortcut or count.
    fn width(&self) -> f32 {
        let entry = |entry: &Entry<Message>| {
            if entry.stars.is_some() {
                return 0.0;
            }
            let mut width = 2.0 * ROW_PADDING
                + ICON_SIZE
                + space::M
                + theme::text_width(&entry.label, size::BODY, theme::FONT);
            if let Some(detail) = &entry.detail {
                width += space::XL + theme::text_width(detail, size::SMALL, theme::FONT);
            }
            if entry.checked.is_some() {
                width += space::M + CHECK_SIZE;
            }
            width + 2.0 * space::XS
        };
        self.groups
            .iter()
            .flatten()
            .map(entry)
            .fold(MIN_WIDTH, f32::max)
    }

    #[allow(clippy::cast_precision_loss)]
    fn height(&self) -> f32 {
        let rows: usize = self.groups.iter().map(Vec::len).sum();
        rows as f32 * (ROW_HEIGHT + ROW_SPACING)
            + self.groups.len().saturating_sub(1) as f32 * DIVIDER_HEIGHT
            + 2.0 * space::XS
    }
}

impl<Message: Clone + 'static> Menu<Message> {
    fn stars(current: u8, messages: &[Message]) -> Element<'_, Message> {
        let mut line = row![
            icons::STAR.view(ICON_SIZE),
            text("Rating")
                .size(size::BODY)
                .width(Length::Fill)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(space::M)
        .align_y(Alignment::Center);
        for value in 1..=5u8 {
            let filled = value <= current;
            let star = (if filled {
                icons::STAR_FILLED
            } else {
                icons::STAR
            })
            .view(ICON_SIZE)
            .style(move |theme: &Theme, _| iced::widget::svg::Style {
                color: Some(if filled {
                    theme::tokens(theme).accent_text
                } else {
                    theme::tokens(theme).faint
                }),
            });
            let message = messages[usize::from(if value == current { 0 } else { value })].clone();
            line = line.push(button(star).padding(3).style(theme::icon).on_press(message));
        }
        container(line)
            .width(Length::Fill)
            .height(ROW_HEIGHT)
            .padding(Padding {
                left: ROW_PADDING,
                right: 6.0,
                top: 0.0,
                bottom: 0.0,
            })
            .center_y(ROW_HEIGHT)
            .into()
    }

    fn entry(entry: &Entry<Message>) -> Element<'_, Message> {
        if let Some((current, messages)) = &entry.stars {
            return Self::stars(*current, messages);
        }
        let destructive = entry.destructive;
        let color = move |theme: &Theme| {
            let t = theme::tokens(theme);
            if destructive { t.danger } else { t.text }
        };
        let mut content = row![
            entry.icon.view(ICON_SIZE).style(move |theme: &Theme, _| {
                iced::widget::svg::Style {
                    color: Some(color(theme)),
                }
            }),
            text(entry.label.as_str())
                .size(size::BODY)
                .width(Length::Fill)
                .wrapping(text::Wrapping::None)
                .style(move |theme: &Theme| text::Style {
                    color: Some(color(theme)),
                }),
        ]
        .spacing(space::M)
        .align_y(Alignment::Center);
        if let Some(detail) = &entry.detail {
            content = content.push(widgets::muted(detail.as_str()));
        }
        if let Some(on) = entry.checked {
            content = content.push(
                icons::CHECK
                    .view(CHECK_SIZE)
                    .style(move |theme: &Theme, _| iced::widget::svg::Style {
                        color: Some(if on {
                            theme::tokens(theme).accent_text
                        } else {
                            Color::TRANSPARENT
                        }),
                    }),
            );
        }
        button(content)
            .width(Length::Fill)
            .height(ROW_HEIGHT)
            .padding(Padding::from([8.0, ROW_PADDING]))
            .style(theme::row)
            .on_press(entry.message.clone())
            .into()
    }

    /// The menu as a layer over the window, dismissed by a press outside
    /// it. `window` is the window's size, so the menu stays inside it.
    pub fn layer<'a>(&'a self, window: Size, dismiss: Message) -> Element<'a, Message> {
        let mut list = column![].spacing(ROW_SPACING);
        for (index, group) in self.groups.iter().enumerate() {
            if index > 0 {
                list = list.push(
                    container(widgets::divider())
                        .padding(Padding::from([4, 8]))
                        .height(DIVIDER_HEIGHT - ROW_SPACING),
                );
            }
            for entry in group {
                list = list.push(Self::entry(entry));
            }
        }
        let width = self.width().min(window.width - 16.0);
        // Only the menu itself takes presses: the space around it belongs to
        // the dismissing layer underneath.
        let card = opaque(
            container(list)
                .width(width)
                .padding(space::XS)
                .style(theme::floating),
        );
        let height = self.height();
        let placed: Element<'a, Message> = match self.anchor {
            Anchor::TopRight => container(card)
                .width(Length::Fill)
                .align_right(Length::Fill)
                .padding(Padding {
                    top: HEADER_HEIGHT - 6.0,
                    right: 12.0,
                    ..Padding::ZERO
                })
                .into(),
            Anchor::At(point) => {
                let x = point.x.min(window.width - width - 8.0).max(8.0);
                let y = if point.y + height > window.height - 8.0 {
                    (point.y - height).max(8.0)
                } else {
                    point.y
                };
                pin(card).position(Point::new(x, y)).into()
            }
        };
        stack![
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(dismiss.clone())
                .on_right_press(dismiss),
            placed,
        ]
        .into()
    }
}
