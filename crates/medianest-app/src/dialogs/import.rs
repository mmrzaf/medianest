//! Importing: choose a card, phone or folder, see what would happen, then
//! copy, move or keep the photos in place. Nothing is copied before the
//! reader confirms, and originals are never changed.

use std::path::{Path, PathBuf};

use iced::widget::{Space, button, column, container, progress_bar, row, scrollable, text};
use iced::{Alignment, Element, Length, Padding, Task};
use medianest_service::core::Format;
use medianest_service::vault::{Control, ImportMode};
use medianest_service::{ImportOptions, ImportPlan, Library, SpaceCheck};

use super::Action;
use crate::format::{self, count};
use crate::icons::{self, Icon};
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind};

/// The dialog's width.
pub const WIDTH: f32 = 560.0;
/// The tallest the month chart grows.
const CHART_HEIGHT: f32 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Copy,
    Move,
    /// Add the folder as a linked source instead of importing.
    Link,
}

/// A camera card or phone with photos on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    name: String,
    path: PathBuf,
}

#[derive(Debug)]
enum Step {
    Choose,
    Looking { done: u64, total: u64 },
    Ready(Box<Ready>),
}

#[derive(Debug)]
struct Ready {
    plan: ImportPlan,
    mode: Mode,
    copy_space: Option<SpaceCheck>,
    move_space: Option<SpaceCheck>,
    /// One folder was chosen, so it can also be kept in place.
    folder: Option<PathBuf>,
}

#[derive(Debug)]
pub struct Import {
    step: Step,
    devices: Vec<Device>,
    /// Stops the look at the files when the dialog closes.
    control: Option<Control>,
    generation: u64,
    error: Option<String>,
    /// The one folder chosen, which can also be kept in place.
    folder: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub enum Message {
    ChooseFolders,
    ChooseFiles,
    /// What the file chooser returned; empty when it was cancelled.
    Chosen(Vec<PathBuf>),
    Progress(u64, u64, u64),
    /// The plan, or why there is none; `None` when stopped.
    Planned(u64, Result<ImportPlan, Option<String>>),
    Stop,
    Mode(Mode),
    Start,
    Again,
    FolderAdded(Result<(), String>),
    Close,
}

impl Import {
    #[must_use]
    pub fn new() -> Self {
        Self {
            step: Step::Choose,
            devices: devices(),
            control: None,
            generation: 0,
            error: None,
            folder: None,
        }
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::ChooseFolders => Action::Run(Task::perform(
                rfd::AsyncFileDialog::new()
                    .set_title("Import Folders")
                    .pick_folders(),
                |chosen| Message::Chosen(paths_of(chosen)),
            )),
            Message::ChooseFiles => Action::Run(Task::perform(
                rfd::AsyncFileDialog::new()
                    .set_title("Import Photos and Videos")
                    .add_filter("Photos and videos", Format::EXTENSIONS)
                    .pick_files(),
                |chosen| Message::Chosen(paths_of(chosen)),
            )),
            Message::Chosen(paths) if paths.is_empty() => Action::Stay,
            Message::Chosen(paths) => Action::Run(self.plan(library, paths)),
            Message::Progress(generation, done, total) => {
                if generation == self.generation
                    && let Step::Looking { done: d, total: t } = &mut self.step
                {
                    (*d, *t) = (done, total);
                }
                Action::Stay
            }
            Message::Planned(generation, result) => {
                if generation != self.generation {
                    return Action::Stay;
                }
                self.control = None;
                match result {
                    Ok(plan) => {
                        // Free space is advisory: if it cannot be measured,
                        // the import is not held back.
                        let copy_space = library.space_check(&plan, ImportMode::Copy).ok();
                        let move_space = library.space_check(&plan, ImportMode::Move).ok();
                        let folder = self.folder.clone();
                        self.step = Step::Ready(Box::new(Ready {
                            mode: Mode::Copy,
                            plan,
                            copy_space,
                            move_space,
                            folder,
                        }));
                    }
                    Err(error) => {
                        self.step = Step::Choose;
                        self.error = error;
                    }
                }
                Action::Stay
            }
            Message::Stop => {
                self.stop();
                self.step = Step::Choose;
                Action::Stay
            }
            Message::Mode(mode) => {
                if let Step::Ready(ready) = &mut self.step {
                    ready.mode = mode;
                }
                Action::Stay
            }
            Message::Again => {
                self.step = Step::Choose;
                Action::Stay
            }
            Message::Start => self.start(library),
            Message::Close => Action::Close,
            Message::FolderAdded(Ok(())) => {
                Action::Done("Folder added. Its photos appear as MediaNest finds them.".to_owned())
            }
            Message::FolderAdded(Err(error)) => {
                self.step = Step::Choose;
                self.error = Some(format!("Could not add the folder: {error}"));
                Action::Stay
            }
        }
    }

