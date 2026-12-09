//! The first screen: open a library, make a new one, or reopen a recent one.

use std::path::{Path, PathBuf};

use iced::widget::{Space, button, center, column, container, row, scrollable, text, text_input};
use iced::{Alignment, Element, Length, Padding, Task};

use crate::config::Config;
use crate::icons;
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind};

/// The new library being described.
#[derive(Clone, Debug)]
pub struct NewLibrary {
    name: String,
    parent: PathBuf,
}

impl NewLibrary {
    fn folder(&self) -> Option<PathBuf> {
        let name = self.name.trim();
        (!name.is_empty() && !name.contains(['/', '\\'])).then(|| self.parent.join(name))
    }
}

#[derive(Debug, Default)]
pub struct State {
    creating: Option<NewLibrary>,
}

#[derive(Clone, Debug)]
pub enum Message {
    ChooseLibrary,
    Chosen(Option<PathBuf>),
    StartNew,
    Name(String),
    ChooseParent,
    ParentChosen(Option<PathBuf>),
    Create,
    CancelNew,
    OpenRecent(PathBuf),
    Forget(PathBuf),
}

/// What the application should do after a message.
#[derive(Debug)]
pub enum Action {
    None,
    Run(Task<Message>),
    Open(PathBuf),
    Create(PathBuf),
}

/// The folder new libraries go in unless another is chosen.
fn default_parent() -> PathBuf {
    dirs::picture_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir)
}

pub fn update(state: &mut State, config: &mut Config, message: Message) -> Action {
    match message {
        Message::ChooseLibrary => Action::Run(Task::perform(
            rfd::AsyncFileDialog::new()
                .set_title("Open a Library")
                .pick_folder(),
            |folder| Message::Chosen(folder.map(|folder| folder.path().to_path_buf())),
        )),
        Message::Chosen(Some(path)) => Action::Open(path),
        Message::Chosen(None) | Message::ParentChosen(None) => Action::None,
        Message::StartNew => {
            state.creating = Some(NewLibrary {
                name: "Photo Library".to_owned(),
                parent: default_parent(),
            });
            Action::None
        }
        Message::Name(name) => {
            if let Some(new) = &mut state.creating {
                new.name = name;
            }
            Action::None
        }
        Message::ChooseParent => {
            let start = state
                .creating
                .as_ref()
                .map_or_else(default_parent, |new| new.parent.clone());
            Action::Run(Task::perform(
                rfd::AsyncFileDialog::new()
                    .set_title("Choose Where the Library Goes")
                    .set_directory(start)
                    .pick_folder(),
                |folder| Message::ParentChosen(folder.map(|folder| folder.path().to_path_buf())),
            ))
        }
        Message::ParentChosen(Some(parent)) => {
            if let Some(new) = &mut state.creating {
                new.parent = parent;
            }
            Action::None
        }
        Message::Create => match state.creating.as_ref().and_then(NewLibrary::folder) {
            Some(folder) => {
                state.creating = None;
                Action::Create(folder)
            }
            None => Action::None,
        },
        Message::CancelNew => {
            state.creating = None;
            Action::None
        }
        Message::OpenRecent(path) => Action::Open(path),
        Message::Forget(path) => {
            config.forget(&path);
            config.save();
            Action::None
        }
    }
}

pub fn view<'a>(state: &'a State, config: &'a Config) -> Element<'a, Message> {
    let content = match &state.creating {
        Some(new) => new_library(new),
        None => start(config),
    };
    scrollable(center(container(content).max_width(520)).padding(space::XXL))
        .style(theme::scrollbars)
        .height(Length::Fill)
        .into()
}

