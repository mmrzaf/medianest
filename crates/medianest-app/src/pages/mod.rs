//! The pages of an open library, and what a page can ask of it.
//!
//! A page owns what it shows and answers its own messages. Anything beyond
//! the page (opening the viewer, changing photos, asking a question, going
//! elsewhere) it asks for with an [`Action`], so every page does those
//! things the same way.

pub mod folders;
pub mod health;
pub mod home;
pub mod places;
pub mod preferences;
pub mod review;
pub mod river;
pub mod similar;
pub mod tags;
pub mod timeline;

use std::sync::Arc;

use iced::keyboard;
use iced::{Element, Size, Task};
use medianest_service::catalog::{TimelineItem, View};
use medianest_service::core::{AssetId, PathBytes, SourceId};
use medianest_service::{Event, Library};

use crate::actions::Change;
use crate::config::{Config, Setting};
use crate::dialogs::Dialog;
use crate::grid::GridState;
use crate::menu::Menu;
use crate::system::FileUse;
use crate::thumbnails::Thumbnails;
use crate::tiles::Tiles;

/// The pages the main menu and shortcuts reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Gallery,
    Places,
    Tags,
    Folders,
    Review,
    Trash,
    Health,
    Similar,
    Preferences,
}

/// Where the interface can be asked to go.
#[derive(Clone, Debug)]
pub enum Destination {
    Home,
    Section(Section),
    /// The Gallery, searching for this text.
    Search(String),
    /// A set of photos on a page of its own, over the current one.
    Photos(PhotoSet),
    /// A folder of a source; the source itself when `relpath` is empty.
    Folder {
        source: SourceId,
        relpath: PathBytes,
        title: String,
    },
}

/// A set of photos to show on a page of its own.
#[derive(Clone, Debug)]
pub struct PhotoSet {
    pub kind: timeline::Kind,
    pub title: String,
    pub view: View,
}

/// Work the library view does for pages, beyond any one page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Import,
    AddFolder,
    Preferences,
    Shortcuts,
    About,
    NewLibrary,
    OpenLibrary,
    CloseLibrary,
}

/// What a page asks of the library view.
#[derive(Debug)]
pub enum Action<M> {
    None,
    Run(Task<M>),
    /// Open the viewer on these items at this index.
    Open(Arc<Vec<TimelineItem>>, usize),
    Apply(Change),
    /// Move to the trash, first asking about files in linked folders.
    Trash(Vec<AssetId>),
    Menu(Menu<M>),
    Dialog(Dialog),
    Go(Destination),
    Back,
    Command(Command),
    /// Every grid takes this zoom level.
    Zoom(usize),
    /// Change a preference of the application.
    Configure(Setting),
    /// Show an item's original file, or open it.
    File(AssetId, FileUse),
    /// Put the items' original files on the clipboard.
    Copy(Vec<AssetId>),
    /// A short note at the bottom of the window.
    Note(String),
    /// A note that something went wrong.
    Error(String),
}

impl<M: Send + 'static> Action<M> {
    pub fn map<N: Send + 'static>(self, f: impl Fn(M) -> N + Clone + Send + 'static) -> Action<N> {
        match self {
            Self::None => Action::None,
            Self::Run(task) => Action::Run(task.map(f)),
            Self::Open(items, index) => Action::Open(items, index),
            Self::Apply(change) => Action::Apply(change),
            Self::Trash(ids) => Action::Trash(ids),
            Self::Menu(menu) => Action::Menu(menu.map(f)),
            Self::Dialog(dialog) => Action::Dialog(dialog),
            Self::Go(destination) => Action::Go(destination),
            Self::Back => Action::Back,
            Self::Command(command) => Action::Command(command),
            Self::Zoom(zoom) => Action::Zoom(zoom),
            Self::Configure(setting) => Action::Configure(setting),
            Self::File(id, how) => Action::File(id, how),
            Self::Copy(ids) => Action::Copy(ids),
            Self::Note(text) => Action::Note(text),
            Self::Error(text) => Action::Error(text),
        }
    }
}

/// What every page's view may need.
#[derive(Clone, Copy, Debug)]
pub struct Context<'a> {
    pub thumbnails: &'a Thumbnails,
    pub tiles: &'a Tiles,
    /// The window's size, for pages that lay out by it.
    pub window: Size,
    pub config: &'a Config,
    /// Whether the page is the first, with nothing to go back to.
    pub root: bool,
}