    fn stop(&mut self) {
        if let Some(control) = self.control.take() {
            control.cancel();
        }
        self.generation += 1;
    }

    /// Looks at `paths` and describes what importing them would do.
    fn plan(&mut self, library: &Library, paths: Vec<PathBuf>) -> Task<Message> {
        self.stop();
        self.error = None;
        self.folder = match paths.as_slice() {
            [one] if one.is_dir() => Some(one.clone()),
            _ => None,
        };
        self.step = Step::Looking { done: 0, total: 0 };
        let generation = self.generation;
        let control = Control::new();
        self.control = Some(control.clone());
        let (sender, receiver) = async_channel::bounded::<(u64, u64)>(1);
        let progress = Task::run(receiver, move |(done, total)| {
            Message::Progress(generation, done, total)
        });
        let plan = Task::perform(
            library.run(move |library| {
                library
                    .plan_import(&paths, &control, &move |done, total| {
                        // A busy channel only drops a step of the count.
                        let _ = sender.try_send((done, total));
                    })
                    .map_err(|error| (!error.is_cancelled()).then(|| error.to_string()))
            }),
            move |result| {
                Message::Planned(
                    generation,
                    result.unwrap_or_else(|| Err(Some("the library closed".to_owned()))),
                )
            },
        );
        Task::batch([progress, plan])
    }

    fn start(&mut self, library: &Library) -> Action<Message> {
        let Step::Ready(ready) = std::mem::replace(&mut self.step, Step::Choose) else {
            return Action::Stay;
        };
        let Ready {
            plan, mode, folder, ..
        } = *ready;
        let mode = match mode {
            Mode::Copy => ImportMode::Copy,
            Mode::Move => ImportMode::Move,
            Mode::Link => {
                let Some(folder) = folder else {
                    return Action::Stay;
                };
                self.step = Step::Looking { done: 0, total: 0 };
                return Action::Run(Task::perform(
                    library.run(move |library| {
                        library
                            .add_folder(&folder)
                            .map(|_| ())
                            .map_err(|error| error.to_string())
                    }),
                    |result| {
                        Message::FolderAdded(
                            result.unwrap_or_else(|| Err("the library closed".to_owned())),
                        )
                    },
                ));
            }
        };
        library.import(plan, ImportOptions { mode });
        Action::Done("Import started. You can keep working while it runs.".to_owned())
    }

