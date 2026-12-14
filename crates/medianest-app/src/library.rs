//! An open library: its stack of pages, the viewer over them, the menus,
//! dialogs and notes that changes bring, and the work in progress.
//!
//! Changes in the library arrive as events. A page they concern is marked
//! out of date and reloaded when it is on top, one load at a time, so a
//! busy import never piles up work for pages nobody is looking at.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Space, button, column, container, row, stack, text};
use iced::{Alignment, Element, Length, Padding, Size, Subscription, Task};
use medianest_service::catalog::Db;
use medianest_service::core::{AssetId, SourceKind};
use medianest_service::vault::LinkedPolicy;
use medianest_service::{Event, JobSnapshot, JobState, Lane, Library};

use crate::actions::{self, Change, Outcome};
use crate::activity::{self, Activity};
use crate::config::{Config, Setting};
use crate::dialogs::{self, Dialog};
use crate::icons;
use crate::menu::Menu;
use crate::pages::{self, Command, Context, Counts, Destination, Page, Section, home::Home};
use crate::shortcuts::{self, Scope, Shortcut};
use crate::system::{self, FileUse};
use crate::theme::{self, size, space};
use crate::thumbnails::{Loaded, Prepared, Thumbnails};
use crate::tiles::Tiles;
use crate::viewer::{self, Viewer};
use crate::widgets;
use crate::work::{self, Feed};

/// How long a note about a change stays.
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
static NEXT_DIALOG: AtomicU64 = AtomicU64::new(1);
const NOTE_TIME: Duration = Duration::from_secs(6);
/// How long a page waits after the library changes before it reloads, so a
/// burst of changes, such as an import's, is one reload and not hundreds.
const REFRESH_DELAY: Duration = Duration::from_millis(400);
/// The longest a page goes without reloading while changes keep coming, as
/// during an import: it then shows progress instead of waiting for the end.
const REFRESH_LONGEST: Duration = Duration::from_secs(3);

/// How much longer to wait before reloading, given when the first change
/// came and the last, or `None` when the time is now: the library has been
/// quiet for [`REFRESH_DELAY`], or changing for [`REFRESH_LONGEST`].
fn refresh_wait((first, last): (Instant, Instant), now: Instant) -> Option<Duration> {
    let quiet = now.saturating_duration_since(last);
    let waited = now.saturating_duration_since(first);
    if quiet >= REFRESH_DELAY || waited >= REFRESH_LONGEST {
        return None;
    }
    Some((REFRESH_DELAY - quiet).min(REFRESH_LONGEST - waited))
}

/// A short note about something that happened, perhaps with Undo.
#[derive(Debug)]
struct Note {
    id: u64,
    text: String,
    undo: bool,
    error: bool,
}

/// A page in the stack, with what its loading stands at.
#[derive(Debug)]
struct Slot {
    /// So that late answers find their page, or find it gone.
    id: u64,
    page: Page,
    /// What it shows is out of date.
    stale: bool,
    /// A load is on its way.
    loading: bool,
}

/// Why the library is being left, for the application to act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Leave {
    Close,
    /// For another library, chosen next.
    Open,
    /// For a new library, set up next.
    Create,
    /// To put this catalog backup in place, then open the library again.
    Restore(PathBuf),
}

#[derive(Debug)]
pub struct LibraryView {
    library: Library,
    thumbnails: Thumbnails,
    tiles: Tiles,
    tiles_loaded: Feed<crate::tiles::Loaded>,
    events: Feed<Event>,
    loaded: Feed<Loaded>,
    pages: Vec<Slot>,
    next_page: u64,
    /// Which opening of a library this is. What a task answers is taken in
    /// only by the view it was started by, never by the next library opened.
    session: u64,
    /// The viewer, and the page it was opened from.
    viewer: Option<(u64, Viewer)>,
    menu: Option<Menu<Message>>,
    dialog: Option<Dialog>,
    /// Which opening of a dialog the one shown is.
    dialog_id: u64,
    note: Option<Note>,
    next_note: u64,
    /// The last change that can be undone.
    undo: Option<Change>,
    activity: Activity,
    counts: Counts,
    counts_stale: bool,
    counting: bool,
    /// A reload of the page on top is waiting out [`REFRESH_DELAY`]: when
    /// the first change it is for came, and the last.
    refresh_waiting: Option<(Instant, Instant)>,
    window: Size,
    clipboard: system::Clipboard,
}

