//! Asking before one decision is made for every item of a kind in Review.

use iced::widget::column;
use iced::{Element, Task};
use medianest_service::core::ReviewKind;
use medianest_service::{Library, ReviewAction};

use super::Action;
use crate::format;
use crate::pages::review::{actions, explain};
use crate::theme::space;
use crate::widgets::{self, Kind};

#[derive(Debug)]
pub struct ResolveAll {
    kind: ReviewKind,
    count: usize,
    running: bool,
    error: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Confirm,
    Done(Result<(usize, Vec<String>), String>),
    Close,
}

impl ResolveAll {
    #[must_use]
    pub fn new(kind: ReviewKind, count: usize) -> Self {
        Self {
            kind,
            count,
            running: false,
            error: None,
        }
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Confirm => {
                if self.running {
                    return Action::Stay;
                }
                self.running = true;
                let kind = self.kind;
                Action::Run(Task::perform(
                    library.run(move |library| {
                        library
                            .resolve_all(kind, ReviewAction::Primary)
                            .map_err(|error| error.to_string())
                    }),
                    |result| {
                        Message::Done(result.unwrap_or_else(|| Err("the library closed".into())))
                    },
                ))
            }
            Message::Done(Ok((done, errors))) => {
                let mut note = format!("{} done", format::count(done as u64, "item", "items"));
                if let Some(first) = errors.first() {
                    note.push_str(&format!(". Some could not be handled: {first}"));
                }
                Action::Done(note)
            }
            Message::Done(Err(error)) => {
                self.running = false;
                self.error = Some(error);
                Action::Stay
            }
            Message::Close => Action::Close,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let action = actions(self.kind).0;
        let destructive = matches!(
            self.kind,
            ReviewKind::PendingRemoval | ReviewKind::MissingFile
        );
        let mut body = column![
            widgets::label(format!(
                "This is done for {}.",
                format::count(self.count as u64, "item", "items")
            )),
            widgets::muted(explain(self.kind)),
        ]
        .spacing(space::M);
        if let Some(error) = &self.error {
            body = body.push(widgets::danger(error.as_str()));
        }
        widgets::dialog(
            "Do This for Every Item?",
            body,
            vec![
                widgets::text_button(None, "Cancel", Some(Message::Close), Kind::Secondary).into(),
                widgets::text_button(
                    None,
                    action.trim_end_matches('…'),
                    (!self.running).then_some(Message::Confirm),
                    if destructive {
                        Kind::Destructive
                    } else {
                        Kind::Primary
                    },
                )
                .into(),
            ],
            460.0,
        )
    }
}