/// Numbers the main menu shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub review: u64,
    pub trashed: u64,
}

#[derive(Debug)]
pub enum Page {
    Home(home::Home),
    Photos(Box<timeline::Timeline>),
    Tags(tags::Tags),
    Folders(folders::Folders),
    Folder(folders::Folder),
    Review(review::Review),
    Health(health::Health),
    Similar(similar::Similar),
    Places(places::Places),
    Preferences(preferences::Preferences),
}

#[derive(Clone, Debug)]
pub enum Message {
    Home(home::Message),
    Photos(timeline::Message),
    Tags(tags::Message),
    Folders(folders::Message),
    Folder(folders::FolderMessage),
    Review(review::Message),
    Health(health::Message),
    Similar(similar::Message),
    Places(places::Message),
    Preferences(preferences::Message),
}

impl Page {
    /// The page of a section.
    #[must_use]
    pub fn of(section: Section, config: &Config) -> Self {
        let (zoom, square) = (config.zoom, config.square_tiles);
        match section {
            Section::Gallery => Self::Photos(Box::new(timeline::Timeline::gallery(zoom, square))),
            Section::Trash => Self::Photos(Box::new(timeline::Timeline::trash(zoom, square))),
            Section::Tags => Self::Tags(tags::Tags::default()),
            Section::Folders => Self::Folders(folders::Folders::default()),
            Section::Review => Self::Review(review::Review::default()),
            Section::Health => Self::Health(health::Health::default()),
            Section::Similar => Self::Similar(similar::Similar::default()),
            Section::Places => Self::Places(places::Places::default()),
            Section::Preferences => Self::Preferences(preferences::Preferences::default()),
        }
    }

    /// A page of photos.
    #[must_use]
    pub fn photos(set: PhotoSet, config: &Config) -> Self {
        Self::Photos(Box::new(timeline::Timeline::new(
            set.kind,
            set.title,
            set.view,
            config.zoom,
            config.square_tiles,
        )))
    }

    /// The section this page is the front of, if any.
    #[must_use]
    pub fn section(&self) -> Option<Section> {
        match self {
            Self::Home(_) => None,
            Self::Tags(_) => Some(Section::Tags),
            Self::Folders(_) => Some(Section::Folders),
            Self::Folder(_) => None,
            Self::Review(_) => Some(Section::Review),
            Self::Health(_) => Some(Section::Health),
            Self::Similar(_) => Some(Section::Similar),
            Self::Places(_) => Some(Section::Places),
            Self::Preferences(_) => Some(Section::Preferences),
            Self::Photos(page) => match page.kind() {
                timeline::Kind::Gallery => Some(Section::Gallery),
                timeline::Kind::Trash => Some(Section::Trash),
                timeline::Kind::Tag(_) | timeline::Kind::Fixed => None,
            },
        }
    }

    /// Loads what the page shows.
    pub fn reload(&mut self, library: &Library) -> Task<Message> {
        match self {
            Self::Home(page) => page.reload(library).map(Message::Home),
            Self::Photos(page) => page.reload(library).map(Message::Photos),
            Self::Tags(page) => page.reload(library).map(Message::Tags),
            Self::Folders(page) => page.reload(library).map(Message::Folders),
            Self::Folder(page) => page.reload(library).map(Message::Folder),
            Self::Review(page) => page.reload(library).map(Message::Review),
            Self::Health(page) => page.reload(library).map(Message::Health),
            Self::Similar(page) => page.reload(library).map(Message::Similar),
            Self::Places(page) => page.reload(library).map(Message::Places),
            Self::Preferences(page) => page.reload(library).map(Message::Preferences),
        }
    }

