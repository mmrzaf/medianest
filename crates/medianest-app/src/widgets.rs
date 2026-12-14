//! Pieces every page is built from, so that pages look alike.

use iced::widget::{
    Space, button, center, column, container, mouse_area, opaque, row, scrollable, stack, text,
    tooltip,
};
use iced::{Alignment, Element, Length, Padding, Theme};

use crate::icons::Icon;
use crate::theme::{self, size, space};

/// Height of a page's header bar.
pub const HEADER_HEIGHT: f32 = 56.0;
/// Height of a bar floating at the bottom of a page, such as the one for
/// the selection; notes rise above it.
pub const FLOATING_BAR_HEIGHT: f32 = 48.0;

/// A label in the interface's type.
pub fn label<'a>(content: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(content).size(size::BODY).font(theme::FONT)
}

/// Secondary text.
pub fn muted<'a>(content: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(content)
        .size(size::SMALL)
        .font(theme::FONT)
        .style(|theme: &Theme| text::Style {
            color: Some(theme::tokens(theme).muted),
        })
}

/// Text that says something went wrong.
pub fn danger<'a>(content: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(content)
        .size(size::SMALL)
        .font(theme::FONT)
        .style(|theme: &Theme| text::Style {
            color: Some(theme::tokens(theme).danger),
        })
}

/// A heading.
pub fn heading<'a>(content: impl text::IntoFragment<'a>, size: f32) -> text::Text<'a> {
    text(content).size(size).font(theme::SEMIBOLD)
}

/// A round button with an icon, explained by a tooltip.
pub fn icon_button<'a, Message: Clone + 'a>(
    icon: Icon,
    hint: &'a str,
    message: Option<Message>,
) -> Element<'a, Message> {
    let body = button(center(icon.view(20.0)).width(36).height(36))
        .padding(0)
        .style(theme::icon)
        .on_press_maybe(message);
    hint_for(body, hint)
}

/// A round icon button that shows it is switched on.
pub fn toggle_button<'a, Message: Clone + 'a>(
    icon: Icon,
    hint: &'a str,
    on: bool,
    message: Message,
) -> Element<'a, Message> {
    let body = button(center(icon.view(20.0)).width(36).height(36))
        .padding(0)
        .style(if on { theme::icon_on } else { theme::icon })
        .on_press(message);
    hint_for(body, hint)
}

/// A round button floating over a photo or video.
pub fn photo_button<'a, Message: Clone + 'a>(
    icon: Icon,
    hint: &'a str,
    message: Message,
) -> Element<'a, Message> {
    let body = button(
        center(icon.colored(20.0, theme::ON_PHOTO))
            .width(40)
            .height(40),
    )
    .padding(0)
    .style(theme::over_photo)
    .on_press(message);
    hint_for(body, hint)
}

/// Explains a control when the pointer rests on it.
pub fn hint_for<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    hint: &'a str,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(text(hint).size(size::SMALL).font(theme::FONT))
            .padding(Padding::from([5, 10]))
            .style(theme::floating),
        tooltip::Position::Bottom,
    )
    .gap(6)
    .into()
}

/// What a labelled button is for, which sets its look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The one action a screen is about.
    Primary,
    Secondary,
    /// Removes or forgets something.
    Destructive,
    /// Text only until hovered.
    Flat,
}

/// A pill button with a label, and an icon when given.
pub fn text_button<'a, Message: Clone + 'a>(
    icon: Option<Icon>,
    label_text: impl text::IntoFragment<'a>,
    message: Option<Message>,
    kind: Kind,
) -> button::Button<'a, Message> {
    let mut content = row![].spacing(space::S).align_y(Alignment::Center);
    if let Some(icon) = icon {
        content = content.push(icon.view(18.0).style(move |theme: &Theme, _| {
            let t = theme::tokens(theme);
            iced::widget::svg::Style {
                color: Some(match kind {
                    Kind::Primary => t.on_accent,
                    Kind::Destructive => iced::Color::WHITE,
                    Kind::Secondary | Kind::Flat => t.text,
                }),
            }
        }));
    }
    content = content.push(text(label_text).size(size::BODY).font(theme::MEDIUM));
    let style = match kind {
        Kind::Primary => theme::primary,
        Kind::Secondary => theme::secondary,
        Kind::Destructive => theme::destructive,
        Kind::Flat => theme::flat,
    };
    button(content)
        .padding(Padding::from([9, 18]))
        .style(style)
        .on_press_maybe(message)
}