#[derive(Clone, Debug)]
pub enum Message {
    Event(Event),
    Thumbnails(Vec<Loaded>),
    /// A decoded thumbnail, uploaded and ready to show.
    ThumbnailReady(Box<Prepared>),
    /// Once a second while the diagnostics are on: log what the caches hold.
    Diagnostics,
    /// The delay after a change to the library is over.
    Refresh,
    Tiles(Vec<crate::tiles::Loaded>),
    Page(u64, pages::Message),
    /// The answer to a page's load.
    Loaded(u64, pages::Message),
    Viewer(viewer::Message),
    /// From the dialog opened as this one; answers to an earlier dialog are
    /// dropped.
    Dialog(u64, dialogs::Message),
    Activity(activity::Message),
    Key(keyboard::Event),
    /// A menu entry was chosen.
    Chose(Box<Message>),
    /// A change was made, or why not; the flag tells an undo apart.
    Applied(Change, bool, Result<Outcome, String>),
    LinkedCounted(Vec<AssetId>, Result<u64, String>),
    Counted(Result<Counts, String>),
    Undo,
    DismissNote(u64),
    DismissMenu,
    /// A folder to add as a linked source, or none if the chooser was
    /// cancelled.
    FolderChosen(Option<PathBuf>),
    FolderAdded(Result<(), String>),
    /// An original file was shown or opened, or why it was not.
    FileUsed(FileUse, Result<(), String>),
    /// The original files to put on the clipboard, or why they were not found.
    Copy(Result<Vec<PathBuf>, String>),
    Leave(Leave),
}

impl LibraryView {
    /// The view of a library just opened. The recognition model is offered
    /// here, once ever, when the library would use one and none is installed.
    pub fn new(library: Library, config: &mut Config) -> (Self, Task<Message>) {
        let thumbnails = Thumbnails::new(&library);
        let tiles = Tiles::default();
        let mut view = Self {
            events: Feed::new(library.subscribe()),
            loaded: Feed::new(thumbnails.loaded()),
            thumbnails,
            tiles_loaded: Feed::new(tiles.loaded()),
            tiles,
            library,
            pages: Vec::new(),
            next_page: 0,
            session: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
            viewer: None,
            menu: None,
            dialog: None,
            dialog_id: 0,
            note: None,
            next_note: 0,
            undo: None,
            activity: Activity::default(),
            counts: Counts::default(),
            counts_stale: true,
            counting: false,
            refresh_waiting: None,
            window: Size::new(config.window_width, config.window_height),
            clipboard: system::Clipboard::default(),
        };
        let home = Page::Home(Home::new(view.name()));
        let task = view.push(home);
        let counts = view.refresh_counts();
        if !config.model_offered
            && view.library.settings().understand_library
            && !view.library.has_model()
        {
            config.model_offered = true;
            config.save();
            view.dialog = Some(Dialog::OfferModel);
        }
        (view, Task::batch([task, counts]))
    }

    #[must_use]
    pub fn name(&self) -> String {
        let root = self.library.root();
        root.file_name().map_or_else(
            || root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        self.library.root()
    }

    /// Whether work the reader asked for is still running.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.activity.is_busy()
    }

    /// Whether the viewer has the window in fullscreen.
    #[must_use]
    pub fn is_fullscreen(&self) -> bool {
        self.viewer
            .as_ref()
            .is_some_and(|(_, viewer)| viewer.is_fullscreen())
    }

    /// Which opening of a library this is; see the field.
    #[must_use]
    pub fn session(&self) -> u64 {
        self.session
    }

    /// Gives up the library so it can be closed away from the interface.
    #[must_use]
    pub fn into_library(mut self: Box<Self>) -> Library {
        if let Some((_, mut viewer)) = self.viewer.take() {
            viewer.close();
            // Nothing runs after this; the caption is saved here or not at all.
            if let Some(change) = viewer.unsaved_caption()
                && let Err(error) = actions::apply(&self.library, change)
            {
                tracing::warn!(%error, "could not save the caption");
            }
        }
        self.library.clone()
    }

    /// Says `text` at the bottom of the window.
    pub fn note(&mut self, text: String) -> Task<Message> {
        self.show_note(text, false, false)
    }

