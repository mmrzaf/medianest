//! Preferences: how MediaNest looks and behaves on this computer, and how
//! the open library is looked after.

use iced::widget::{Space, button, column, row, text, toggler};
use iced::{Alignment, Element, Length, Task};
use medianest_service::{Library, Settings, VisionStatus};

use super::{Action, Context};
use crate::config::{Appearance, Setting};
use crate::dialogs::{Dialog, recognition};
use crate::format;
use crate::icons;
use crate::model;
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind};

const MAX_WIDTH: f32 = 760.0;

/// A number a stepper can show, with its bounds and step.
#[derive(Clone, Copy, Debug)]
struct Range {
    min: u64,
    max: u64,
    step: u64,
}

const SLIDESHOW: Range = Range {
    min: 2,
    max: 30,
    step: 1,
};
const VERIFY_DAYS: Range = Range {
    min: 0,
    max: 365,
    step: 5,
};
const BACKUP_HOURS: Range = Range {
    min: 0,
    max: 168,
    step: 6,
};
const BACKUPS_KEPT: Range = Range {
    min: 1,
    max: 60,
    step: 1,
};
const PREVIEW_MB: Range = Range {
    min: 256,
    max: 16_384,
    step: 256,
};

impl Range {
    fn up(self, value: u64) -> u64 {
        (value + self.step).min(self.max)
    }

    fn down(self, value: u64) -> u64 {
        value.saturating_sub(self.step).max(self.min)
    }
}

#[derive(Debug, Default)]
pub struct Preferences {
    /// The open library's own settings.
    settings: Option<Settings>,
    vision: Option<Result<VisionStatus, String>>,
    generation: u64,
}

/// A setting kept in the library, so it goes wherever the library goes.
#[derive(Clone, Copy, Debug)]
pub enum LibrarySetting {
    WatchFolders(bool),
    BackgroundHashing(bool),
    Understand(bool),
    VerifyEveryDays(u64),
    BackupEveryHours(u64),
    KeepBackups(u64),
    PreviewCacheMb(u64),
}

#[derive(Clone, Debug)]
pub enum Message {
    Loaded(u64, Box<Settings>, Result<VisionStatus, String>),
    Set(Setting),
    Library(LibrarySetting),
    DownloadModel,
    SuggestTags,
    Suggested(Result<usize, String>),
    RebuildThumbnails,
    Back,
}