    /// Whether `event` makes what the page shows out of date.
    #[must_use]
    pub fn cares(&self, event: &Event) -> bool {
        let content = matches!(event, Event::ContentChanged | Event::AssetsChanged(_));
        match self {
            Self::Home(_) => content || matches!(event, Event::MomentsChanged),
            Self::Tags(_) => content || matches!(event, Event::TagsChanged),
            Self::Folders(_) | Self::Folder(_) => content || matches!(event, Event::SourcesChanged),
            Self::Review(_) => {
                content || matches!(event, Event::ReviewChanged | Event::SourcesChanged)
            }
            Self::Similar(_) | Self::Places(_) => content,
            Self::Preferences(_) => matches!(event, Event::Job(job) if job.state.is_finished()),
            Self::Health(_) => {
                content
                    || matches!(event, Event::ReviewChanged | Event::SourcesChanged)
                    || matches!(event, Event::Job(job) if job.state.is_finished())
            }
            Self::Photos(page) => {
                content
                    || matches!(page.kind(), timeline::Kind::Tag(_))
                        && matches!(event, Event::TagsChanged)
                    || matches!(page.kind(), timeline::Kind::Fixed)
                        && matches!(event, Event::MomentsChanged)
            }
        }
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match (self, message) {
            (Self::Home(page), Message::Home(message)) => {
                page.update(library, message).map(Message::Home)
            }
            (Self::Photos(page), Message::Photos(message)) => {
                page.update(library, message).map(Message::Photos)
            }
            (Self::Tags(page), Message::Tags(message)) => {
                page.update(library, message).map(Message::Tags)
            }
            (Self::Folders(page), Message::Folders(message)) => {
                page.update(message).map(Message::Folders)
            }
            (Self::Folder(page), Message::Folder(message)) => {
                page.update(library, message).map(Message::Folder)
            }
            (Self::Review(page), Message::Review(message)) => {
                page.update(library, message).map(Message::Review)
            }
            (Self::Health(page), Message::Health(message)) => {
                page.update(library, message).map(Message::Health)
            }
            (Self::Similar(page), Message::Similar(message)) => {
                page.update(library, message).map(Message::Similar)
            }
            (Self::Places(page), Message::Places(message)) => {
                page.update(message).map(Message::Places)
            }
            (Self::Preferences(page), Message::Preferences(message)) => {
                page.update(library, message).map(Message::Preferences)
            }
            _ => Action::None,
        }
    }

    /// A key that no widget used, while this page is on top.
    pub fn key(&mut self, event: &keyboard::Event) -> Action<Message> {
        match self {
            Self::Photos(page) => page.key(event).map(Message::Photos),
            Self::Home(page) => page.key(event).map(Message::Home),
            // Every other page goes back with Escape.
            _ => match event {
                keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    modifiers,
                    ..
                } if modifiers.is_empty() => Action::Back,
                _ => Action::None,
            },
        }
    }

    /// Whether a bar floats at the bottom of the page.
    #[must_use]
    pub fn shows_bar(&self) -> bool {
        match self {
            Self::Photos(page) => page.shows_bar(),
            _ => false,
        }
    }

    /// The items a viewer opened from this page steps through.
    #[must_use]
    pub fn items(&self) -> Option<Arc<Vec<TimelineItem>>> {
        match self {
            Self::Photos(page) => Some(page.grid.items()),
            _ => None,
        }
    }

    /// The page's grid, which follows the zoom level and tile shape.
    #[must_use]
    pub fn grid(&self) -> Option<&GridState> {
        match self {
            Self::Photos(page) => Some(&page.grid),
            _ => None,
        }
    }

    /// Starts searching for `text`, if the page searches.
    pub fn search(&mut self, library: &Library, text: &str) -> Task<Message> {
        match self {
            Self::Photos(page) => page.search(library, text).map(Message::Photos),
            _ => Task::none(),
        }
    }

    pub fn view<'a>(&'a self, context: Context<'a>) -> Element<'a, Message> {
        match self {
            Self::Home(page) => page.view(context).map(Message::Home),
            Self::Photos(page) => page.view(context).map(Message::Photos),
            Self::Tags(page) => page.view(context).map(Message::Tags),
            Self::Folders(page) => page.view().map(Message::Folders),
            Self::Folder(page) => page.view().map(Message::Folder),
            Self::Review(page) => page.view().map(Message::Review),
            Self::Health(page) => page.view().map(Message::Health),
            Self::Similar(page) => page.view(context).map(Message::Similar),
            Self::Places(page) => page.view(context).map(Message::Places),
            Self::Preferences(page) => page.view(context).map(Message::Preferences),
        }
    }
}
