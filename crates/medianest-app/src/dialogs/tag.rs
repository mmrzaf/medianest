//! Making and changing tags: a new tag, editing one, merging one into
//! another, deleting one.

use iced::widget::{
    button, column, container, row, scrollable, text, text_editor, text_input, toggler,
};
use iced::{Alignment, Element, Length, Padding, Task};
use medianest_service::Library;
use medianest_service::catalog::Tag;
use medianest_service::core::TagId;

use super::Action;
use crate::format;
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind};

pub const NAME_FIELD: &str = "tag-form-name";

/// A new tag, or changes to one.
#[derive(Debug)]
pub struct Form {
    editing: Option<TagId>,
    name: String,
    /// MediaNest looks for the tag in photos.
    find: bool,
    phrases: text_editor::Content,
    saving: bool,
    error: Option<String>,
}

/// Merging a tag into another.
#[derive(Debug)]
pub struct Merge {
    tag: Tag,
    others: Option<Vec<Tag>>,
    filter: String,
    chosen: Option<TagId>,
    error: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Name(String),
    Find(bool),
    Phrases(text_editor::Action),
    Save,
    Saved(Result<String, String>),
    Others(Result<Vec<Tag>, String>),
    Filter(String),
    Choose(TagId),
    Merge,
    Delete,
    Close,
}

impl Form {
    #[must_use]
    pub fn new() -> Self {
        Self {
            editing: None,
            name: String::new(),
            find: true,
            phrases: text_editor::Content::new(),
            saving: false,
            error: None,
        }
    }

    #[must_use]
    pub fn edit(tag: &Tag) -> Self {
        Self {
            editing: Some(tag.id),
            name: tag.name.clone(),
            find: tag.is_recognized(),
            phrases: text_editor::Content::with_text(&tag.phrases.join("\n")),
            saving: false,
            error: None,
        }
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Name(name) => self.name = name,
            Message::Find(find) => self.find = find,
            Message::Phrases(action) => self.phrases.perform(action),
            Message::Save => {
                let name = self.name.trim().to_owned();
                if name.is_empty() || self.saving {
                    return Action::Stay;
                }
                self.saving = true;
                let phrases: Vec<String> = self
                    .phrases
                    .text()
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .collect();
                let (editing, find) = (self.editing, self.find);
                return Action::Run(Task::perform(
                    library.run(move |library| {
                        let result = match editing {
                            Some(id) => library
                                .edit_tag(id, &name, find, &phrases)
                                .map(|_| format!("Tag “{name}” saved")),
                            None if find => library.add_recognized_tag(&name, &phrases).map(|_| {
                                format!(
                                    "Tag “{name}” added. MediaNest looks for it in your photos."
                                )
                            }),
                            None => library
                                .add_tag(&[], &name)
                                .map(|_| format!("Tag “{name}” added")),
                        };
                        result.map_err(|error| error.to_string())
                    }),
                    |result| {
                        Message::Saved(result.unwrap_or_else(|| Err("the library closed".into())))
                    },
                ));
            }
            Message::Saved(Ok(note)) => return Action::Done(note),
            Message::Saved(Err(error)) => {
                self.saving = false;
                self.error = Some(error);
            }
            Message::Close => return Action::Close,
            _ => {}
        }
        Action::Stay
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut body = column![
            widgets::muted(
                "MediaNest can look for a tag in every photo, on this computer, and add it where \
                 it finds it. Mark photos in their information to teach it what the tag looks like."
            ),
            text_input("Name", &self.name)
                .id(NAME_FIELD)
                .on_input(Message::Name)
                .on_submit(Message::Save)
                .padding(10)
                .size(size::BODY)
                .style(theme::field),
            row![
                widgets::label("Find in photos").width(Length::Fill),
                toggler(self.find)
                    .on_toggle(Message::Find)
                    .size(20)
                    .style(theme::switch)
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(space::M);
        if self.find {
            body = body.push(
                column![
                    widgets::muted(
                        "What it looks like, one phrase per line, such as “a photo of a red car”. \
                         Left empty, MediaNest looks for its name."
                    ),
                    text_editor(&self.phrases)
                        .on_action(Message::Phrases)
                        .height(96)
                        .padding(10)
                        .size(size::BODY)
                ]
                .spacing(space::S),
            );
        }
        if let Some(error) = &self.error {
            body = body.push(widgets::danger(error.as_str()));
        }
        widgets::dialog(
            if self.editing.is_some() {
                "Edit Tag"
            } else {
                "New Tag"
            },
            body,
            vec![
                widgets::text_button(None, "Cancel", Some(Message::Close), Kind::Secondary).into(),
                widgets::text_button(
                    None,
                    if self.editing.is_some() {
                        "Save"
                    } else {
                        "Add Tag"
                    },
                    (!self.name.trim().is_empty() && !self.saving).then_some(Message::Save),
                    Kind::Primary,
                )
                .into(),
            ],
            480.0,
        )
    }
}

impl Default for Form {
    fn default() -> Self {
        Self::new()
    }
}

impl Merge {
    #[must_use]
    pub fn new(tag: Tag) -> Self {
        Self {
            tag,
            others: None,
            filter: String::new(),
            chosen: None,
            error: None,
        }
    }