impl Preferences {
    pub fn reload(&mut self, library: &Library) -> Task<Message> {
        self.generation += 1;
        let generation = self.generation;
        let settings = Box::new(library.settings());
        Task::perform(
            library.run(|library| library.vision_status().map_err(|error| error.to_string())),
            move |vision| {
                Message::Loaded(
                    generation,
                    settings.clone(),
                    vision.unwrap_or_else(|| Err("the library closed".to_owned())),
                )
            },
        )
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Loaded(generation, settings, vision) => {
                if generation == self.generation {
                    self.settings = Some(*settings);
                    self.vision = Some(vision);
                }
                Action::None
            }
            Message::Set(setting) => Action::Configure(setting),
            Message::Library(change) => {
                let Some(settings) = &mut self.settings else {
                    return Action::None;
                };
                apply(settings, change);
                let settings = settings.clone();
                Action::Run(
                    Task::perform(
                        library.run(move |library| library.set_settings(settings)),
                        |_| (),
                    )
                    .discard(),
                )
            }
            Message::DownloadModel => {
                Action::Dialog(Dialog::DownloadModel(recognition::Download::default()))
            }
            Message::SuggestTags => Action::Run(Task::perform(
                library.run(|library| {
                    library
                        .add_suggested_tags()
                        .map_err(|error| error.to_string())
                }),
                |result| {
                    Message::Suggested(
                        result.unwrap_or_else(|| Err("the library closed".to_owned())),
                    )
                },
            )),
            Message::Suggested(Ok(0)) => {
                Action::Note("MediaNest looks for every suggested tag already".to_owned())
            }
            Message::Suggested(Ok(added)) => Action::Note(format!(
                "MediaNest now looks for {} more",
                format::count(added as u64, "tag", "tags")
            )),
            Message::Suggested(Err(error)) => Action::Error(error),
            Message::RebuildThumbnails => Action::Dialog(Dialog::RebuildThumbnails),
            Message::Back => Action::Back,
        }
    }

    pub fn view<'a>(&'a self, context: Context<'a>) -> Element<'a, Message> {
        let config = context.config;
        let header =
            widgets::back_header("Preferences".to_owned(), None, Message::Back, Space::new());
        let mut page = column![
            widgets::group(
                Some("Appearance"),
                None,
                vec![widgets::setting(
                    "Style",
                    None,
                    appearance(config.appearance)
                )],
            ),
            widgets::group(
                Some("Photos and Videos"),
                None,
                vec![
                    switch(
                        "Square Tiles",
                        Some("Crop photos to squares in the grid"),
                        config.square_tiles,
                        |on| Message::Set(Setting::SquareTiles(on)),
                    ),
                    switch(
                        "Start Videos Muted",
                        Some("Unmute while one plays"),
                        config.start_muted,
                        |on| Message::Set(Setting::StartMuted(on)),
                    ),
                    widgets::setting(
                        "Slideshow",
                        Some("Seconds for each photo"),
                        stepper(u64::from(config.slideshow_seconds), SLIDESHOW, |seconds| {
                            Message::Set(Setting::SlideshowSeconds(
                                u32::try_from(seconds).unwrap_or(u32::MAX),
                            ))
                        }),
                    ),
                ],
            ),
            widgets::group(
                Some("This Computer"),
                None,
                vec![
                    switch(
                        "Open the Last Library",
                        Some("Skip the welcome screen when MediaNest starts"),
                        config.open_last,
                        |on| Message::Set(Setting::OpenLast(on)),
                    ),
                    switch(
                        "Online Maps",
                        Some(
                            "Places shows maps from OpenStreetMap. Only the map pieces on screen \
                             are asked for; nothing about your photos is sent."
                        ),
                        config.online_maps,
                        |on| Message::Set(Setting::OnlineMaps(on)),
                    ),
                ],
            ),
        ]
        .spacing(space::XL);
        if let Some(settings) = &self.settings {
            page = page.push(library_groups(settings, self.vision.as_ref()));
        }
        column![header, widgets::page_scroll(page, MAX_WIDTH)].into()
    }
}

fn apply(settings: &mut Settings, change: LibrarySetting) {
    match change {
        LibrarySetting::WatchFolders(on) => settings.watch_folders = on,
        LibrarySetting::BackgroundHashing(on) => settings.background_hashing = on,
        LibrarySetting::Understand(on) => settings.understand_library = on,
        LibrarySetting::VerifyEveryDays(days) => {
            settings.verify_every_days = u32::try_from(days).unwrap_or(u32::MAX);
        }
        LibrarySetting::BackupEveryHours(hours) => {
            settings.backup_every_hours = u32::try_from(hours).unwrap_or(u32::MAX);
        }
        LibrarySetting::KeepBackups(count) => {
            settings.keep_backups = usize::try_from(count).unwrap_or(usize::MAX);
        }
        LibrarySetting::PreviewCacheMb(megabytes) => settings.preview_cache_mb = megabytes,
    }
}

