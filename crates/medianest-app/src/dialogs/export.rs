//! Exporting copies of the original files to a folder. The library itself
//! is not changed.

use std::path::PathBuf;

use iced::widget::{column, container, row, toggler};
use iced::{Alignment, Element, Length, Padding, Task};
use medianest_service::core::AssetId;
use medianest_service::{ExportOptions, Library};

use super::Action;
use crate::format;
use crate::theme::{self, space};
use crate::widgets::{self, Kind};

const WIDTH: f32 = 520.0;

#[derive(Debug)]
pub struct Export {
    ids: Vec<AssetId>,
    destination: Option<PathBuf>,
    folders_by_date: bool,
    include_motion: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    Choose,
    Chosen(Option<PathBuf>),
    FoldersByDate(bool),
    IncludeMotion(bool),
    Export,
    Close,
}

impl Export {
    #[must_use]
    pub fn new(ids: Vec<AssetId>) -> Self {
        Self {
            ids,
            destination: dirs::picture_dir().or_else(dirs::home_dir),
            folders_by_date: false,
            include_motion: true,
        }
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Choose => {
                let mut dialog = rfd::AsyncFileDialog::new().set_title("Export To");
                if let Some(folder) = &self.destination {
                    dialog = dialog.set_directory(folder);
                }
                Action::Run(Task::perform(dialog.pick_folder(), |folder| {
                    Message::Chosen(folder.map(|handle| handle.path().to_path_buf()))
                }))
            }
            Message::Chosen(folder) => {
                if folder.is_some() {
                    self.destination = folder;
                }
                Action::Stay
            }
            Message::FoldersByDate(on) => {
                self.folders_by_date = on;
                Action::Stay
            }
            Message::IncludeMotion(on) => {
                self.include_motion = on;
                Action::Stay
            }
            Message::Export => {
                let Some(destination) = self.destination.clone() else {
                    return Action::Stay;
                };
                let note = format!(
                    "Exporting {} to {}",
                    format::count(self.ids.len() as u64, "item", "items"),
                    destination.display()
                );
                // The export reports its progress in the activity card.
                library.export_files(
                    std::mem::take(&mut self.ids),
                    ExportOptions {
                        destination,
                        folders_by_date: self.folders_by_date,
                        include_motion: self.include_motion,
                    },
                );
                Action::Done(note)
            }
            Message::Close => Action::Close,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let folder = self.destination.as_ref().map_or_else(
            || "No folder chosen".to_owned(),
            |folder| folder.display().to_string(),
        );
        let switch =
            |title: &'static str, detail: &'static str, on: bool, message: fn(bool) -> Message| {
                widgets::setting(
                    title,
                    Some(detail),
                    toggler(on).on_toggle(message).size(22).style(theme::switch),
                )
            };
        let title = format!(
            "Export {}",
            format::count(self.ids.len() as u64, "Item", "Items")
        );
        widgets::dialog(
            title,
            column![
                widgets::muted(
                    "Copies of the original files go to a folder you choose. The library is not \
                     changed."
                ),
                widgets::group(
                    None,
                    None,
                    vec![
                        container(
                            row![
                                column![widgets::label("Folder"), widgets::muted(folder)]
                                    .spacing(2)
                                    .width(Length::Fill),
                                widgets::text_button(
                                    None,
                                    "Choose…",
                                    Some(Message::Choose),
                                    Kind::Secondary
                                ),
                            ]
                            .spacing(space::L)
                            .align_y(Alignment::Center),
                        )
                        .padding(Padding::from([10, 12]))
                        .into(),
                        switch(
                            "Folders by Date",
                            "Put files in year and month folders",
                            self.folders_by_date,
                            Message::FoldersByDate,
                        ),
                        switch(
                            "Live Photo Videos",
                            "Include the short video of each Live Photo",
                            self.include_motion,
                            Message::IncludeMotion,
                        ),
                    ],
                ),
            ]
            .spacing(space::L),
            vec![
                widgets::text_button(None, "Cancel", Some(Message::Close), Kind::Secondary).into(),
                widgets::text_button(
                    None,
                    "Export",
                    self.destination.is_some().then_some(Message::Export),
                    Kind::Primary,
                )
                .into(),
            ],
            WIDTH,
        )
    }
}
