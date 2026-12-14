//! One photo or video at a time, filling the window.

mod info;
mod picture;
mod surface;
mod video;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use iced::widget::image;
use iced::widget::{Space, button, center, column, container, mouse_area, row, stack, text};
use iced::{Alignment, Element, Length, Padding, Size, Subscription, Task};
use iced::{event, keyboard, mouse, window};
use medianest_service::catalog::{TimelineItem, flags};
use medianest_service::core::{AssetId, AssetUuid, TagId};
use medianest_service::media::PREVIEW_LONG_SIDE;
use medianest_service::media::player;
use medianest_service::{AssetDetail, Library};

use self::picture::{Picture, Zoom};
use crate::actions::Change;
use crate::dialogs::Dialog;
use crate::dialogs::date::Date;
use crate::dialogs::export::Export;
use crate::format;
use crate::icons;
use crate::menu::{Entry, Menu};
use crate::shortcuts::{self, Scope, Shortcut};
use crate::system::FileUse;
use crate::theme::{self, size, space};
use crate::thumbnails::{self, Thumbnails};
use crate::widgets;

fn next_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug)]
pub struct Viewer {
    items: Arc<Vec<TimelineItem>>,
    index: usize,
    /// Changes with each item shown, so late answers about an earlier one
    /// are ignored. Taken from one count for all viewers, so an answer to a
    /// viewer that was closed cannot pass for one the next is waiting for.
    generation: u64,
    preview: Option<(AssetUuid, iced_runtime::image::Allocation)>,
    /// The photo at full resolution, loaded once someone zooms in.
    full: Option<(AssetUuid, iced_runtime::image::Allocation)>,
    full_asked: bool,
    zoom: Zoom,
    /// The caption as typed, and the item it belongs to.
    caption: String,
    caption_of: Option<AssetId>,
    failure: Option<String>,
    detail: Option<Box<AssetDetail>>,
    detail_error: Option<String>,
    video: Option<video::Playback>,
    /// The motion of a Live Photo, while it plays once over the photo.
    live: Option<video::Playback>,
    info: bool,
    start_muted: bool,
    slide_seconds: u32,
    /// Opened from the Trash, where items are restored or removed.
    in_trash: bool,
    fullscreen: bool,
    slideshow: Option<Slideshow>,
    /// Whether the buttons over the photo show. In fullscreen they go
    /// when the pointer rests.
    chrome: bool,
    last_motion: Instant,
    /// A check for a resting pointer is on its way.
    rest_check: bool,
}

/// A slideshow running.
#[derive(Debug)]
struct Slideshow {
    /// Seconds each photo shows; a video plays to its end.
    seconds: u32,
    /// Changes with each step, so a late timer does not step twice.
    step: u64,
    /// It made the window fullscreen, so ending it leaves fullscreen.
    went_fullscreen: bool,
}

/// How long the pointer rests before the buttons go in fullscreen.
const REST: Duration = Duration::from_millis(2500);

#[derive(Clone, Debug)]
pub enum Message {
    Preview(
        u64,
        AssetUuid,
        Result<iced_runtime::image::Allocation, String>,
    ),
    Full(
        u64,
        AssetUuid,
        Result<iced_runtime::image::Allocation, String>,
    ),
    Zoom(Zoom),
    Detail(u64, Result<Box<AssetDetail>, String>),
    VideoFile(u64, Result<PathBuf, String>),
    /// From the video with this id; those of a video since replaced are dropped.
    Video(u64, video::Message),
    Previous,
    Next,
    Close,
    ToggleInfo,
    ToggleFavorite,
    RotateLeft,
    RotateRight,
    Trash,
    Restore,
    Forget,
    ShowMenu,
    ChangeDate,
    Export,
    Copy,
    File(FileUse),
    Caption(String),
    SaveCaption,
    Rate(u8),
    AddTag,
    RemoveTag(TagId),
    /// Show one of the item's files, by its place in the details.
    RevealFile(usize),
    Revealed(Result<(), String>),
    CaptionSaved(Result<(), String>),
    /// Escape: ends the slideshow, then fullscreen, then the viewer.
    Escape,
    ToggleFullscreen,
    ToggleSlideshow,
    /// Time for the next slide, for the slideshow step it was set for.
    Slide(u64),
    PointerMoved,
    CheckRest,
    /// Find the items with a tag, by its name.
    SearchTag(String),
    ConfirmTag(TagId),
    /// Play the motion of a Live Photo.
    PlayLive,
    LiveFile(u64, Result<Option<PathBuf>, String>),
    /// The same for the motion of a Live Photo.
    Live(u64, video::Message),
}