    pub fn view(&self) -> Element<'_, Message> {
        let cancel =
            || widgets::text_button(None, "Cancel", Some(Message::Close), Kind::Secondary).into();
        match &self.step {
            Step::Choose => {
                let mut body = column![widgets::muted(
                    "MediaNest first looks at what you choose and shows what would happen. \
                     Nothing is copied until you confirm, and originals are never changed."
                )]
                .spacing(space::M);
                if let Some(error) = &self.error {
                    body = body.push(widgets::danger(error.as_str()));
                }
                if !self.devices.is_empty() {
                    let mut list =
                        column![widgets::heading("Cameras, Phones and Cards", size::BODY)]
                            .spacing(space::XS);
                    for device in &self.devices {
                        list = list.push(choice(
                            icons::PHOTO,
                            &device.name,
                            Some(device.path.display().to_string()),
                            Message::Chosen(vec![device.path.clone()]),
                        ));
                    }
                    body = body.push(list);
                }
                body = body.push(
                    column![
                        choice(
                            icons::FOLDER,
                            "Choose Folders…",
                            Some("Everything inside them, subfolders too".to_owned()),
                            Message::ChooseFolders,
                        ),
                        choice(
                            icons::PHOTO,
                            "Choose Files…",
                            Some("Single photos and videos".to_owned()),
                            Message::ChooseFiles,
                        ),
                    ]
                    .spacing(space::XS),
                );
                widgets::dialog(
                    "Import",
                    body,
                    vec![
                        widgets::text_button(None, "Close", Some(Message::Close), Kind::Secondary)
                            .into(),
                    ],
                    WIDTH,
                )
            }
            Step::Looking { done, total } => {
                #[allow(clippy::cast_precision_loss)]
                let fraction = if *total > 0 {
                    *done as f32 / *total as f32
                } else {
                    0.0
                };
                let detail = if *total > 0 {
                    format!(
                        "Looked at {} of {}",
                        format::number(*done),
                        format::number(*total)
                    )
                } else {
                    "Finding photos and videos…".to_owned()
                };
                widgets::dialog(
                    "Looking at Your Files",
                    column![
                        progress_bar(0.0..=1.0, fraction)
                            .girth(6)
                            .style(theme::progress),
                        widgets::muted(detail),
                    ]
                    .spacing(space::S),
                    vec![
                        widgets::text_button(None, "Stop", Some(Message::Stop), Kind::Secondary)
                            .into(),
                    ],
                    WIDTH,
                )
            }
            Step::Ready(ready) => ready.view(cancel()),
        }
    }
}

impl Default for Import {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Import {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Ready {
    fn space(&self) -> Option<SpaceCheck> {
        match self.mode {
            Mode::Copy => self.copy_space,
            Mode::Move => self.move_space,
            Mode::Link => None,
        }
    }