    pub fn set_window_size(&mut self, size: Size) {
        self.window = size;
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.thumbnails.set_scale(scale);
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            Subscription::run_with(self.events.clone(), |feed| feed.receiver.clone())
                .map(Message::Event),
            Subscription::run_with(self.loaded.clone(), |feed| {
                work::batches(feed.receiver.clone())
            })
            .map(Message::Thumbnails),
            Subscription::run_with(self.tiles_loaded.clone(), |feed| {
                work::batches(feed.receiver.clone())
            })
            .map(Message::Tiles),
            keyboard::listen().map(Message::Key),
        ];
        if let Some((_, viewer)) = &self.viewer {
            subscriptions.push(viewer.subscription().map(Message::Viewer));
        }
        // Developer diagnostics: `MEDIANEST_LOG=medianest::diag=debug`.
        if tracing::enabled!(target: "medianest::diag", tracing::Level::DEBUG) {
            subscriptions
                .push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Diagnostics));
        }
        Subscription::batch(subscriptions)
    }

    // ----- the stack of pages ------------------------------------------------

    fn push(&mut self, page: Page) -> Task<Message> {
        let id = self.next_page;
        self.next_page += 1;
        self.pages.push(Slot {
            id,
            page,
            stale: true,
            loading: false,
        });
        self.refresh_top()
    }

    /// Reloads the page on top if it is out of date and not loading.
    fn refresh_top(&mut self) -> Task<Message> {
        let library = self.library.clone();
        let Some(slot) = self.pages.last_mut() else {
            return Task::none();
        };
        if !slot.stale || slot.loading {
            return Task::none();
        }
        slot.stale = false;
        slot.loading = true;
        let id = slot.id;
        slot.page
            .reload(&library)
            .map(move |message| Message::Loaded(id, message))
    }

    /// Reloads the page on top once the library has been quiet for a moment.
    fn refresh_soon(&mut self) -> Task<Message> {
        if !self.pages.last().is_some_and(|slot| slot.stale) {
            return Task::none();
        }
        let now = Instant::now();
        match &mut self.refresh_waiting {
            // The timer already running looks at this change when it ends.
            Some((_, last)) => {
                *last = now;
                Task::none()
            }
            None => {
                self.refresh_waiting = Some((now, now));
                Task::perform(smol::Timer::after(REFRESH_DELAY), |_| Message::Refresh)
            }
        }
    }

    /// The timer of [`Self::refresh_soon`] ended: reload if the library has
    /// been quiet since, or has not been for long enough; else wait again.
    fn refresh_due(&mut self) -> Task<Message> {
        let Some((first, last)) = self.refresh_waiting else {
            return Task::none();
        };
        match refresh_wait((first, last), Instant::now()) {
            None => {
                self.refresh_waiting = None;
                self.refresh_top()
            }
            Some(wait) => Task::perform(smol::Timer::after(wait), |_| Message::Refresh),
        }
    }

    fn back(&mut self) -> Task<Message> {
        if self.pages.len() > 1 {
            self.pages.pop();
        }
        self.refresh_top()
    }

    fn go(&mut self, destination: Destination, config: &Config) -> Task<Message> {
        let closing = self.close_viewer();
        let going = self.go_to(destination, config);
        Task::batch([closing, going])
    }

    fn go_to(&mut self, destination: Destination, config: &Config) -> Task<Message> {
        self.menu = None;
        match destination {
            Destination::Home => {
                self.pages.truncate(1);
                self.refresh_top()
            }
            Destination::Section(section) => self.open_section(section, config),
            Destination::Search(text) => {
                let opened = self.open_section(Section::Gallery, config);
                let library = self.library.clone();
                let search = match self.pages.last_mut() {
                    Some(slot) => {
                        let id = slot.id;
                        slot.page
                            .search(&library, &text)
                            .map(move |message| Message::Loaded(id, message))
                    }
                    None => Task::none(),
                };
                Task::batch([opened, search])
            }
            Destination::Photos(set) => self.push(Page::photos(set, config)),
            Destination::Folder {
                source,
                relpath,
                title,
            } => self.push(Page::Folder(pages::folders::Folder::new(
                source, relpath, title,
            ))),
        }
    }

    /// Shows a section right over Home, keeping it as it was if it is
    /// already there.
    fn open_section(&mut self, section: Section, config: &Config) -> Task<Message> {
        if self
            .pages
            .get(1)
            .is_some_and(|slot| slot.page.section() == Some(section))
        {
            self.pages.truncate(2);
            return self.refresh_top();
        }
        self.pages.truncate(1);
        self.push(Page::of(section, config))
    }

    /// Closes the viewer, saving a caption typed but not yet saved.
    fn close_viewer(&mut self) -> Task<Message> {
        let Some((_, mut viewer)) = self.viewer.take() else {
            return Task::none();
        };
        viewer.close();
        let window = if viewer.is_fullscreen() {
            viewer::window_mode(false)
        } else {
            Task::none()
        };
        let save = viewer
            .unsaved_caption()
            .map_or_else(Task::none, |change| self.apply(change));
        Task::batch([window, save])
    }

    // ----- messages ------------------------------------------------------------

    pub fn update(&mut self, message: Message, config: &mut Config) -> Task<Message> {
        match message {
            Message::Event(event) => self.event(event),
            Message::Thumbnails(batch) => Task::batch(batch.into_iter().map(|loaded| {
                self.thumbnails
                    .receive(loaded)
                    .map(|prepared| Message::ThumbnailReady(Box::new(prepared)))
            })),
            Message::Refresh => self.refresh_due(),
            Message::Diagnostics => {
                let stats = self.thumbnails.stats();
                tracing::debug!(
                    target: "medianest::diag",
                    decoded = stats.decoded,
                    evicted = stats.evicted,
                    outdated = stats.outdated,
                    upload_failures = stats.upload_failures,
                    cached = stats.cached,
                    cached_mb = stats.cached_bytes / (1024 * 1024),
                    uploaded = stats.uploaded,
                    queued = stats.queued,
                    "thumbnails"
                );
                Task::none()
            }
            Message::ThumbnailReady(prepared) => {
                self.thumbnails.install(*prepared);
                Task::none()
            }
            Message::Tiles(batch) => {
                for loaded in batch {
                    self.tiles.receive(loaded);
                }
                Task::none()
            }
            Message::Page(id, message) => self.page_message(id, message, config),
            Message::Loaded(id, message) => {
                if let Some(slot) = self.pages.iter_mut().find(|slot| slot.id == id) {
                    slot.loading = false;
                }
                let answered = self.page_message(id, message, config);
                let items = self.viewer_items(id);
                Task::batch([answered, items, self.refresh_soon()])
            }
            Message::Viewer(message) => self.viewer_message(message, config),
            Message::Dialog(id, message) if id == self.dialog_id => {
                self.dialog_message(message, config)
            }
            Message::Dialog(..) => Task::none(),
            Message::Activity(message) => {
                self.activity.update(&self.library, message);
                Task::none()
            }
            Message::Key(event) => self.key(&event, config),
            Message::Chose(message) => {
                self.menu = None;
                self.update(*message, config)
            }
            Message::Applied(change, undoing, result) => self.applied(&change, undoing, result),
            Message::LinkedCounted(ids, result) => match result {
                Ok(0) => self.apply(Change::Trash(ids, LinkedPolicy::MoveToTrash)),
                Ok(linked) => self.open_dialog(Dialog::TrashLinked { ids, linked }),
                Err(error) => {
                    self.show_note(format!("Could not move to the trash: {error}"), false, true)
                }
            },
            Message::Counted(result) => {
                self.counting = false;
                if let Ok(counts) = result {
                    self.counts = counts;
                    if let Some(Slot {
                        page: Page::Home(home),
                        ..
                    }) = self.pages.first_mut()
                    {
                        home.set_counts(counts);
                    }
                }
                self.refresh_counts()
            }
            Message::Undo => {
                if let Some(note) = &self.note
                    && note.undo
                {
                    self.note = None;
                }
                match self.undo.take() {
                    Some(change) => self.run_change(change, true),
                    None => Task::none(),
                }
            }
            Message::DismissNote(id) => {
                if self.note.as_ref().is_some_and(|note| note.id == id) {
                    self.note = None;
                }
                Task::none()
            }
            Message::DismissMenu => {
                self.menu = None;
                Task::none()
            }
            Message::FolderChosen(None) => Task::none(),
            Message::FolderChosen(Some(folder)) => Task::perform(
                self.library.run(move |library| {
                    library
                        .add_folder(&folder)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                }),
                |result| {
                    Message::FolderAdded(result.unwrap_or_else(|| Err("the library closed".into())))
                },
            ),
            Message::FolderAdded(Ok(())) => self.show_note(
                "Folder added. Its photos appear as MediaNest finds them.".to_owned(),
                false,
                false,
            ),
            Message::FolderAdded(Err(error)) => {
                self.show_note(format!("Could not add the folder: {error}"), false, true)
            }
            Message::Copy(Ok(paths)) => {
                let count = paths.len() as u64;
                match self.clipboard.copy_files(&paths) {
                    Ok(()) => self.show_note(
                        format!("Copied {}", crate::format::items(count)),
                        false,
                        false,
                    ),
                    Err(error) => {
                        self.show_note(format!("Could not copy the files: {error}"), false, true)
                    }
                }
            }
            Message::Copy(Err(error)) => {
                self.show_note(format!("Could not copy the files: {error}"), false, true)
            }
            Message::FileUsed(_, Ok(())) => Task::none(),
            Message::FileUsed(how, Err(error)) => {
                self.show_note(format!("{}: {error}", how.failure()), false, true)
            }
            // The application answers these.
            Message::Leave(_) => Task::none(),
        }
    }

    fn event(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::ThumbnailReady(_, uuid) => {
                self.thumbnails.thumbnail_ready(uuid);
                Task::none()
            }
            Event::ThumbnailFailed(id) => {
                self.thumbnails.thumbnail_failed(id);
                Task::none()
            }
            Event::Job(job) => match self.activity.job(job) {
                Some(finished) => {
                    let note = self.job_finished(&finished);
                    let stale = self.outdated(&Event::Job(finished));
                    Task::batch([note, stale])
                }
                None => Task::none(),
            },
            event => self.outdated(&event),
        }
    }

    /// Marks the pages `event` makes out of date, and loads the one on top
    /// again.
    fn outdated(&mut self, event: &Event) -> Task<Message> {
        for slot in &mut self.pages {
            if slot.page.cares(event) {
                slot.stale = true;
            }
        }
        let detail = match (event, &mut self.viewer) {
            (Event::AssetsChanged(ids), Some((_, viewer))) if viewer.shows_any(ids) => {
                viewer.refresh_detail(&self.library).map(Message::Viewer)
            }
            _ => Task::none(),
        };
        if matches!(
            event,
            Event::ContentChanged
                | Event::AssetsChanged(_)
                | Event::ReviewChanged
                | Event::SourcesChanged
        ) {
            self.counts_stale = true;
        }
        Task::batch([detail, self.refresh_soon(), self.refresh_counts()])
    }

    fn job_finished(&mut self, job: &JobSnapshot) -> Task<Message> {
        if job.lane != Lane::Foreground {
            return Task::none();
        }
        match job.state {
            JobState::Completed if !job.summary.is_empty() => {
                self.show_note(job.summary.clone(), false, false)
            }
            JobState::Failed => self.show_note(
                format!(
                    "{}: {}",
                    job.title,
                    job.error.as_deref().unwrap_or("something went wrong")
                ),
                false,
                true,
            ),
            _ => Task::none(),
        }
    }

    /// Counts what the main menu shows, one count at a time.
    fn refresh_counts(&mut self) -> Task<Message> {
        if !self.counts_stale || self.counting {
            return Task::none();
        }
        self.counts_stale = false;
        self.counting = true;
        Task::perform(
            self.library.run(|library| {
                let stats = library.read(Db::stats).map_err(|e| e.to_string())?;
                let review = library
                    .review_counts()
                    .map_err(|e| e.to_string())?
                    .iter()
                    .map(|(_, count)| count)
                    .sum();
                Ok(Counts {
                    review,
                    trashed: stats.trashed,
                })
            }),
            |result| Message::Counted(result.unwrap_or_else(|| Err("the library closed".into()))),
        )
    }

    fn page_message(
        &mut self,
        id: u64,
        message: pages::Message,
        config: &mut Config,
    ) -> Task<Message> {
        let library = self.library.clone();
        let Some(slot) = self.pages.iter_mut().find(|slot| slot.id == id) else {
            return Task::none();
        };
        let action = slot.page.update(&library, message);
        self.page_action(id, action, config)
    }

    /// The viewer opened from page `id` follows what the page now shows.
    fn viewer_items(&mut self, id: u64) -> Task<Message> {
        let items = self
            .pages
            .iter()
            .find(|slot| slot.id == id)
            .and_then(|slot| slot.page.items());
        match (&mut self.viewer, items) {
            (Some((from, viewer)), Some(items)) if *from == id => {
                if items.is_empty() {
                    self.close_viewer()
                } else {
                    viewer.set_items(&self.library, items).map(Message::Viewer)
                }
            }
            _ => Task::none(),
        }
    }

    fn page_action(
        &mut self,
        id: u64,
        action: pages::Action<pages::Message>,
        config: &mut Config,
    ) -> Task<Message> {
        match action {
            pages::Action::None => Task::none(),
            pages::Action::Run(task) => task.map(move |message| Message::Page(id, message)),
            pages::Action::Open(items, index) => {
                let in_trash = self
                    .pages
                    .iter()
                    .find(|slot| slot.id == id)
                    .is_some_and(|slot| slot.page.section() == Some(Section::Trash));
                let closing = self.close_viewer();
                let (viewer, task) = Viewer::open(
                    &self.library,
                    items,
                    index,
                    config.start_muted,
                    config.slideshow_seconds,
                    in_trash,
                );
                self.viewer = Some((id, viewer));
                Task::batch([closing, task.map(Message::Viewer)])
            }
            pages::Action::Apply(change) => self.apply(change),
            pages::Action::Trash(ids) => self.trash(ids),
            pages::Action::Menu(menu) => {
                self.menu = Some(
                    menu.map(move |message| Message::Chose(Box::new(Message::Page(id, message)))),
                );
                Task::none()
            }
            pages::Action::Dialog(dialog) => self.open_dialog(dialog),
            pages::Action::Go(destination) => self.go(destination, config),
            pages::Action::Back => self.back(),
            pages::Action::Command(command) => self.command(command, config),
            pages::Action::Zoom(zoom) => {
                config.zoom = zoom;
                for slot in &self.pages {
                    if let Some(grid) = slot.page.grid() {
                        grid.set_zoom(zoom);
                    }
                }
                Task::none()
            }
            pages::Action::Configure(setting) => {
                config.set(setting);
                if let Setting::SquareTiles(square) = setting {
                    for slot in &self.pages {
                        if let Some(grid) = slot.page.grid() {
                            grid.set_square(square);
                        }
                    }
                }
                Task::none()
            }
            pages::Action::File(id, how) => self.use_file(id, how),
            pages::Action::Copy(ids) => self.copy_files(ids),
            pages::Action::Note(text) => self.show_note(text, false, false),
            pages::Action::Error(text) => self.show_note(text, false, true),
        }
    }

    fn command(&mut self, command: Command, config: &mut Config) -> Task<Message> {
        self.menu = None;
        match command {
            Command::Shortcuts => self.open_dialog(Dialog::Shortcuts),
            Command::About => self.open_dialog(Dialog::About),
            Command::NewLibrary => Task::done(Message::Leave(Leave::Create)),
            Command::OpenLibrary => Task::done(Message::Leave(Leave::Open)),
            Command::CloseLibrary => Task::done(Message::Leave(Leave::Close)),
            Command::Import => self.open_dialog(Dialog::Import(Box::default())),
            Command::AddFolder => Task::perform(
                rfd::AsyncFileDialog::new()
                    .set_title("Add a Folder")
                    .pick_folder(),
                |folder| Message::FolderChosen(folder.map(|handle| handle.path().to_path_buf())),
            ),
            Command::Preferences => self.go(Destination::Section(Section::Preferences), config),
        }
    }

    fn viewer_message(&mut self, message: viewer::Message, config: &Config) -> Task<Message> {
        let library = self.library.clone();
        let Some((_, viewer)) = &mut self.viewer else {
            return Task::none();
        };
        let action = viewer.update(&library, message);
        self.viewer_action(action, config)
    }

    fn viewer_action(&mut self, action: viewer::Action, config: &Config) -> Task<Message> {
        match action {
            viewer::Action::None => Task::none(),
            viewer::Action::Run(task) => task.map(Message::Viewer),
            viewer::Action::Close => self.close_viewer(),
            viewer::Action::Search(query) => {
                let closing = self.close_viewer();
                let going = self.go_to(Destination::Search(query), config);
                Task::batch([closing, going])
            }
            viewer::Action::Error(error) => self.show_note(error, false, true),
            viewer::Action::Apply(change) => self.apply(change),
            viewer::Action::Trash(ids) => self.trash(ids),
            viewer::Action::Forget(ids) => self.open_dialog(Dialog::Forget(ids)),
            viewer::Action::Dialog(dialog) => self.open_dialog(dialog),
            viewer::Action::File(id, how) => self.use_file(id, how),
            viewer::Action::Copy(id) => self.copy_files(vec![id]),
            viewer::Action::Menu(menu) => {
                self.menu =
                    Some(menu.map(|message| Message::Chose(Box::new(Message::Viewer(message)))));
                Task::none()
            }
        }
    }

    fn open_dialog(&mut self, mut dialog: Dialog) -> Task<Message> {
        self.menu = None;
        self.dialog_id = NEXT_DIALOG.fetch_add(1, Ordering::Relaxed);
        let id = self.dialog_id;
        let start = dialog
            .start(&self.library)
            .map(move |message| Message::Dialog(id, message));
        self.dialog = Some(dialog);
        start
    }

    fn dialog_message(&mut self, message: dialogs::Message, config: &mut Config) -> Task<Message> {
        let id = self.dialog_id;
        let Some(dialog) = &mut self.dialog else {
            return Task::none();
        };
        match dialog.update(&self.library, config, message) {
            dialogs::Action::Stay => Task::none(),
            dialogs::Action::Close => {
                self.dialog = None;
                Task::none()
            }
            dialogs::Action::Run(task) => task.map(move |message| Message::Dialog(id, message)),
            dialogs::Action::Apply(change) => {
                self.dialog = None;
                self.apply(change)
            }
            dialogs::Action::Leave(leave) => {
                self.dialog = None;
                Task::done(Message::Leave(leave))
            }
            dialogs::Action::Done(note) => {
                self.dialog = None;
                self.show_note(note, false, false)
            }
            dialogs::Action::Error(error) => {
                self.dialog = None;
                self.show_note(error, false, true)
            }
        }
    }

    fn key(&mut self, event: &keyboard::Event, config: &mut Config) -> Task<Message> {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
            return Task::none();
        };
        let escape = *key == Key::Named(Named::Escape);
        // The dialog's own layer takes Escape.
        if self.dialog.is_some() {
            return Task::none();
        }
        if self.menu.is_some() {
            if escape {
                self.menu = None;
            }
            return Task::none();
        }
        if let Some(shortcut) = shortcuts::find(Scope::General, key, *modifiers)
            .or_else(|| shortcuts::find(Scope::Navigation, key, *modifiers))
        {
            return match shortcut {
                Shortcut::Import => self.command(Command::Import, config),
                Shortcut::Search => self.go(Destination::Search(String::new()), config),
                Shortcut::Undo => self.update(Message::Undo, config),
                Shortcut::Preferences => self.command(Command::Preferences, config),
                Shortcut::Shortcuts => self.command(Command::Shortcuts, config),
                Shortcut::Home => self.go(Destination::Home, config),
                Shortcut::Back => {
                    if self.viewer.is_some() {
                        self.update(Message::Viewer(viewer::Message::Escape), config)
                    } else {
                        self.back()
                    }
                }
                Shortcut::Gallery => self.go(Destination::Section(Section::Gallery), config),
                Shortcut::Places => self.go(Destination::Section(Section::Places), config),
                Shortcut::Tags => self.go(Destination::Section(Section::Tags), config),
                // The application answers the rest, on every screen.
                _ => Task::none(),
            };
        }
        let library = self.library.clone();
        if let Some((_, viewer)) = &mut self.viewer {
            let action = viewer.key(&library, event, self.window);
            return self.viewer_action(action, config);
        }
        let Some(slot) = self.pages.last_mut() else {
            return Task::none();
        };
        let id = slot.id;
        let action = slot.page.key(event);
        self.page_action(id, action, config)
    }

    /// Shows an item's original file in the file manager, or opens it.
    fn use_file(&self, id: AssetId, how: FileUse) -> Task<Message> {
        let library = self.library.clone();
        Task::perform(
            async move {
                let path = library
                    .run(move |library| library.original_path(id).map_err(|e| e.to_string()))
                    .await
                    .unwrap_or_else(|| Err("the library closed".to_owned()))?;
                match how {
                    FileUse::Reveal => system::reveal(path).await,
                    FileUse::Open => system::open(path).await,
                }
            },
            move |result| Message::FileUsed(how, result),
        )
    }

    /// Finds the items' original files, to put on the clipboard.
    fn copy_files(&self, ids: Vec<AssetId>) -> Task<Message> {
        Task::perform(
            self.library.run(move |library| {
                ids.iter()
                    .map(|id| library.original_path(*id).map_err(|e| e.to_string()))
                    .collect::<Result<Vec<_>, _>>()
            }),
            |result| Message::Copy(result.unwrap_or_else(|| Err("the library closed".to_owned()))),
        )
    }

    // ----- changes -------------------------------------------------------------

    /// Moves items to the trash, first asking about any whose only file is
    /// in a linked folder. When that cannot be told, nothing is moved.
    fn trash(&mut self, ids: Vec<AssetId>) -> Task<Message> {
        if ids.is_empty() {
            return Task::none();
        }
        let check = ids.clone();
        Task::perform(
            self.library.run(move |library| {
                let mut linked = 0;
                for id in &check {
                    let files = library
                        .read(|db| db.files_of(*id))
                        .map_err(|error| error.to_string())?;
                    if !files.is_empty()
                        && files
                            .iter()
                            .all(|file| file.source_kind == SourceKind::Linked)
                    {
                        linked += 1;
                    }
                }
                Ok(linked)
            }),
            move |result| {
                Message::LinkedCounted(
                    ids.clone(),
                    result.unwrap_or_else(|| Err("the library closed".to_owned())),
                )
            },
        )
    }

    fn apply(&mut self, change: Change) -> Task<Message> {
        self.run_change(change, false)
    }

    /// Makes a change, or undoes one when `undoing`.
    fn run_change(&mut self, change: Change, undoing: bool) -> Task<Message> {
        self.menu = None;
        let work = change.clone();
        Task::perform(
            self.library
                .run(move |library| actions::apply(library, work)),
            move |result| {
                Message::Applied(
                    change.clone(),
                    undoing,
                    result.unwrap_or_else(|| Err("the library closed".to_owned())),
                )
            },
        )
    }

    fn applied(
        &mut self,
        change: &Change,
        undoing: bool,
        result: Result<Outcome, String>,
    ) -> Task<Message> {
        match result {
            // An undo is not offered again: undoing it would only redo.
            Ok(outcome) if undoing => {
                if outcome.failed.is_empty() {
                    self.show_note("Undone".to_owned(), false, false)
                } else {
                    self.applied(
                        change,
                        false,
                        Ok(Outcome {
                            undo: None,
                            ..outcome
                        }),
                    )
                }
            }
            Ok(outcome) => {
                let undoable = outcome.undo.is_some();
                if undoable {
                    self.undo = outcome.undo;
                }
                match (outcome.note, outcome.failed.first()) {
                    (note, Some((name, reason))) => {
                        let mut text = format!("{name}: {reason}");
                        if outcome.failed.len() > 1 {
                            text = format!("{text}, and {} more", outcome.failed.len() - 1);
                        }
                        if let Some(note) = note {
                            text = format!("{note}. {text}");
                        }
                        self.show_note(text, undoable, true)
                    }
                    (Some(note), None) => self.show_note(note, undoable, false),
                    (None, None) => Task::none(),
                }
            }
            Err(error) => self.show_note(
                format!("{}: {error}", actions::what_failed(change)),
                false,
                true,
            ),
        }
    }

    fn show_note(&mut self, text: String, undo: bool, error: bool) -> Task<Message> {
        self.next_note += 1;
        let id = self.next_note;
        self.note = Some(Note {
            id,
            text,
            undo,
            error,
        });
        Task::perform(smol::Timer::after(NOTE_TIME), move |_| {
            Message::DismissNote(id)
        })
    }

    // ----- view ------------------------------------------------------------------

    /// Lets the map follow the theme.
    pub fn set_dark_map(&mut self, dark: bool) {
        self.tiles.set_dark(dark);
    }

    pub fn view<'a>(&'a self, config: &'a Config) -> Element<'a, Message> {
        let mut content: Element<'a, Message> = match (&self.viewer, self.pages.last()) {
            (Some((_, viewer)), _) => viewer
                .view(&self.thumbnails, self.window.width)
                .map(Message::Viewer),
            (None, Some(slot)) => {
                let id = slot.id;
                slot.page
                    .view(Context {
                        thumbnails: &self.thumbnails,
                        tiles: &self.tiles,
                        window: self.window,
                        config,
                        root: self.pages.len() == 1,
                    })
                    .map(move |message| Message::Page(id, message))
            }
            (None, None) => Space::new().into(),
        };

        let mut bottom = column![].spacing(space::S).align_x(Alignment::Center);
        if let Some(note) = &self.note {
            bottom = bottom.push(note_view(note));
        }
        if self.viewer.is_none()
            && let Some(activity) = self.activity.view()
        {
            bottom = bottom.push(activity.map(Message::Activity));
        }
        // Above any bar floating at the bottom of the page, so a note never
        // sits where one of its buttons was.
        let lift = if self.viewer.is_none()
            && self.pages.last().is_some_and(|slot| slot.page.shows_bar())
        {
            widgets::FLOATING_BAR_HEIGHT + space::S
        } else {
            0.0
        };
        content = stack![
            content,
            container(bottom)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_bottom(Length::Fill)
                .center_x(Length::Fill)
                .padding(Padding {
                    bottom: space::XL + lift,
                    ..Padding::new(space::XL)
                })
        ]
        .into();

        let layer = match (&self.dialog, &self.menu) {
            (Some(dialog), _) => Some(widgets::modal(
                dialog
                    .view()
                    .map(|message| Message::Dialog(self.dialog_id, message)),
                Message::Dialog(self.dialog_id, dialogs::Message::Cancel),
            )),
            (None, Some(menu)) => Some(menu.layer(self.window, Message::DismissMenu)),
            (None, None) => None,
        };
        widgets::layered(content, layer)
    }
}