/// What the library should do for the viewer.
#[derive(Debug)]
pub enum Action {
    None,
    Run(Task<Message>),
    Close,
    Apply(Change),
    Trash(Vec<AssetId>),
    /// Ask before removing trashed items for good.
    Forget(Vec<AssetId>),
    Menu(Menu<Message>),
    Dialog(Dialog),
    /// Show the item's original file, or open it.
    File(AssetId, FileUse),
    /// Put the item's original file on the clipboard.
    Copy(AssetId),
    /// Say that something went wrong.
    Error(String),
    /// Close and search the library for this.
    Search(String),
}

impl Viewer {
    /// Opens on `items[index]`.
    pub fn open(
        library: &Library,
        items: Arc<Vec<TimelineItem>>,
        index: usize,
        start_muted: bool,
        slide_seconds: u32,
        in_trash: bool,
    ) -> (Self, Task<Message>) {
        let mut viewer = Self {
            items,
            index,
            generation: next_generation(),
            preview: None,
            full: None,
            full_asked: false,
            zoom: Zoom::FIT,
            caption: String::new(),
            caption_of: None,
            failure: None,
            detail: None,
            detail_error: None,
            video: None,
            live: None,
            info: false,
            start_muted,
            slide_seconds,
            in_trash,
            fullscreen: false,
            slideshow: None,
            chrome: true,
            last_motion: Instant::now(),
            rest_check: false,
        };
        let task = viewer.show(library, index);
        (viewer, task)
    }

    fn current(&self) -> Option<&TimelineItem> {
        self.items.get(self.index)
    }