/// The groups of settings kept in the library.
fn library_groups<'a>(
    settings: &Settings,
    vision: Option<&'a Result<VisionStatus, String>>,
) -> Element<'a, Message> {
    let library = |change| Message::Library(change);
    let model_row = match vision {
        Some(Ok(status)) => match &status.model {
            Some(name) => widgets::setting(
                "Recognition Model",
                None,
                widgets::muted(format!(
                    "{name} · looked at {} of {}",
                    format::number(status.seen),
                    format::number(status.pictures)
                )),
            ),
            None => widgets::setting(
                "Recognition Model",
                None,
                widgets::text_button(
                    Some(icons::DOWNLOAD),
                    format!("Download {}", model::SIZE),
                    Some(Message::DownloadModel),
                    Kind::Secondary,
                ),
            ),
        },
        Some(Err(error)) => {
            widgets::setting("Recognition Model", None, widgets::danger(error.as_str()))
        }
        None => widgets::setting("Recognition Model", None, Space::new()),
    };
    let has_model = matches!(vision, Some(Ok(status)) if status.model.is_some());
    column![
        widgets::group(
            Some("This Library"),
            Some("Kept in the library, so they go with it to any computer."),
            vec![
                switch(
                    "Moments and Trips",
                    Some("Group photos by when and where they were taken, on this computer"),
                    settings.understand_library,
                    move |on| library(LibrarySetting::Understand(on)),
                ),
                switch(
                    "Watch Linked Folders",
                    Some("Notice new, changed and removed files right away"),
                    settings.watch_folders,
                    move |on| library(LibrarySetting::WatchFolders(on)),
                ),
                switch(
                    "Check New Files in the Background",
                    Some("Find duplicates and prepare files to be verified"),
                    settings.background_hashing,
                    move |on| library(LibrarySetting::BackgroundHashing(on)),
                ),
            ],
        ),
        widgets::group(
            Some("Recognition"),
            Some("Tags photos by what they show, such as dog, beach or document."),
            vec![
                model_row,
                widgets::setting(
                    "Suggested Tags",
                    Some("Look for common things, such as food, snow or receipts"),
                    widgets::text_button(
                        None,
                        "Add",
                        has_model.then_some(Message::SuggestTags),
                        Kind::Secondary,
                    ),
                ),
            ],
        ),
        widgets::group(
            Some("Safety"),
            None,
            vec![
                widgets::setting(
                    "Verify Files",
                    Some("Days between reading every file again"),
                    stepper(
                        u64::from(settings.verify_every_days),
                        VERIFY_DAYS,
                        move |days| { library(LibrarySetting::VerifyEveryDays(days)) }
                    ),
                ),
                widgets::setting(
                    "Back Up the Catalog",
                    Some("Hours between backups"),
                    stepper(
                        u64::from(settings.backup_every_hours),
                        BACKUP_HOURS,
                        move |hours| library(LibrarySetting::BackupEveryHours(hours)),
                    ),
                ),
                widgets::setting(
                    "Backups to Keep",
                    None,
                    stepper(settings.keep_backups as u64, BACKUPS_KEPT, move |count| {
                        library(LibrarySetting::KeepBackups(count))
                    }),
                ),
            ],
        ),
        widgets::group(
            Some("Storage"),
            None,
            vec![
                widgets::setting(
                    "Preview Cache",
                    Some("Megabytes of large previews kept for the viewer"),
                    stepper(settings.preview_cache_mb, PREVIEW_MB, move |megabytes| {
                        library(LibrarySetting::PreviewCacheMb(megabytes))
                    }),
                ),
                widgets::setting(
                    "Thumbnails",
                    Some("Make every thumbnail again"),
                    widgets::text_button(
                        None,
                        "Rebuild…",
                        Some(Message::RebuildThumbnails),
                        Kind::Secondary,
                    ),
                ),
            ],
        ),
    ]
    .spacing(space::XL)
    .into()
}

/// A setting that is on or off.
fn switch<'a>(
    title: &'a str,
    description: Option<&'a str>,
    on: bool,
    message: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    widgets::setting(
        title,
        description,
        toggler(on).on_toggle(message).size(22).style(theme::switch),
    )
}

/// System, Light or Dark, side by side.
fn appearance<'a>(current: Appearance) -> Element<'a, Message> {
    let choice = |label: &'a str, appearance: Appearance| {
        button(text(label).size(size::BODY))
            .padding([6, 14])
            .style(theme::chip(current == appearance))
            .on_press(Message::Set(Setting::Appearance(appearance)))
    };
    row![
        choice("System", Appearance::System),
        choice("Light", Appearance::Light),
        choice("Dark", Appearance::Dark),
    ]
    .spacing(space::XS)
    .into()
}

/// A number with buttons to lower and raise it within `range`.
fn stepper<'a>(
    value: u64,
    range: Range,
    message: impl Fn(u64) -> Message + 'a,
) -> Element<'a, Message> {
    let lower = (value > range.min).then(|| message(range.down(value)));
    let raise = (value < range.max).then(|| message(range.up(value)));
    row![
        widgets::icon_button(icons::REMOVE, "Less", lower),
        text(if value == 0 {
            "Off".to_owned()
        } else {
            format::number(value)
        })
        .size(size::BODY)
        .font(theme::MEDIUM)
        .width(Length::Fixed(52.0))
        .align_x(Alignment::Center),
        widgets::icon_button(icons::ADD, "More", raise),
    ]
    .align_y(Alignment::Center)
    .into()
}