    fn view<'a>(&'a self, cancel: Element<'a, Message>) -> Element<'a, Message> {
        let plan = &self.plan;
        let nothing_new = plan.new_count == 0;
        let found_nothing = plan.items.is_empty();
        let headline = if found_nothing {
            "No Photos or Videos Found".to_owned()
        } else if nothing_new {
            "Already in Your Library".to_owned()
        } else {
            format::photos_and_videos(plan.photos, plan.videos)
        };
        let mut facts = Vec::new();
        if found_nothing {
            facts.push("There is nothing MediaNest can import in what you chose.".to_owned());
        } else if nothing_new {
            facts.push("Everything here has been imported before.".to_owned());
        } else {
            facts.push(format::bytes(plan.new_bytes));
        }
        if let Some((first, last)) = plan.date_range {
            let (from, to) = (format::month_title(first), format::month_title(last));
            facts.push(if from == to {
                from
            } else {
                format!("{from} – {to}")
            });
        }

        let mut body = column![
            column![
                widgets::heading(headline, size::TITLE),
                widgets::muted(facts.join(" · "))
            ]
            .spacing(space::XS)
        ]
        .spacing(space::L);
        if plan.months.len() > 2 {
            body = body.push(month_chart(&plan.months));
        }

        let mut notes = column![].spacing(space::S);
        for (number, icon, one, many, detail) in [
            (
                plan.already_in_library,
                icons::CHECK,
                "item already in the library",
                "items already in the library",
                "Identical copies are recognized by their content and skipped.",
            ),
            (
                plan.duplicates_in_selection,
                icons::COPY,
                "duplicate in what you chose",
                "duplicates in what you chose",
                "Only one copy of each is imported.",
            ),
            (
                plan.uncertain_dates,
                icons::CALENDAR,
                "item without a reliable date",
                "items without a reliable date",
                "They go to the “Unsorted” folder and appear in Review, where you can set the \
                 date.",
            ),
            (
                plan.unreadable,
                icons::WARNING,
                "file could not be read",
                "files could not be read",
                "They may be damaged or still being written. They are left alone.",
            ),
            (
                plan.other_files,
                icons::FOLDER,
                "other file",
                "other files",
                "Files that are not photos or videos are left alone.",
            ),
        ] {
            if number > 0 {
                notes = notes.push(fact(icon, count(number, one, many), detail));
            }
        }
        body = body.push(notes);

        // Moving can still remove originals that are already imported.
        if !nothing_new || plan.already_in_library > 0 || self.folder.is_some() {
            let mut modes = row![].spacing(space::S);
            let mut choices = vec![(Mode::Copy, "Copy"), (Mode::Move, "Move")];
            if self.folder.is_some() {
                choices.push((Mode::Link, "Keep in Place"));
            }
            for (mode, label) in choices {
                modes = modes.push(
                    button(text(label).size(size::SMALL).font(theme::MEDIUM))
                        .padding(Padding::from([6, 14]))
                        .style(theme::chip(self.mode == mode))
                        .on_press(Message::Mode(mode)),
                );
            }
            let explanation = match self.mode {
                Mode::Copy => {
                    "Originals stay where they are. MediaNest keeps its own copy, checked byte \
                     for byte."
                }
                Mode::Move => {
                    "Each original is copied and checked first, then removed right away to free \
                     its space. An original that changed meanwhile is kept and shown in Review."
                }
                Mode::Link => {
                    "Nothing is copied. The folder is watched and its photos appear in your \
                     library, but only while the folder is there."
                }
            };
            let mut how = column![
                widgets::heading("How to Import", size::BODY),
                modes,
                widgets::muted(explanation)
            ]
            .spacing(space::S);
            if let Some(space) = self.space() {
                if space.is_short() {
                    how = how.push(widgets::danger(format!(
                        "Not enough free space: {} needed, {} available.",
                        format::bytes(space.required),
                        format::bytes(space.available)
                    )));
                } else if space.unremovable_bytes > 0 {
                    how = how.push(widgets::muted(format!(
                        "{} of originals are in folders MediaNest cannot remove files from. They \
                         stay, so they need space too.",
                        format::bytes(space.unremovable_bytes)
                    )));
                }
            }
            body = body.push(how);
        }

        let (label, enabled) = match self.mode {
            Mode::Copy => (
                format!("Import {}", count(plan.new_count, "Item", "Items")),
                plan.new_count > 0,
            ),
            Mode::Move => {
                let moved = plan.new_count + plan.already_in_library;
                (format!("Move {}", count(moved, "Item", "Items")), moved > 0)
            }
            Mode::Link => ("Add Folder".to_owned(), true),
        };
        let short = self.space().is_some_and(|space| space.is_short());
        let mut buttons = vec![cancel];
        if nothing_new && self.mode != Mode::Link {
            buttons.push(
                widgets::text_button(
                    None,
                    "Choose Something Else",
                    Some(Message::Again),
                    Kind::Secondary,
                )
                .into(),
            );
        }
        if enabled {
            buttons.push(
                widgets::text_button(
                    Some(icons::IMPORT),
                    if self.mode == Mode::Link {
                        "Add Folder"
                    } else {
                        "Import"
                    },
                    (!short).then_some(Message::Start),
                    Kind::Primary,
                )
                .into(),
            );
        }
        widgets::dialog(
            "Ready to Import",
            column![
                container(scrollable(body).style(theme::scrollbars)).max_height(460),
                widgets::muted(label).size(size::CAPTION),
            ]
            .spacing(space::S),
            buttons,
            WIDTH,
        )
    }
}

/// A row that leads somewhere: an icon, a title, a line under it.
fn choice<'a>(
    icon: Icon,
    title: &'a str,
    detail: Option<String>,
    message: Message,
) -> Element<'a, Message> {
    let mut words = column![widgets::label(title).font(theme::MEDIUM)].spacing(2);
    if let Some(detail) = detail {
        words = words.push(widgets::muted(detail).wrapping(text::Wrapping::None));
    }
    button(
        row![
            icon.view(22.0),
            words.width(Length::Fill),
            icons::FORWARD.view(16.0)
        ]
        .spacing(space::M)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding::from([10, 12]))
    .style(theme::choice)
    .on_press(message)
    .into()
}

