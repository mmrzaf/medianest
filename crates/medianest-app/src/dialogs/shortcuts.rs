//! The list of keyboard shortcuts, read from the table the keys obey.

use iced::widget::{column, container, row, scrollable, text};
use iced::{Alignment, Element, Length, Padding};

use super::Message;
use crate::shortcuts::{Scope, TABLE};
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind};

pub fn view<'a>() -> Element<'a, Message> {
    let mut list = column![].spacing(space::L);
    for scope in Scope::ALL {
        let mut rows = column![].spacing(2);
        for binding in TABLE.iter().filter(|binding| binding.scope == scope) {
            let mut caps = row![].spacing(space::XS).align_y(Alignment::Center);
            for (index, alternative) in binding.keys().split(" or ").enumerate() {
                if index > 0 {
                    caps = caps.push(widgets::muted("or"));
                }
                caps = caps.push(
                    container(
                        text(alternative.to_owned())
                            .size(size::SMALL)
                            .font(theme::MEDIUM),
                    )
                    .padding(Padding::from([2, 8]))
                    .style(theme::keycap),
                );
            }
            rows = rows.push(
                row![
                    widgets::label(binding.description).width(Length::Fill),
                    caps
                ]
                .align_y(Alignment::Center)
                .padding(Padding::from([6, 0])),
            );
        }
        list =
            list.push(column![widgets::heading(scope.title(), size::LEAD), rows].spacing(space::S));
    }
    widgets::dialog(
        "Keyboard Shortcuts",
        scrollable(container(list).padding(Padding::from([0, 12])))
            .height(Length::Fixed(480.0))
            .style(theme::scrollbars),
        vec![widgets::text_button(None, "Close", Some(Message::Cancel), Kind::Primary).into()],
        520.0,
    )
}