/// A page's header: what is on its left, its title, what is on its right.
pub fn header<'a, Message: 'a>(
    start: impl Into<Element<'a, Message>>,
    title: Element<'a, Message>,
    end: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(
        row![
            container(start.into()).width(Length::FillPortion(1)),
            container(title)
                .width(Length::FillPortion(2))
                .center_x(Length::FillPortion(2)),
            container(end.into())
                .width(Length::FillPortion(1))
                .align_right(Length::FillPortion(1)),
        ]
        .align_y(Alignment::Center)
        .padding(Padding::from([0, 12])),
    )
    .height(HEADER_HEIGHT)
    .center_y(HEADER_HEIGHT)
    .into()
}

/// A title, with a line of detail under it.
pub fn title_block<'a, Message: 'a>(title: String, detail: Option<String>) -> Element<'a, Message> {
    let mut block = column![
        text(title)
            .size(size::LEAD)
            .font(theme::SEMIBOLD)
            .wrapping(text::Wrapping::None)
    ]
    .align_x(Alignment::Center);
    if let Some(detail) = detail {
        block = block.push(muted(detail).size(size::CAPTION));
    }
    block.into()
}

/// What a page shows when it has nothing to show: why, and what to do.
pub fn empty<'a, Message: Clone + 'a>(
    icon: Icon,
    title: &'a str,
    description: &'a str,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut content = column![
        container(icon.view(48.0)).style(|theme: &Theme| container::Style {
            text_color: Some(theme::tokens(theme).faint),
            ..container::Style::default()
        }),
        Space::new().height(space::S),
        heading(title, size::HEADLINE),
        container(
            muted(description)
                .size(size::LEAD)
                .align_x(text::Alignment::Center)
        )
        .max_width(440),
    ]
    .spacing(space::S)
    .align_x(Alignment::Center);
    if !actions.is_empty() {
        content = content.push(Space::new().height(space::M));
        content = content.push(column(actions).spacing(space::S).align_x(Alignment::Center));
    }
    center(content).padding(space::XXL).into()
}

/// `content` with `layer` over it, if any. The content ignores input
/// while a layer is open, and keeps its state either way: the layers are
/// always the same, so opening or closing one rebuilds nothing beneath.
pub fn layered<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    layer: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let open = layer.is_some();
    stack![
        crate::inert::inert(content, open),
        layer.unwrap_or_else(|| Space::new().into()),
    ]
    .into()
}

/// A dialog in the middle of the window, clear of its edges, over a dim
/// backdrop. Pressing the backdrop or Escape sends `dismiss`.
pub fn modal<'a, Message: Clone + 'a>(
    dialog: impl Into<Element<'a, Message>>,
    dismiss: Message,
) -> Element<'a, Message> {
    let backdrop = center(opaque(dialog)).padding(space::M).style(theme::dim);
    crate::escape::on_escape(
        opaque(mouse_area(backdrop).on_press(dismiss.clone())),
        dismiss,
    )
    .into()
}

/// The frame of a dialog: a title, the body, then buttons on the right.
pub fn dialog<'a, Message: 'a>(
    title: impl text::IntoFragment<'a>,
    body: impl Into<Element<'a, Message>>,
    buttons: Vec<Element<'a, Message>>,
    width: f32,
) -> Element<'a, Message> {
    container(
        column![
            heading(title, size::TITLE),
            body.into(),
            row![Space::new().width(Length::Fill)]
                .extend(buttons)
                .spacing(space::S)
                .align_y(Alignment::Center),
        ]
        .spacing(space::L),
    )
    .padding(space::XL)
    .max_width(width)
    .style(theme::dialog)
    .into()
}

/// A thin line between parts of a page.
pub fn divider<'a, Message: 'a>() -> Element<'a, Message> {
    container(Space::new().height(1).width(Length::Fill))
        .style(theme::hairline)
        .into()
}

