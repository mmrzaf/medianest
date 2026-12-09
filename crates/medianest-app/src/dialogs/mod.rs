//! Questions and forms shown over the library, one at a time.
//!
//! A dialog owns what is typed into it and answers its own messages. When
//! it is done it says what should happen with an [`Action`], so closing,
//! applying a change and reporting work the same way for every dialog.

mod about;
pub mod date;
pub mod export;
pub mod folder;
pub mod import;
pub mod recognition;
pub mod review;
mod shortcuts;
pub mod tag;

use iced::widget::{column, text_input};
use iced::{Element, Task};
use medianest_service::Library;
use medianest_service::core::AssetId;
use medianest_service::vault::LinkedPolicy;

use crate::actions::Change;
use crate::config::Config;
use crate::format::count;
use crate::library::Leave;
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind};

#[derive(Debug)]
pub enum Dialog {
    /// Some items to trash have their only file in a linked folder.
    TrashLinked {
        ids: Vec<AssetId>,
        linked: u64,
    },
    /// Removing trashed items from the library for good.
    Forget(Vec<AssetId>),
    /// Naming a tag for some items.
    AddTag {
        ids: Vec<AssetId>,
        name: String,
    },
    Shortcuts,
    About,
    Import(Box<import::Import>),
    NewTag(tag::Form),
    EditTag(tag::Form),
    MergeTag(tag::Merge),
    DeleteTag(tag::Delete),
    RenameFolder(folder::Rename),
    RemoveFolder(folder::Remove),
    ResolveAll(review::ResolveAll),
    /// Putting a catalog backup back in place.
    RestoreBackup(std::path::PathBuf),
    /// Asking once whether to download the recognition model.
    OfferModel,
    DownloadModel(recognition::Download),
    /// Making every thumbnail again.
    RebuildThumbnails,
    Date(date::Date),
    Export(export::Export),
}

#[derive(Clone, Debug)]
pub enum Message {
    Cancel,
    Import(import::Message),
    Tag(tag::Message),
    Folder(folder::Message),
    Review(review::Message),
    Trash(LinkedPolicy),
    Forget,
    TagName(String),
    AddTag,
    Restore,
    Recognition(recognition::Message),
    Rebuild,
    Rebuilt(Result<usize, String>),
    Date(date::Message),
    Export(export::Message),
}

/// What should happen once a dialog has its answer.
#[derive(Debug)]
pub enum Action<M = Message> {
    /// Keep the dialog open.
    Stay,
    /// Close it.
    Close,
    /// Keep it open and run this.
    Run(Task<M>),
    /// Close it and make the change.
    Apply(Change),
    /// Close it and say this.
    Done(String),
    /// Close it and say that this went wrong.
    Error(String),
    /// Close it and leave the library.
    Leave(Leave),
}

impl<M: Send + 'static> Action<M> {
    fn map(self, f: impl Fn(M) -> Message + Send + 'static) -> Action {
        match self {
            Self::Stay => Action::Stay,
            Self::Close => Action::Close,
            Self::Run(task) => Action::Run(task.map(f)),
            Self::Apply(change) => Action::Apply(change),
            Self::Done(note) => Action::Done(note),
            Self::Error(error) => Action::Error(error),
            Self::Leave(leave) => Action::Leave(leave),
        }
    }
}

pub const TAG_FIELD: &str = "tag-name";

impl Dialog {
    /// Asks for the name of a tag for `ids`.
    #[must_use]
    pub fn add_tag(ids: Vec<AssetId>) -> Self {
        Self::AddTag {
            ids,
            name: String::new(),
        }
    }

    /// A new tag, asked for by name.
    #[must_use]
    pub fn new_tag() -> Self {
        Self::NewTag(tag::Form::new())
    }