/// A fact about the plan, with what it means.
fn fact<'a>(icon: Icon, title: String, detail: &'a str) -> Element<'a, Message> {
    row![
        icon.view(18.0),
        column![
            widgets::label(title).font(theme::MEDIUM),
            widgets::muted(detail)
        ]
        .spacing(2)
    ]
    .spacing(space::M)
    .into()
}

/// New items per month, as bars.
fn month_chart(months: &[(i32, u32, u64)]) -> Element<'_, Message> {
    let most = months.iter().map(|(_, _, n)| *n).max().unwrap_or(1).max(1);
    let mut bars = row![]
        .spacing(2)
        .align_y(Alignment::End)
        .height(CHART_HEIGHT);
    for (_, _, number) in months {
        #[allow(clippy::cast_precision_loss)]
        let height = (*number as f32 / most as f32 * CHART_HEIGHT).max(2.0);
        bars = bars.push(
            container(Space::new().width(Length::Fill).height(height))
                .width(Length::Fill)
                .style(theme::bar),
        );
    }
    let label = |(year, month, _): &(i32, u32, u64)| month_label(*year, *month);
    let first = months.first().map(label).unwrap_or_default();
    let last = months.last().map(label).unwrap_or_default();
    column![
        bars,
        row![
            widgets::muted(first).size(size::CAPTION),
            Space::new().width(Length::Fill),
            widgets::muted(last).size(size::CAPTION)
        ]
    ]
    .spacing(space::XS)
    .into()
}

fn month_label(year: i32, month: u32) -> String {
    chrono::NaiveDate::from_ymd_opt(year, month, 15)
        .and_then(|date| date.and_hms_opt(12, 0, 0))
        .map(|date| format::month_title(date.and_utc().timestamp_millis()))
        .unwrap_or_default()
}

fn paths_of(chosen: Option<Vec<rfd::FileHandle>>) -> Vec<PathBuf> {
    chosen
        .unwrap_or_default()
        .iter()
        .map(|handle| handle.path().to_path_buf())
        .collect()
}

/// Where photos usually are on a camera card or phone.
fn photos_folder(root: &Path) -> Option<PathBuf> {
    [
        "DCIM",
        "Internal shared storage/DCIM",
        "Phone/DCIM",
        "Card/DCIM",
    ]
    .iter()
    .map(|inner| root.join(inner))
    .find(|path| path.is_dir())
}

/// Camera cards and phones that are connected, by where they are mounted.
#[cfg(target_os = "linux")]
fn devices() -> Vec<Device> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut add_children = |dir: &Path| {
        if let Ok(entries) = std::fs::read_dir(dir) {
            roots.extend(entries.flatten().map(|entry| entry.path()));
        }
    };
    for base in ["/media", "/run/media"] {
        let base = Path::new(base);
        add_children(base);
        // Most systems mount under a folder per user.
        if let Ok(entries) = std::fs::read_dir(base) {
            for entry in entries.flatten() {
                add_children(&entry.path());
            }
        }
    }
    // Phones connected over MTP appear in the session's own folder.
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        add_children(&Path::new(&runtime).join("gvfs"));
    }
    let mut found: Vec<Device> = roots
        .iter()
        .filter_map(|root| {
            let path = photos_folder(root)?;
            let name = root.file_name()?.to_string_lossy();
            let name = name
                .strip_prefix("mtp:host=")
                .unwrap_or(&name)
                .replace('_', " ");
            Some(Device { name, path })
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found.dedup();
    found
}

/// Camera cards and phones that are connected, by drive letter.
#[cfg(windows)]
fn devices() -> Vec<Device> {
    ('D'..='Z')
        .filter_map(|letter| {
            let root = PathBuf::from(format!("{letter}:\\"));
            let path = photos_folder(&root)?;
            Some(Device {
                name: format!("Drive {letter}:"),
                path,
            })
        })
        .collect()
}

#[cfg(not(any(target_os = "linux", windows)))]
fn devices() -> Vec<Device> {
    Vec::new()
}
