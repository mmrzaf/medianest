//! About MediaNest: what it is, its version, and whose work it carries.

use iced::widget::{Space, column, container, text};
use iced::{Alignment, Element, Length};

use super::Message;
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind};

/// Work MediaNest carries, with its terms.
const CREDITS: [(&str, &str); 5] = [
    ("Place names", "GeoNames, CC BY 4.0"),
    ("Maps", "© OpenStreetMap contributors, ODbL"),
    (
        "Typeface",
        "Inter by Rasmus Andersson, SIL Open Font License",
    ),
    ("Video", "GStreamer, LGPL"),
    ("HEIC photos", "libheif and libde265, LGPL"),
];

pub fn view<'a>() -> Element<'a, Message> {
    let mut credits = column![].spacing(space::S);
    for (what, who) in CREDITS {
        credits = credits.push(
            column![
                widgets::muted(what).size(size::CAPTION),
                widgets::label(who)
            ]
            .spacing(2),
        );
    }
    let body = column![
        container(crate::icons::app(72.0)).center_x(Length::Fill),
        container(text("MediaNest").size(size::HEADLINE).font(theme::SEMIBOLD))
            .center_x(Length::Fill),
        container(widgets::muted(concat!(
            "Version ",
            env!("CARGO_PKG_VERSION")
        )))
        .center_x(Length::Fill),
        Space::new().height(space::S),
        widgets::label(
            "A calm home for your photos and videos. MediaNest keeps your originals safe, \
             organizes them by date and place, and never changes a file without a verified \
             copy."
        )
        .align_x(text::Alignment::Center),
        Space::new().height(space::S),
        widgets::divider(),
        credits,
        widgets::muted("MediaNest is free software under the MIT license."),
    ]
    .spacing(space::S)
    .align_x(Alignment::Start);
    widgets::dialog(
        "About MediaNest",
        body,
        vec![widgets::text_button(None, "Close", Some(Message::Cancel), Kind::Primary).into()],
        440.0,
    )
}