    /// What the dialog does when it opens: focus its first field, load
    /// what it shows.
    pub fn start(&mut self, library: &Library) -> Task<Message> {
        match self {
            Self::DownloadModel(download) => download.start(library).map(Message::Recognition),
            Self::AddTag { .. } => iced::widget::operation::focus(TAG_FIELD),
            Self::NewTag(_) | Self::EditTag(_) => iced::widget::operation::focus(tag::NAME_FIELD),
            Self::RenameFolder(_) => iced::widget::operation::focus(folder::NAME_FIELD),
            Self::Date(_) => iced::widget::operation::focus(date::FIRST_FIELD),
            Self::MergeTag(merge) => merge.start(library).map(Message::Tag),
            _ => Task::none(),
        }
    }

    pub fn update(&mut self, library: &Library, _config: &mut Config, message: Message) -> Action {
        if matches!(self, Self::OfferModel)
            && matches!(message, Message::Recognition(recognition::Message::Accept))
        {
            *self = Self::DownloadModel(recognition::Download::default());
            return Action::Run(self.start(library));
        }
        match (self, message) {
            (_, Message::Cancel) => Action::Close,
            (Self::OfferModel, Message::Recognition(_)) => Action::Close,
            (Self::DownloadModel(download), Message::Recognition(message)) => {
                download.update(message).map(Message::Recognition)
            }
            (Self::Import(import), Message::Import(message)) => {
                import.update(library, message).map(Message::Import)
            }
            (Self::NewTag(form) | Self::EditTag(form), Message::Tag(message)) => {
                form.update(library, message).map(Message::Tag)
            }
            (Self::MergeTag(merge), Message::Tag(message)) => {
                merge.update(library, message).map(Message::Tag)
            }
            (Self::DeleteTag(delete), Message::Tag(message)) => {
                delete.update(library, message).map(Message::Tag)
            }
            (Self::RenameFolder(rename), Message::Folder(message)) => {
                rename.update(library, message).map(Message::Folder)
            }
            (Self::RemoveFolder(remove), Message::Folder(message)) => {
                remove.update(library, message).map(Message::Folder)
            }
            (Self::ResolveAll(dialog), Message::Review(message)) => {
                dialog.update(library, message).map(Message::Review)
            }
            (Self::Date(dialog), Message::Date(message)) => {
                dialog.update(message).map(Message::Date)
            }
            (Self::Export(dialog), Message::Export(message)) => {
                dialog.update(library, message).map(Message::Export)
            }
            (Self::RebuildThumbnails, Message::Rebuild) => Action::Run(Task::perform(
                library.run(|library| {
                    library
                        .rebuild_thumbnails(false)
                        .map_err(|error| error.to_string())
                }),
                |result| {
                    Message::Rebuilt(result.unwrap_or_else(|| Err("the library closed".to_owned())))
                },
            )),
            (Self::RebuildThumbnails, Message::Rebuilt(Ok(made))) => Action::Done(format!(
                "Making {} again",
                count(made as u64, "thumbnail", "thumbnails")
            )),
            (Self::RebuildThumbnails, Message::Rebuilt(Err(error))) => Action::Error(error),
            (Self::RestoreBackup(path), Message::Restore) => {
                Action::Leave(Leave::Restore(std::mem::take(path)))
            }
            (Self::TrashLinked { ids, .. }, Message::Trash(policy)) => {
                Action::Apply(Change::Trash(std::mem::take(ids), policy))
            }
            (Self::Forget(ids), Message::Forget) => {
                Action::Apply(Change::Forget(std::mem::take(ids)))
            }
            (Self::AddTag { name, .. }, Message::TagName(text)) => {
                *name = text;
                Action::Stay
            }
            (Self::AddTag { ids, name }, Message::AddTag) => {
                let name = name.trim().to_owned();
                if name.is_empty() {
                    Action::Stay
                } else {
                    Action::Apply(Change::AddTag(std::mem::take(ids), name))
                }
            }
            _ => Action::Stay,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let cancel =
            || widgets::text_button(None, "Cancel", Some(Message::Cancel), Kind::Secondary).into();
        match self {
            Self::TrashLinked { linked, .. } => widgets::dialog(
                if *linked == 1 {
                    "Delete an Item From a Linked Folder?"
                } else {
                    "Delete Items From Linked Folders?"
                },
                widgets::label(
                    "These files live in folders MediaNest watches but does not manage. You can \
                     move the files to the trash, or only remove them from the library and leave \
                     the files where they are.",
                ),
                vec![
                    cancel(),
                    widgets::text_button(
                        None,
                        "Remove From Library",
                        Some(Message::Trash(LinkedPolicy::RemoveFromLibrary)),
                        Kind::Secondary,
                    )
                    .into(),
                    widgets::text_button(
                        None,
                        "Move Files to Trash",
                        Some(Message::Trash(LinkedPolicy::MoveToTrash)),
                        Kind::Destructive,
                    )
                    .into(),
                ],
                520.0,
            ),
            Self::Forget(ids) => widgets::dialog(
                if ids.len() == 1 {
                    "Remove This Item From the Library?"
                } else {
                    "Remove These Items From the Library?"
                },
                widgets::label(format!(
                    "MediaNest will forget {}. Their files stay in the system trash until it \
                     is emptied.",
                    count(ids.len() as u64, "item", "items")
                )),
                vec![
                    cancel(),
                    widgets::text_button(None, "Remove", Some(Message::Forget), Kind::Destructive)
                        .into(),
                ],
                460.0,
            ),
            Self::AddTag { ids, name } => widgets::dialog(
                "Add a Tag",
                column![
                    widgets::muted(format!(
                        "The tag goes on {}.",
                        count(ids.len() as u64, "item", "items")
                    )),
                    text_input("Tag name", name)
                        .id(TAG_FIELD)
                        .on_input(Message::TagName)
                        .on_submit(Message::AddTag)
                        .padding(10)
                        .size(size::BODY)
                        .style(theme::field),
                ]
                .spacing(space::M),
                vec![
                    cancel(),
                    widgets::text_button(
                        None,
                        "Add Tag",
                        (!name.trim().is_empty()).then_some(Message::AddTag),
                        Kind::Primary,
                    )
                    .into(),
                ],
                420.0,
            ),
            Self::Shortcuts => shortcuts::view(),
            Self::About => about::view(),
            Self::Import(import) => import.view().map(Message::Import),
            Self::NewTag(form) | Self::EditTag(form) => form.view().map(Message::Tag),
            Self::MergeTag(merge) => merge.view().map(Message::Tag),
            Self::DeleteTag(delete) => delete.view().map(Message::Tag),
            Self::RenameFolder(rename) => rename.view().map(Message::Folder),
            Self::RemoveFolder(remove) => remove.view().map(Message::Folder),
            Self::ResolveAll(dialog) => dialog.view().map(Message::Review),
            Self::OfferModel => recognition::offer().map(Message::Recognition),
            Self::Date(dialog) => dialog.view().map(Message::Date),
            Self::Export(dialog) => dialog.view().map(Message::Export),
            Self::RebuildThumbnails => widgets::dialog(
                "Rebuild All Thumbnails?",
                widgets::label(
                    "Thumbnails are made again in the background. Photos show placeholders \
                     until theirs is ready.",
                ),
                vec![
                    cancel(),
                    widgets::text_button(None, "Rebuild", Some(Message::Rebuild), Kind::Primary)
                        .into(),
                ],
                460.0,
            ),
            Self::DownloadModel(download) => download.view().map(Message::Recognition),
            Self::RestoreBackup(_) => widgets::dialog(
                "Restore This Backup?",
                widgets::label(
                    "The library closes and opens again with the catalog from this backup. \
                     Changes made since then are lost, but the current catalog is saved first.",
                ),
                vec![
                    cancel(),
                    widgets::text_button(
                        None,
                        "Restore",
                        Some(Message::Restore),
                        Kind::Destructive,
                    )
                    .into(),
                ],
                460.0,
            ),
        }
    }
}
