//! Renaming a linked folder, and removing one from the library.

use iced::widget::{column, text_input};
use iced::{Element, Task};
use medianest_service::Library;
use medianest_service::catalog::Source;

use super::Action;
use crate::format;
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind};

pub const NAME_FIELD: &str = "folder-name";

#[derive(Debug)]
pub struct Rename {
    source: Source,
    name: String,
    error: Option<String>,
}

#[derive(Debug)]
pub struct Remove {
    source: Source,
    error: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Name(String),
    Rename,
    Remove,
    Done(Result<String, String>),
    Close,
}

impl Rename {
    #[must_use]
    pub fn new(source: &Source) -> Self {
        Self {
            name: source.name.clone(),
            source: source.clone(),
            error: None,
        }
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Name(name) => {
                self.name = name;
                Action::Stay
            }
            Message::Rename => {
                let name = self.name.trim().to_owned();
                if name.is_empty() {
                    return Action::Stay;
                }
                let id = self.source.id;
                Action::Run(Task::perform(
                    library.run(move |library| {
                        library
                            .rename_source(id, &name)
                            .map(|()| format!("Renamed to “{name}”"))
                            .map_err(|error| error.to_string())
                    }),
                    done,
                ))
            }
            Message::Done(Ok(note)) => Action::Done(note),
            Message::Done(Err(error)) => {
                self.error = Some(error);
                Action::Stay
            }
            Message::Close => Action::Close,
            Message::Remove => Action::Stay,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut body = column![
            widgets::muted("The name MediaNest shows. The folder on disk keeps its own name."),
            text_input("Name", &self.name)
                .id(NAME_FIELD)
                .on_input(Message::Name)
                .on_submit(Message::Rename)
                .padding(10)
                .size(size::BODY)
                .style(theme::field),
        ]
        .spacing(space::M);
        if let Some(error) = &self.error {
            body = body.push(widgets::danger(error.as_str()));
        }
        widgets::dialog(
            "Rename Folder",
            body,
            vec![
                widgets::text_button(None, "Cancel", Some(Message::Close), Kind::Secondary).into(),
                widgets::text_button(
                    None,
                    "Rename",
                    (!self.name.trim().is_empty()).then_some(Message::Rename),
                    Kind::Primary,
                )
                .into(),
            ],
            440.0,
        )
    }
}

impl Remove {
    #[must_use]
    pub fn new(source: &Source) -> Self {
        Self {
            source: source.clone(),
            error: None,
        }
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Remove => {
                let id = self.source.id;
                let name = self.source.name.clone();
                Action::Run(Task::perform(
                    library.run(move |library| {
                        library
                            .remove_source(id)
                            .map(|_| format!("“{name}” removed from the library"))
                            .map_err(|error| error.to_string())
                    }),
                    done,
                ))
            }
            Message::Done(Ok(note)) => Action::Done(note),
            Message::Done(Err(error)) => {
                self.error = Some(error);
                Action::Stay
            }
            Message::Close => Action::Close,
            Message::Name(_) | Message::Rename => Action::Stay,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut body = column![widgets::label(format!(
            "{} found there will no longer be shown, with their tags. The files themselves \
             are not touched.",
            sentence_start(&format::items(self.source.file_count))
        ))]
        .spacing(space::M);
        if let Some(error) = &self.error {
            body = body.push(widgets::danger(error.as_str()));
        }
        widgets::dialog(
            "Remove This Folder From the Library?",
            body,
            vec![
                widgets::text_button(None, "Cancel", Some(Message::Close), Kind::Secondary).into(),
                widgets::text_button(None, "Remove", Some(Message::Remove), Kind::Destructive)
                    .into(),
            ],
            460.0,
        )
    }
}

fn done(result: Option<Result<String, String>>) -> Message {
    Message::Done(result.unwrap_or_else(|| Err("the library closed".to_owned())))
}

/// `text` with its first letter capitalized.
fn sentence_start(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