    /// The video's reports while one plays, and the pointer's moves in
    /// fullscreen.
    pub fn subscription(&self) -> Subscription<Message> {
        let video = match self.video.as_ref().and_then(video::Playback::feed) {
            Some(feed) => Subscription::run_with(feed.clone(), |feed| feed.receiver.clone())
                .with(self.video.as_ref().map_or(0, video::Playback::id))
                .map(|(id, event)| Message::Video(id, video::Message::Player(event))),
            None => Subscription::none(),
        };
        let live = match self.live.as_ref().and_then(video::Playback::feed) {
            Some(feed) => Subscription::run_with(feed.clone(), |feed| feed.receiver.clone())
                .with(self.live.as_ref().map_or(0, video::Playback::id))
                .map(|(id, event)| Message::Live(id, video::Message::Player(event))),
            None => Subscription::none(),
        };
        let pointer = if self.fullscreen {
            event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(mouse::Event::CursorMoved { .. }) => Some(Message::PointerMoved),
                _ => None,
            })
        } else {
            Subscription::none()
        };
        Subscription::batch([video, live, pointer])
    }

    #[must_use]
    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    fn set_fullscreen(&mut self, on: bool) -> Task<Message> {
        self.fullscreen = on;
        self.chrome = true;
        let rest = if on {
            self.pointer_moved()
        } else {
            Task::none()
        };
        Task::batch([window_mode(on), rest])
    }

    /// Shows the buttons again, and checks later whether the pointer rested.
    fn pointer_moved(&mut self) -> Task<Message> {
        self.last_motion = Instant::now();
        self.chrome = true;
        if self.rest_check {
            return Task::none();
        }
        self.rest_check = true;
        Task::perform(smol::Timer::after(REST), |_| Message::CheckRest)
    }

    fn start_slideshow(&mut self) -> Task<Message> {
        let went_fullscreen = !self.fullscreen;
        self.slideshow = Some(Slideshow {
            seconds: self.slide_seconds.max(1),
            step: 0,
            went_fullscreen,
        });
        self.info = false;
        let window = if went_fullscreen {
            self.set_fullscreen(true)
        } else {
            Task::none()
        };
        self.chrome = false;
        Task::batch([window, self.next_slide_after_this()])
    }

    fn stop_slideshow(&mut self) -> Task<Message> {
        let Some(slideshow) = self.slideshow.take() else {
            return Task::none();
        };
        self.chrome = true;
        if slideshow.went_fullscreen {
            self.set_fullscreen(false)
        } else {
            Task::none()
        }
    }

    /// Sets the slideshow going on from the item shown: a photo after its
    /// time, a video when it ends.
    fn next_slide_after_this(&mut self) -> Task<Message> {
        let is_video = self.current().is_some_and(|item| item.has(flags::VIDEO));
        let Some(slideshow) = &mut self.slideshow else {
            return Task::none();
        };
        slideshow.step += 1;
        let step = slideshow.step;
        if is_video {
            return Task::none();
        }
        let wait = Duration::from_secs(u64::from(slideshow.seconds));
        Task::perform(smol::Timer::after(wait), move |_| Message::Slide(step))
    }

    /// A video that cannot play shows its failure for a photo's time, then
    /// the slideshow goes on.
    fn slide_on_after_failure(&self) -> Task<Message> {
        let Some(slideshow) = &self.slideshow else {
            return Task::none();
        };
        let step = slideshow.step;
        let wait = Duration::from_secs(u64::from(slideshow.seconds));
        Task::perform(smol::Timer::after(wait), move |_| Message::Slide(step))
    }

    fn show(&mut self, library: &Library, index: usize) -> Task<Message> {
        if let Some(video) = self.video.take() {
            video.close();
        }
        if let Some(live) = self.live.take() {
            live.close();
        }
        self.index = index;
        self.generation = next_generation();
        self.failure = None;
        self.full = None;
        self.full_asked = false;
        self.zoom = Zoom::FIT;
        self.detail_error = None;
        let Some(item) = self.current().copied() else {
            return Task::none();
        };
        if self
            .preview
            .as_ref()
            .is_some_and(|(uuid, _)| *uuid != item.uuid)
        {
            self.preview = None;
        }
        if self
            .detail
            .as_ref()
            .is_some_and(|detail| detail.asset.id != item.id)
        {
            self.detail = None;
        }
        let generation = self.generation;
        let id = item.id;
        let uuid = item.uuid;
        let detail = Task::perform(
            library.run(move |library| {
                library
                    .asset_detail(id)
                    .map(Box::new)
                    .map_err(|e| e.to_string())
            }),
            move |result| Message::Detail(generation, result.unwrap_or_else(|| Err(closed()))),
        );
        let picture = if item.has(flags::VIDEO) {
            Task::perform(
                library.run(move |library| library.original_path(id).map_err(|e| e.to_string())),
                move |result| {
                    Message::VideoFile(generation, result.unwrap_or_else(|| Err(closed())))
                },
            )
        } else {
            thumbnails::ready_to_draw(Task::perform(
                library.run(move |library| {
                    let path = library.preview(id).map_err(|e| e.to_string())?;
                    thumbnails::decode_jpeg(&path)
                        .map(thumbnails::Pixels::handle)
                        .map_err(|e| e.to_string())
                }),
                |result| result.unwrap_or_else(|| Err(closed())),
            ))
            .map(move |result| Message::Preview(generation, uuid, result))
        };
        Task::batch([detail, picture])
    }

    /// The items changed in the library; keep showing the same one.
    pub fn set_items(&mut self, library: &Library, items: Arc<Vec<TimelineItem>>) -> Task<Message> {
        let current = self.current().map(|item| item.id);
        let index = current
            .and_then(|id| items.iter().position(|item| item.id == id))
            .unwrap_or_else(|| self.index.min(items.len().saturating_sub(1)));
        let same = current.is_some_and(|id| items.get(index).is_some_and(|item| item.id == id));
        self.items = items;
        if self.items.is_empty() {
            return Task::none();
        }
        if same {
            self.index = index;
            self.refresh_detail(library)
        } else {
            self.show(library, index)
        }
    }

    /// Loads the details again after a change to the item.
    pub fn refresh_detail(&mut self, library: &Library) -> Task<Message> {
        let Some(id) = self.current().map(|item| item.id) else {
            return Task::none();
        };
        let generation = self.generation;
        Task::perform(
            library.run(move |library| {
                library
                    .asset_detail(id)
                    .map(Box::new)
                    .map_err(|e| e.to_string())
            }),
            move |result| Message::Detail(generation, result.unwrap_or_else(|| Err(closed()))),
        )
    }

    /// Whether the item shown is one of `ids`.
    #[must_use]
    pub fn shows_any(&self, ids: &[AssetId]) -> bool {
        self.current().is_some_and(|item| ids.contains(&item.id))
    }

    pub fn close(&mut self) {
        if let Some(video) = self.video.take() {
            video.close();
        }
        if let Some(live) = self.live.take() {
            live.close();
        }
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action {
        match message {
            Message::Preview(generation, uuid, result) => {
                if generation == self.generation {
                    match result {
                        Ok(handle) => self.preview = Some((uuid, handle)),
                        Err(error) => self.failure = Some(error),
                    }
                }
                Action::None
            }
            Message::Full(generation, uuid, result) => {
                if generation == self.generation {
                    match result {
                        Ok(handle) => self.full = Some((uuid, handle)),
                        Err(error) => tracing::warn!(%error, "could not load the full photo"),
                    }
                }
                Action::None
            }
            Message::Zoom(zoom) => {
                self.zoom = zoom;
                self.load_full(library)
            }
            Message::Detail(generation, result) => {
                if generation == self.generation {
                    match result {
                        Ok(detail) => {
                            // A new item's caption, or a saved one; never over typing.
                            let id = detail.asset.id;
                            if self.caption_of != Some(id) || self.unsaved_caption().is_none() {
                                self.caption = detail.asset.caption.clone().unwrap_or_default();
                                self.caption_of = Some(id);
                            }
                            self.detail = Some(detail);
                        }
                        Err(error) => self.detail_error = Some(error),
                    }
                }
                Action::None
            }
            Message::VideoFile(generation, result) => {
                if generation != self.generation {
                    return Action::None;
                }
                match result {
                    Ok(path) => {
                        let (playback, task) = video::Playback::open(path, self.start_muted);
                        let id = playback.id();
                        self.video = Some(playback);
                        Action::Run(task.map(move |message| Message::Video(id, message)))
                    }
                    Err(error) => {
                        self.failure = Some(error);
                        Action::Run(self.slide_on_after_failure())
                    }
                }
            }
            Message::Video(id, _) if self.video.as_ref().is_none_or(|video| video.id() != id) => {
                Action::None
            }
            Message::Live(id, _) if self.live.as_ref().is_none_or(|live| live.id() != id) => {
                Action::None
            }
            Message::Video(_, message) => {
                let ended = matches!(message, video::Message::Player(player::Event::Ended));
                let failed = matches!(
                    message,
                    video::Message::Opened(Err(_))
                        | video::Message::Player(player::Event::Failed(_))
                );
                if let Some(video) = &mut self.video {
                    video.update(message);
                }
                match &self.slideshow {
                    Some(slideshow) if ended => {
                        Action::Run(Task::done(Message::Slide(slideshow.step)))
                    }
                    Some(_) if failed => Action::Run(self.slide_on_after_failure()),
                    _ => Action::None,
                }
            }
            Message::Previous => self.step(library, -1),
            Message::Next => self.step(library, 1),
            Message::Close => {
                self.close();
                Action::Close
            }
            Message::Escape => {
                if self.slideshow.is_some() {
                    Action::Run(self.stop_slideshow())
                } else if self.fullscreen {
                    Action::Run(self.set_fullscreen(false))
                } else {
                    self.update(library, Message::Close)
                }
            }
            Message::ToggleFullscreen => {
                if self.slideshow.is_some() {
                    let stop = self.stop_slideshow();
                    let window = if self.fullscreen {
                        self.set_fullscreen(false)
                    } else {
                        Task::none()
                    };
                    Action::Run(Task::batch([stop, window]))
                } else {
                    let on = !self.fullscreen;
                    Action::Run(self.set_fullscreen(on))
                }
            }
            Message::ToggleSlideshow => Action::Run(if self.slideshow.is_some() {
                self.stop_slideshow()
            } else {
                self.start_slideshow()
            }),
            Message::Slide(step) => match &self.slideshow {
                Some(slideshow) if slideshow.step == step => {
                    if self.index + 1 < self.items.len() {
                        self.step(library, 1)
                    } else {
                        Action::Run(self.stop_slideshow())
                    }
                }
                _ => Action::None,
            },
            Message::PointerMoved => Action::Run(self.pointer_moved()),
            Message::PlayLive => {
                let Some(item) = self.current().copied().filter(|item| item.has(flags::LIVE))
                else {
                    return Action::None;
                };
                if let Some(live) = self.live.take() {
                    live.close();
                }
                let id = item.id;
                let generation = self.generation;
                Action::Run(Task::perform(
                    library.run(move |library| library.motion_video(id).map_err(|e| e.to_string())),
                    move |result| {
                        Message::LiveFile(generation, result.unwrap_or_else(|| Err(closed())))
                    },
                ))
            }
            Message::LiveFile(generation, result) => {
                if generation != self.generation {
                    return Action::None;
                }
                match result {
                    Ok(Some(path)) => {
                        let (playback, task) = video::Playback::open(path, self.start_muted);
                        let id = playback.id();
                        self.live = Some(playback);
                        Action::Run(task.map(move |message| Message::Live(id, message)))
                    }
                    Ok(None) => Action::None,
                    Err(error) => Action::Error(format!("Could not play the Live Photo: {error}")),
                }
            }
            Message::Live(_, message) => {
                let ended = matches!(
                    message,
                    video::Message::Player(player::Event::Ended | player::Event::Failed(_))
                );
                if ended {
                    // Back to the still photo.
                    if let Some(live) = self.live.take() {
                        live.close();
                    }
                } else if let Some(live) = &mut self.live {
                    live.update(message);
                }
                Action::None
            }
            Message::CheckRest => {
                self.rest_check = false;
                let rested = self.last_motion.elapsed();
                if !self.fullscreen || self.info {
                    Action::None
                } else if rested >= REST {
                    self.chrome = false;
                    Action::None
                } else {
                    self.rest_check = true;
                    Action::Run(Task::perform(smol::Timer::after(REST - rested), |_| {
                        Message::CheckRest
                    }))
                }
            }
            Message::ToggleInfo => {
                self.info = !self.info;
                Action::None
            }
            Message::ToggleFavorite => match self.current() {
                Some(item) if !self.in_trash => {
                    Action::Apply(Change::Favorite(vec![item.id], !item.has(flags::FAVORITE)))
                }
                _ => Action::None,
            },
            Message::RotateLeft => self.rotate(-90),
            Message::RotateRight => self.rotate(90),
            Message::Trash => match self.current() {
                Some(item) if !self.in_trash => Action::Trash(vec![item.id]),
                Some(item) => Action::Forget(vec![item.id]),
                None => Action::None,
            },
            Message::Restore => match self.current() {
                Some(item) if self.in_trash => Action::Apply(Change::Restore(vec![item.id])),
                _ => Action::None,
            },
            Message::Forget => match self.current() {
                Some(item) if self.in_trash => Action::Forget(vec![item.id]),
                _ => Action::None,
            },
            Message::ShowMenu => Action::Menu(self.menu()),
            Message::ChangeDate => match self.current() {
                Some(item) if !self.in_trash => {
                    Action::Dialog(Dialog::Date(Date::new(vec![item.id], item.local_ms)))
                }
                _ => Action::None,
            },
            Message::Export => match self.current() {
                Some(item) => Action::Dialog(Dialog::Export(Export::new(vec![item.id]))),
                None => Action::None,
            },
            Message::Copy => match self.current() {
                Some(item) => Action::Copy(item.id),
                None => Action::None,
            },
            Message::File(how) => match self.current() {
                Some(item) => Action::File(item.id, how),
                None => Action::None,
            },
            Message::Caption(text) => {
                self.caption = text;
                Action::None
            }
            Message::SaveCaption => self.unsaved_caption().map_or(Action::None, Action::Apply),
            Message::Rate(rating) => match self.current() {
                Some(item) if !self.in_trash => {
                    Action::Apply(Change::Rating(vec![item.id], rating))
                }
                _ => Action::None,
            },
            Message::AddTag => match self.current() {
                Some(item) if !self.in_trash => Action::Dialog(Dialog::add_tag(vec![item.id])),
                _ => Action::None,
            },
            Message::SearchTag(name) => {
                self.close();
                Action::Search(crate::pages::tags::query(&name))
            }
            Message::ConfirmTag(tag) => match self.current() {
                Some(item) if !self.in_trash => {
                    Action::Apply(Change::ConfirmTag(vec![item.id], tag))
                }
                _ => Action::None,
            },
            Message::RemoveTag(tag) => match self.current() {
                Some(item) if !self.in_trash => {
                    Action::Apply(Change::RemoveTag(vec![item.id], tag))
                }
                _ => Action::None,
            },
            Message::RevealFile(index) => {
                let Some(file) = self
                    .detail
                    .as_ref()
                    .and_then(|detail| detail.files.get(index))
                else {
                    return Action::None;
                };
                Action::Run(Task::perform(
                    crate::system::reveal(file.path()),
                    Message::Revealed,
                ))
            }
            Message::Revealed(Ok(())) | Message::CaptionSaved(Ok(())) => Action::None,
            Message::CaptionSaved(Err(error)) => {
                Action::Error(format!("Could not save the caption: {error}"))
            }
            Message::Revealed(Err(error)) => {
                Action::Error(format!("{}: {error}", FileUse::Reveal.failure()))
            }
        }
    }

    fn menu(&self) -> Menu<Message> {
        let keys = |shortcut| shortcuts::keys_of(shortcut).unwrap_or_default();
        if self.in_trash {
            return Menu::top_right(vec![
                Entry::new(icons::RESTORE, "Restore", Message::Restore),
                Entry::new(icons::INFO, "Information", Message::ToggleInfo).detail("I"),
                Entry::new(icons::TRASH, "Remove From Library…", Message::Forget).destructive(),
            ]);
        }
        let mut entries = Vec::new();
        if self.current().is_some_and(|item| !item.has(flags::VIDEO)) {
            entries.push(
                Entry::new(icons::ROTATE, "Rotate Clockwise", Message::RotateRight)
                    .detail(keys(Shortcut::RotateRight)),
            );
            entries.push(
                Entry::new(
                    icons::RESTORE,
                    "Rotate Counterclockwise",
                    Message::RotateLeft,
                )
                .detail(keys(Shortcut::RotateLeft)),
            );
        }
        entries.push(
            Entry::new(icons::CALENDAR, "Change Date…", Message::ChangeDate)
                .detail(keys(Shortcut::ChangeDate)),
        );
        entries.push(Entry::new(icons::INFO, "Information", Message::ToggleInfo).detail("I"));
        Menu::top_right(vec![
            Entry::new(icons::PLAY, "Slideshow", Message::ToggleSlideshow)
                .detail(keys(Shortcut::Slideshow)),
        ])
        .group(entries)
        .group(vec![
            Entry::new(icons::EXPORT, "Export…", Message::Export).detail(keys(Shortcut::Export)),
            Entry::new(icons::COPY, "Copy", Message::Copy).detail(keys(Shortcut::Copy)),
            Entry::new(
                icons::FOLDER,
                "Show in Files",
                Message::File(FileUse::Reveal),
            ),
            Entry::new(
                icons::OPEN_EXTERNAL,
                "Open in Default App",
                Message::File(FileUse::Open),
            ),
        ])
        .group(vec![
            Entry::new(icons::TRASH, "Move to Trash", Message::Trash)
                .destructive()
                .detail("Delete"),
        ])
    }

    /// The size of the photo shown, in pixels, before the reader turned it.
    fn natural_size(&self, item: &TimelineItem) -> Option<Size> {
        let detail = self.detail.as_ref().filter(|d| d.asset.id == item.id)?;
        let (width, height) = detail.asset.display_size()?;
        let (width, height) = if item.quarter_turns % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        };
        #[allow(clippy::cast_precision_loss)]
        Some(Size::new(width as f32, height as f32))
    }

    /// Loads the photo at full resolution the first time it is zoomed into,
    /// when it is larger than its preview.
    fn load_full(&mut self, library: &Library) -> Action {
        let Some(item) = self.current().copied() else {
            return Action::None;
        };
        let larger = self.natural_size(&item).is_some_and(|size| {
            #[allow(clippy::cast_precision_loss)]
            let preview = PREVIEW_LONG_SIDE as f32;
            size.width.max(size.height) > preview
        });
        if self.full_asked || !self.zoom.is_closer() || !larger || item.has(flags::VIDEO) {
            return Action::None;
        }
        self.full_asked = true;
        let (generation, id, uuid) = (self.generation, item.id, item.uuid);
        Action::Run(
            thumbnails::ready_to_draw(Task::perform(
                library.run(move |library| {
                    library
                        .full_image(id)
                        .map(|(width, height, pixels)| {
                            image::Handle::from_rgba(width, height, pixels)
                        })
                        .map_err(|e| e.to_string())
                }),
                |result| result.unwrap_or_else(|| Err(closed())),
            ))
            .map(move |result| Message::Full(generation, uuid, result)),
        )
    }

    fn rotate(&self, degrees: i32) -> Action {
        match self.current() {
            Some(item) if !item.has(flags::VIDEO) && !self.in_trash => {
                Action::Apply(Change::Rotate(vec![item.id], degrees))
            }
            _ => Action::None,
        }
    }

    fn step(&mut self, library: &Library, by: isize) -> Action {
        let Some(index) = self
            .index
            .checked_add_signed(by)
            .filter(|i| *i < self.items.len())
        else {
            return Action::None;
        };
        // A caption typed but not yet saved goes with the item it was for.
        let save = match self.unsaved_caption() {
            Some(Change::Caption(id, caption)) => Task::perform(
                library.run(move |library| {
                    library
                        .set_caption(id, caption.as_deref())
                        .map_err(|e| e.to_string())
                }),
                |result| Message::CaptionSaved(result.unwrap_or_else(|| Err(closed()))),
            ),
            _ => Task::none(),
        };
        let shown = self.show(library, index);
        Action::Run(Task::batch([save, shown, self.next_slide_after_this()]))
    }

    /// The caption typed for the item shown, if it differs from the saved one.
    #[must_use]
    pub fn unsaved_caption(&self) -> Option<Change> {
        let id = self.caption_of?;
        let detail = self.detail.as_ref().filter(|d| d.asset.id == id)?;
        let typed = self.caption.trim();
        let saved = detail.asset.caption.as_deref().unwrap_or_default().trim();
        (typed != saved).then(|| Change::Caption(id, (!typed.is_empty()).then(|| typed.to_owned())))
    }

    /// A key no widget used. `window` is the size of the window the viewer
    /// fills.
    pub fn key(&mut self, library: &Library, event: &keyboard::Event, window: Size) -> Action {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
            return Action::None;
        };
        let Some(shortcut) = shortcuts::find(Scope::Viewer, key, *modifiers) else {
            return Action::None;
        };
        if let Some(item) = self.current().copied()
            && !item.has(flags::VIDEO)
        {
            // The picture's share of the window, as `view` lays it out.
            let shown = match (self.info, window.width >= info::BESIDE_FROM) {
                (false, _) => window,
                (true, true) => Size::new(window.width - info::WIDTH, window.height),
                (true, false) => Size::new(window.width, window.height * 2.0 / 5.0),
            };
            let bounds = iced::Rectangle::new(iced::Point::ORIGIN, shown);
            let natural = self.natural_size(&item).unwrap_or(Size::new(1.0, 1.0));
            if let Some(zoom) =
                picture::zoom_key(self.zoom, shortcut, bounds, natural, item.quarter_turns)
            {
                return self.update(library, Message::Zoom(zoom));
            }
        }
        let message = match shortcut {
            Shortcut::Previous => Message::Previous,
            Shortcut::Next => Message::Next,
            Shortcut::Close => Message::Escape,
            Shortcut::Fullscreen => Message::ToggleFullscreen,
            Shortcut::Slideshow => Message::ToggleSlideshow,
            Shortcut::Trash => Message::Trash,
            Shortcut::Info => Message::ToggleInfo,
            Shortcut::Favorite => Message::ToggleFavorite,
            Shortcut::RotateRight => Message::RotateRight,
            Shortcut::RotateLeft => Message::RotateLeft,
            Shortcut::AddTag => Message::AddTag,
            Shortcut::Rate(stars) => Message::Rate(stars),
            Shortcut::ChangeDate => Message::ChangeDate,
            Shortcut::Export => Message::Export,
            Shortcut::Copy => Message::Copy,
            Shortcut::PlayPause => {
                if let Some(video) = &mut self.video {
                    video.toggle();
                    return Action::None;
                }
                Message::PlayLive
            }
            _ => return Action::None,
        };
        self.update(library, message)
    }

    /// The viewer in a window `window_width` wide.
    pub fn view<'a>(
        &'a self,
        thumbnails: &'a Thumbnails,
        window_width: f32,
    ) -> Element<'a, Message> {
        let Some(item) = self.current() else {
            return center(text("Nothing to show").color(theme::ON_PHOTO.scale_alpha(0.7)))
                .style(theme::stage)
                .into();
        };
        // The thumbnail fills the screen until the preview arrives, so it is
        // wanted whole; the neighbours too, for stepping.
        let neighbours = self.index.saturating_sub(1)..(self.index + 2).min(self.items.len());
        thumbnails.want(
            std::iter::once(self.index)
                .chain(neighbours)
                .filter_map(|index| self.items.get(index))
                .map(|item| (item.id, item.uuid, thumbnails::WHOLE)),
        );
        let turns = if item.has(flags::VIDEO) {
            0
        } else {
            item.quarter_turns % 4
        };
        let natural = self.natural_size(item);
        let picture = |handle: &'a image::Handle| -> Element<'a, Message> {
            Picture::new(handle, natural, turns, self.zoom, Message::Zoom).into()
        };
        let video_frame = self
            .live
            .as_ref()
            .or(self.video.as_ref())
            .and_then(video::Playback::shown);
        let of_item = |shown: &'a Option<(AssetUuid, iced_runtime::image::Allocation)>| {
            shown
                .as_ref()
                .filter(|(uuid, _)| *uuid == item.uuid)
                .map(|(_, allocation)| allocation.handle())
        };
        let preview = of_item(&self.full).or_else(|| of_item(&self.preview));
        let failure = self
            .failure
            .as_deref()
            .or_else(|| self.video.as_ref().and_then(video::Playback::error));
        let content: Element<'a, Message> = if let Some(frame) = video_frame {
            iced::widget::shader(frame.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if let Some(handle) = preview {
            picture(handle)
        } else if let Some(error) = failure {
            center(
                column![
                    icons::WARNING.colored(40.0, theme::ON_PHOTO),
                    text(if item.has(flags::VIDEO) {
                        "This video can’t be shown"
                    } else {
                        "This photo can’t be shown"
                    })
                    .size(size::LEAD)
                    .font(theme::SEMIBOLD)
                    .color(theme::ON_PHOTO),
                    text(error)
                        .size(size::SMALL)
                        .color(theme::ON_PHOTO)
                        .align_x(text::Alignment::Center),
                ]
                .spacing(space::S)
                .align_x(Alignment::Center)
                .max_width(420),
            )
            .into()
        } else if let Some(handle) = thumbnails.get(item.uuid) {
            picture(handle)
        } else {
            Space::new().width(Length::Fill).height(Length::Fill).into()
        };

        let stage = container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::stage);
        if !self.chrome {
            // Nothing over the photo, not even the pointer, until it moves.
            return mouse_area(stage)
                .interaction(mouse::Interaction::Hidden)
                .into();
        }
        let beside = window_width >= info::BESIDE_FROM;
        // With the details below it, the picture has half the height: the
        // controls hug its edges.
        let short = self.info && !beside;
        let mut layers = stack![stage, self.top_bar(item, !beside)];
        if item.has(flags::LIVE) && !item.has(flags::VIDEO) {
            layers = layers.push(
                container(
                    button(
                        row![
                            icons::LIVE.colored(16.0, theme::ON_PHOTO),
                            text("LIVE")
                                .size(size::CAPTION)
                                .font(theme::SEMIBOLD)
                                .color(theme::ON_PHOTO),
                        ]
                        .spacing(space::XS)
                        .align_y(Alignment::Center),
                    )
                    .padding(Padding::from([5, 12]))
                    .style(theme::over_photo)
                    .on_press_maybe(self.live.is_none().then_some(Message::PlayLive)),
                )
                .padding(Padding {
                    top: widgets::HEADER_HEIGHT + space::M,
                    ..Padding::new(space::L)
                }),
            );
        }
        if self.index > 0 {
            layers = layers.push(
                container(widgets::photo_button(
                    icons::BACK,
                    "Previous",
                    Message::Previous,
                ))
                .height(Length::Fill)
                .center_y(Length::Fill)
                .padding(space::L),
            );
        }
        if self.index + 1 < self.items.len() {
            layers = layers.push(
                container(widgets::photo_button(icons::FORWARD, "Next", Message::Next))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center_y(Length::Fill)
                    .align_right(Length::Fill)
                    .padding(space::L),
            );
        }
        if let Some(video) = &self.video {
            layers = layers.push(
                container(
                    container(video.controls().map({
                        let id = video.id();
                        move |message| Message::Video(id, message)
                    }))
                    .padding(Padding::from([space::S, space::L]))
                    .max_width(900)
                    .style(theme::over_photo_band),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .align_bottom(Length::Fill)
                .center_x(Length::Fill)
                .padding(if short { space::S } else { space::XL }),
            );
        }
        if !self.info {
            return layers.into();
        }
        let panel = info::view(
            self.detail.as_deref(),
            self.detail_error.as_deref(),
            item.rating,
            &self.caption,
            !self.in_trash,
            if beside {
                Length::Fixed(info::WIDTH)
            } else {
                Length::Fill
            },
        );
        if beside {
            row![layers, panel].into()
        } else {
            column![
                container(layers).height(Length::FillPortion(1)),
                container(panel).height(Length::FillPortion(1)),
            ]
            .into()
        }
    }

    /// The bar over the picture; `compact` in a narrow window.
    fn top_bar(&self, item: &TimelineItem, compact: bool) -> Element<'_, Message> {
        let (title, detail) = match item.local_ms {
            Some(ms) => {
                let mut detail = format::time(ms);
                if let Some(place) = self.detail.as_ref().and_then(|d| d.asset.place.as_ref())
                    && !place.city.is_empty()
                {
                    detail.push_str(" · ");
                    detail.push_str(&place.city);
                }
                let date = if compact {
                    format::short_date(ms)
                } else {
                    format::long_date(ms)
                };
                (date, detail)
            }
            None => (
                "Unknown date".to_owned(),
                format!("{} of {}", self.index + 1, self.items.len()),
            ),
        };
        let favorite = item.has(flags::FAVORITE);
        container(
            row![
                widgets::photo_button(icons::CLOSE, "Back to the photos", Message::Close),
                column![
                    text(title)
                        .size(size::LEAD)
                        .font(theme::SEMIBOLD)
                        .color(theme::ON_PHOTO),
                    text(detail).size(size::SMALL).color(theme::ON_PHOTO),
                ]
                .spacing(2)
                .width(Length::Fill),
                if self.in_trash {
                    widgets::photo_button(icons::RESTORE, "Restore", Message::Restore)
                } else {
                    widgets::photo_button(
                        if favorite {
                            icons::HEART_FILLED
                        } else {
                            icons::HEART
                        },
                        if favorite {
                            "Remove From Favorites"
                        } else {
                            "Add to Favorites"
                        },
                        Message::ToggleFavorite,
                    )
                },
                widgets::photo_button(icons::INFO, "Information", Message::ToggleInfo),
                if self.slideshow.is_some() {
                    widgets::photo_button(icons::PAUSE, "Stop Slideshow", Message::ToggleSlideshow)
                } else if self.fullscreen {
                    widgets::photo_button(
                        icons::FULLSCREEN_EXIT,
                        "Leave Fullscreen",
                        Message::ToggleFullscreen,
                    )
                } else {
                    widgets::photo_button(
                        icons::FULLSCREEN,
                        "Fullscreen",
                        Message::ToggleFullscreen,
                    )
                },
                widgets::photo_button(icons::MORE, "More", Message::ShowMenu),
            ]
            .spacing(space::M)
            .align_y(Alignment::Center),
        )
        .padding(Padding::new(space::L).bottom(space::XXL))
        .width(Length::Fill)
        .style(theme::over_photo_top)
        .into()
    }
}

fn closed() -> String {
    "the library closed".to_owned()
}

/// Puts the window in fullscreen or back.
pub fn window_mode<T: Send + 'static>(fullscreen: bool) -> Task<T> {
    let mode = if fullscreen {
        window::Mode::Fullscreen
    } else {
        window::Mode::Windowed
    };
    window::oldest().and_then(move |id| window::set_mode(id, mode))
}