fn start(config: &Config) -> Element<'_, Message> {
    let mut page = column![
        icons::app(96.0),
        Space::new().height(space::S),
        widgets::heading("Welcome to MediaNest", size::HEADLINE),
        widgets::muted(
            "A calm home for your photos and videos. Your originals stay safe, sorted by \
             date, and nothing is ever changed without a verified copy."
        )
        .size(size::LEAD)
        .align_x(text::Alignment::Center),
        Space::new().height(space::M),
        row![
            widgets::text_button(
                Some(icons::ADD),
                "New Library",
                Some(Message::StartNew),
                Kind::Primary
            ),
            widgets::text_button(
                Some(icons::FOLDER),
                "Open a Library…",
                Some(Message::ChooseLibrary),
                Kind::Secondary
            ),
        ]
        .spacing(space::S),
    ]
    .spacing(space::S)
    .align_x(Alignment::Center);

    if !config.recent.is_empty() {
        let mut list = column![].spacing(2);
        for path in &config.recent {
            list = list.push(recent(path));
        }
        page = page.push(Space::new().height(space::XL));
        page = page.push(
            column![
                container(widgets::muted("Recent libraries")).padding(Padding::from([0, 12])),
                container(list).padding(space::XS).style(theme::surface),
            ]
            .spacing(space::S)
            .width(Length::Fill),
        );
    }
    page.into()
}

fn recent(path: &Path) -> Element<'_, Message> {
    let available = path.join(".medianest").is_dir();
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let detail = if available {
        path.display().to_string()
    } else {
        format!("{} · not available; is the disk connected?", path.display())
    };
    let body = row![
        icons::LIBRARY.view(22.0),
        column![
            text(name).size(size::BODY).font(theme::MEDIUM),
            widgets::muted(detail).size(size::CAPTION),
        ]
        .spacing(2)
        .width(Length::Fill),
    ]
    .spacing(space::M)
    .align_y(Alignment::Center);
    row![
        button(body)
            .padding(Padding::from([10, 12]))
            .width(Length::Fill)
            .style(theme::row)
            .on_press_maybe(available.then(|| Message::OpenRecent(path.to_path_buf()))),
        widgets::icon_button(
            icons::CLOSE,
            "Remove from this list",
            Some(Message::Forget(path.to_path_buf()))
        ),
    ]
    .spacing(space::XS)
    .align_y(Alignment::Center)
    .into()
}

fn new_library(new: &NewLibrary) -> Element<'_, Message> {
    let folder = new.folder();
    let result = match &folder {
        Some(folder) => format!("The library will be made in {}", folder.display()),
        None => "Give the library a name.".to_owned(),
    };
    column![
        widgets::heading("New Library", size::HEADLINE),
        widgets::muted(
            "Photos and videos you import are copied into a Media folder inside the library, \
             sorted by year, month and day. Choose a disk with plenty of space."
        ),
        Space::new().height(space::S),
        column![
            widgets::label("Name"),
            text_input("Photo Library", &new.name)
                .on_input(Message::Name)
                .on_submit(Message::Create)
                .padding(10)
                .size(size::BODY)
                .style(theme::field),
        ]
        .spacing(space::XS),
        column![
            widgets::label("Location"),
            button(
                row![
                    icons::FOLDER.view(18.0),
                    text(new.parent.display().to_string())
                        .size(size::BODY)
                        .width(Length::Fill),
                    widgets::muted("Change…"),
                ]
                .spacing(space::S)
                .align_y(Alignment::Center),
            )
            .padding(10)
            .width(Length::Fill)
            .style(theme::secondary)
            .on_press(Message::ChooseParent),
        ]
        .spacing(space::XS),
        widgets::muted(result).size(size::CAPTION),
        Space::new().height(space::S),
        row![
            Space::new().width(Length::Fill),
            widgets::text_button(None, "Cancel", Some(Message::CancelNew), Kind::Secondary),
            widgets::text_button(
                None,
                "Create",
                folder.is_some().then_some(Message::Create),
                Kind::Primary
            ),
        ]
        .spacing(space::S),
    ]
    .spacing(space::M)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_library_needs_a_plain_name() {
        let new = |name: &str| NewLibrary {
            name: name.to_owned(),
            parent: PathBuf::from("/pictures"),
        };
        assert_eq!(
            new("Family").folder(),
            Some(PathBuf::from("/pictures/Family"))
        );
        assert_eq!(new("  ").folder(), None);
        assert_eq!(new("a/b").folder(), None);
    }
}