/// Room around a page's content, and below it for what floats there.
pub const PAGE_PADDING: Padding = Padding {
    top: space::XS,
    right: space::XL,
    bottom: 120.0,
    left: space::XL,
};

/// A page's content, scrolling, centred and no wider than `max_width`.
pub fn page_scroll<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    max_width: f32,
) -> Element<'a, Message> {
    page_scroll_tracked(content, max_width, None::<fn(f32) -> Message>)
}

/// [`page_scroll`] that also says how far it is scrolled, in pixels, so a
/// page can ask for the pictures of the cards in view and no others.
pub fn page_scroll_tracked<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    max_width: f32,
    on_scroll: Option<impl Fn(f32) -> Message + 'a>,
) -> Element<'a, Message> {
    let mut scroller = scrollable(
        container(
            container(content)
                .max_width(max_width)
                .padding(PAGE_PADDING),
        )
        .center_x(Length::Fill),
    )
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(6)
            .scroller_width(6)
            .margin(2),
    ))
    .style(theme::scrollbars)
    .height(Length::Fill);
    if let Some(on_scroll) = on_scroll {
        scroller = scroller.on_scroll(move |viewport| on_scroll(viewport.absolute_offset().y));
    }
    scroller.into()
}

/// Rows set together on a card, with an optional title and explanation
/// above them.
pub fn group<'a, Message: 'a>(
    title: Option<&'a str>,
    description: Option<&'a str>,
    rows: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut column = column![].spacing(space::S);
    if title.is_some() || description.is_some() {
        let mut heading_block = column![].spacing(2).padding(Padding::from([0, 4]));
        if let Some(title) = title {
            heading_block = heading_block.push(heading(title, size::BODY));
        }
        if let Some(description) = description {
            heading_block = heading_block.push(muted(description));
        }
        column = column.push(heading_block);
    }
    let mut list = iced::widget::Column::new();
    let last = rows.len().saturating_sub(1);
    for (index, row) in rows.into_iter().enumerate() {
        list = list.push(row);
        if index < last {
            list = list.push(container(divider()).padding(Padding::from([0, 14])));
        }
    }
    column
        .push(container(list).padding(4).style(theme::surface))
        .into()
}

/// A row of a group: an icon, a title with a line under it, and what sits
/// on its right. With a message, the whole row can be pressed.
pub fn list_row<'a, Message: Clone + 'a>(
    icon: Option<Icon>,
    title: impl text::IntoFragment<'a>,
    subtitle: Option<String>,
    trailing: Option<Element<'a, Message>>,
    message: Option<Message>,
) -> Element<'a, Message> {
    let mut words = column![label(title).font(theme::MEDIUM)].spacing(2);
    if let Some(subtitle) = subtitle {
        words = words.push(muted(subtitle));
    }
    let mut line = row![].spacing(space::M).align_y(Alignment::Center);
    if let Some(icon) = icon {
        line = line.push(icon.view(20.0));
    }
    line = line.push(words.width(Length::Fill));
    if let Some(trailing) = trailing {
        line = line.push(trailing);
    }
    let pressable = message.is_some();
    if pressable {
        line = line.push(crate::icons::FORWARD.view(16.0));
    }
    let body = container(line)
        .padding(Padding::from([10, 12]))
        .width(Length::Fill);
    if pressable {
        button(body)
            .padding(0)
            .width(Length::Fill)
            .style(theme::row)
            .on_press_maybe(message)
            .into()
    } else {
        body.into()
    }
}

/// A setting: what it is, what it means, and its control on the right.
pub fn setting<'a, Message: 'a>(
    title: &'a str,
    description: Option<&'a str>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut words = column![label(title)].spacing(2);
    if let Some(description) = description {
        words = words.push(muted(description));
    }
    container(
        row![words.width(Length::Fill), control.into()]
            .spacing(space::L)
            .align_y(Alignment::Center),
    )
    .padding(Padding::from([10, 12]))
    .width(Length::Fill)
    .into()
}

/// A page's header with a way back and a title.
pub fn back_header<'a, Message: Clone + 'a>(
    title: String,
    detail: Option<String>,
    back: Message,
    end: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    header(
        icon_button(crate::icons::BACK, "Back", Some(back)),
        title_block(title, detail),
        end,
    )
}