fn note_view(note: &Note) -> Element<'_, Message> {
    let error = note.error;
    let mut body =
        row![
            text(note.text.as_str())
                .size(size::BODY)
                .style(move |theme: &iced::Theme| text::Style {
                    color: Some(if error {
                        theme::tokens(theme).danger
                    } else {
                        theme::tokens(theme).text
                    }),
                })
        ]
        .spacing(space::L)
        .align_y(Alignment::Center);
    if note.undo {
        body = body.push(
            button(text("Undo").size(size::BODY).font(theme::SEMIBOLD))
                .padding(Padding::from([4, 10]))
                .style(theme::link)
                .on_press(Message::Undo),
        );
    }
    body = body.push(widgets::icon_button(
        icons::CLOSE,
        "Dismiss",
        Some(Message::DismissNote(note.id)),
    ));
    container(body)
        .padding(Padding::from([8, 8]).left(space::L))
        .max_width(640)
        .style(theme::floating)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reload_waits_for_quiet_but_not_for_ever() {
        let start = Instant::now();
        let at = |millis: u64| start + Duration::from_millis(millis);

        // One change: reload when it is 400 ms old.
        assert_eq!(
            refresh_wait((at(0), at(0)), at(100)),
            Some(Duration::from_millis(300))
        );
        assert_eq!(refresh_wait((at(0), at(0)), at(400)), None);

        // More changes push it back.
        assert_eq!(
            refresh_wait((at(0), at(300)), at(400)),
            Some(Duration::from_millis(300))
        );

        // A change every 100 ms for ever still shows progress after 3 s.
        assert!(refresh_wait((at(0), at(2_950)), at(2_999)).is_some());
        assert_eq!(refresh_wait((at(0), at(3_000)), at(3_000)), None);
        assert_eq!(
            refresh_wait((at(0), at(2_900)), at(2_950)),
            Some(Duration::from_millis(50))
        );
    }
}