    /// Loads the tags it can be merged into.
    pub fn start(&self, library: &Library) -> Task<Message> {
        let id = self.tag.id;
        Task::perform(
            library.run(move |library| {
                library
                    .read(|db| db.tags())
                    .map(|tags| tags.into_iter().filter(|tag| tag.id != id).collect())
                    .map_err(|error| error.to_string())
            }),
            |result| Message::Others(result.unwrap_or_else(|| Err("the library closed".into()))),
        )
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Others(Ok(mut others)) => {
                others.sort_by_key(|tag| tag.name.to_lowercase());
                self.others = Some(others);
            }
            Message::Others(Err(error)) => self.error = Some(error),
            Message::Filter(filter) => self.filter = filter,
            Message::Choose(id) => self.chosen = Some(id),
            Message::Merge => {
                let Some(into) = self.chosen else {
                    return Action::Stay;
                };
                let from = self.tag.id;
                let name = self.tag.name.clone();
                let target = self
                    .others
                    .iter()
                    .flatten()
                    .find(|tag| tag.id == into)
                    .map(|tag| tag.name.clone())
                    .unwrap_or_default();
                return Action::Run(Task::perform(
                    library.run(move |library| {
                        library
                            .merge_tags(from, into)
                            .map(|()| format!("“{name}” merged into “{target}”"))
                            .map_err(|error| error.to_string())
                    }),
                    |result| {
                        Message::Saved(result.unwrap_or_else(|| Err("the library closed".into())))
                    },
                ));
            }
            Message::Saved(Ok(note)) => return Action::Done(note),
            Message::Saved(Err(error)) => self.error = Some(error),
            Message::Close => return Action::Close,
            _ => {}
        }
        Action::Stay
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut body = column![widgets::muted(
            "Photos keep the other tag, and this one is removed."
        )]
        .spacing(space::M);
        match &self.others {
            None => {}
            Some(others) if others.is_empty() => {
                body = body.push(widgets::label("There is no other tag to merge into."));
            }
            Some(others) => {
                body = body.push(
                    text_input("Filter tags", &self.filter)
                        .on_input(Message::Filter)
                        .padding(10)
                        .size(size::BODY)
                        .style(theme::field),
                );
                let needle = self.filter.trim().to_lowercase();
                let mut list = column![].spacing(2);
                for other in others
                    .iter()
                    .filter(|tag| needle.is_empty() || tag.name.to_lowercase().contains(&needle))
                {
                    let chosen = self.chosen == Some(other.id);
                    list = list.push(
                        button(
                            row![
                                text(other.name.as_str())
                                    .size(size::BODY)
                                    .width(Length::Fill),
                                widgets::muted(format::items(other.count)),
                            ]
                            .align_y(Alignment::Center),
                        )
                        .width(Length::Fill)
                        .padding(Padding::from([8, 12]))
                        .style(if chosen {
                            theme::row_selected
                        } else {
                            theme::row
                        })
                        .on_press(Message::Choose(other.id)),
                    );
                }
                body =
                    body.push(container(scrollable(list).style(theme::scrollbars)).max_height(280));
            }
        }
        if let Some(error) = &self.error {
            body = body.push(widgets::danger(error.as_str()));
        }
        widgets::dialog(
            "Merge Into Another Tag",
            body,
            vec![
                widgets::text_button(None, "Cancel", Some(Message::Close), Kind::Secondary).into(),
                widgets::text_button(
                    None,
                    "Merge",
                    self.chosen.map(|_| Message::Merge),
                    Kind::Primary,
                )
                .into(),
            ],
            460.0,
        )
    }
}

/// Asks before taking a tag off every photo.
#[derive(Debug)]
pub struct Delete {
    tag: Tag,
    error: Option<String>,
}

impl Delete {
    #[must_use]
    pub fn new(tag: Tag) -> Self {
        Self { tag, error: None }
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Delete => {
                let id = self.tag.id;
                let name = self.tag.name.clone();
                Action::Run(Task::perform(
                    library.run(move |library| {
                        library
                            .delete_tag(id)
                            .map(|()| format!("Tag “{name}” deleted"))
                            .map_err(|error| error.to_string())
                    }),
                    |result| {
                        Message::Saved(result.unwrap_or_else(|| Err("the library closed".into())))
                    },
                ))
            }
            Message::Saved(Ok(note)) => Action::Done(note),
            Message::Saved(Err(error)) => {
                self.error = Some(error);
                Action::Stay
            }
            Message::Close => Action::Close,
            _ => Action::Stay,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut body = column![widgets::label(format!(
            "“{}” is taken off {}. The photos themselves stay.",
            self.tag.name,
            format::items(self.tag.count)
        ))]
        .spacing(space::M);
        if let Some(error) = &self.error {
            body = body.push(widgets::danger(error.as_str()));
        }
        widgets::dialog(
            "Delete This Tag?",
            body,
            vec![
                widgets::text_button(None, "Cancel", Some(Message::Close), Kind::Secondary).into(),
                widgets::text_button(None, "Delete", Some(Message::Delete), Kind::Destructive)
                    .into(),
            ],
            440.0,
        )
    }
}
