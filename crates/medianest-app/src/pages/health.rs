//! Library health: is everything safe, and what can be done about it.

use iced::widget::{Space, column, container, row};
use iced::{Alignment, Element, Length, Task, Theme};
use medianest_service::core::SourceKind;
use medianest_service::{Fix, HealthReport, Lane, Library};

use super::{Action, Destination, Section};
use crate::dialogs::Dialog;
use crate::format;
use crate::icons;
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind as ButtonKind};

const MAX_WIDTH: f32 = 760.0;
/// Backups listed, newest first.
const BACKUPS_SHOWN: usize = 5;

#[derive(Debug, Default)]
pub struct Health {
    report: Option<Result<Box<HealthReport>, String>>,
    backing_up: bool,
    generation: u64,
}

#[derive(Clone, Debug)]
pub enum Message {
    Loaded(u64, Result<Box<HealthReport>, String>),
    Go(Section),
    Verify,
    Started,
    BackUp,
    BackedUp(Result<(), String>),
    Restore(std::path::PathBuf),
    RetryThumbnails,
    Retried(Result<usize, String>),
    Back,
}

impl Health {
    pub fn reload(&mut self, library: &Library) -> Task<Message> {
        self.generation += 1;
        let generation = self.generation;
        Task::perform(
            library.run(|library| {
                library
                    .health()
                    .map(Box::new)
                    .map_err(|error| error.to_string())
            }),
            move |result| {
                Message::Loaded(
                    generation,
                    result.unwrap_or_else(|| Err("the library closed".to_owned())),
                )
            },
        )
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Loaded(generation, result) => {
                if generation == self.generation {
                    self.report = Some(result);
                }
                Action::None
            }
            Message::Go(section) => Action::Go(Destination::Section(section)),
            Message::Verify => Action::Run(Task::perform(
                library.run(|library| library.verify(None, None, Lane::Foreground)),
                |_| Message::Started,
            )),
            // Started work reports itself in the activity card.
            Message::Started => Action::None,
            Message::BackUp => {
                if self.backing_up {
                    return Action::None;
                }
                self.backing_up = true;
                Action::Run(Task::perform(
                    library.run(|library| {
                        library
                            .backup_now()
                            .map(drop)
                            .map_err(|error| error.to_string())
                    }),
                    |result| {
                        Message::BackedUp(
                            result.unwrap_or_else(|| Err("the library closed".into())),
                        )
                    },
                ))
            }
            Message::BackedUp(result) => {
                self.backing_up = false;
                match result {
                    Ok(()) => Action::Note("Catalog backed up".to_owned()),
                    Err(error) => Action::Error(format!("Could not back up: {error}")),
                }
            }
            Message::Restore(path) => Action::Dialog(Dialog::RestoreBackup(path)),
            Message::RetryThumbnails => Action::Run(Task::perform(
                library.run(|library| {
                    library
                        .rebuild_thumbnails(true)
                        .map_err(|error| error.to_string())
                }),
                |result| {
                    Message::Retried(result.unwrap_or_else(|| Err("the library closed".into())))
                },
            )),
            Message::Retried(Ok(count)) => Action::Note(format!(
                "Making {} again",
                format::count(count as u64, "thumbnail", "thumbnails")
            )),
            Message::Retried(Err(error)) => Action::Error(format!("Could not do that: {error}")),
            Message::Back => Action::Back,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let header = widgets::back_header(
            "Library Health".to_owned(),
            None,
            Message::Back,
            Space::new(),
        );
        let body: Element<'_, Message> = match &self.report {
            None => Space::new().width(Length::Fill).height(Length::Fill).into(),
            Some(Err(error)) => widgets::empty(
                icons::WARNING,
                "Could Not Check the Library",
                error.as_str(),
                Vec::new(),
            ),
            Some(Ok(report)) => widgets::page_scroll(self.report_view(report), MAX_WIDTH),
        };
        column![header, body].into()
    }

    fn report_view<'a>(&'a self, report: &'a HealthReport) -> Element<'a, Message> {
        let healthy = report.database_ok && report.issues.is_empty();
        let stats = &report.stats;
        let mut content = column![status(report, healthy)].spacing(space::XL);

        if !report.issues.is_empty() {
            let rows = report
                .issues
                .iter()
                .map(|issue| match issue.fix {
                    Fix::Review(_) => widgets::list_row(
                        Some(icons::WARNING),
                        issue.title.as_str(),
                        Some(issue.detail.clone()),
                        None,
                        Some(Message::Go(Section::Review)),
                    ),
                    Fix::Folders => widgets::list_row(
                        Some(icons::WARNING),
                        issue.title.as_str(),
                        Some(issue.detail.clone()),
                        None,
                        Some(Message::Go(Section::Folders)),
                    ),
                    Fix::Backup => widgets::list_row(
                        Some(icons::WARNING),
                        issue.title.as_str(),
                        Some(issue.detail.clone()),
                        Some(self.backup_button()),
                        None,
                    ),
                })
                .collect();
            content = content.push(widgets::group(Some("Needs Attention"), None, rows));
        }

        let files = |count: u64, bytes: u64| {
            format!(
                "{} · {}",
                format::count(count, "file", "files"),
                format::bytes(bytes)
            )
        };
        let fact =
            |title: &'a str, value: String| widgets::setting(title, None, widgets::muted(value));
        content = content.push(widgets::group(
            Some("Contents"),
            None,
            vec![
                fact(
                    "Photos and Videos",
                    format::photos_and_videos(stats.photos, stats.videos),
                ),
                fact(
                    "In the Library Folder",
                    files(stats.managed_files, stats.managed_bytes),
                ),
                fact(
                    "In Linked Folders",
                    files(stats.linked_files, stats.linked_bytes),
                ),
                fact("With a Place", format::items(stats.with_location)),
                fact("Hidden", format::items(stats.hidden)),
                fact("In the Trash", format::items(stats.trashed)),
            ],
        ));

        let mut checks = vec![
            widgets::list_row(
                None,
                "Files Checked",
                Some(match report.last_verified_ms {
                    Some(ms) => format!("Oldest check {}", format::ago(ms)),
                    None => "Not checked yet".to_owned(),
                }),
                Some(
                    widgets::text_button(
                        None,
                        "Check Now",
                        Some(Message::Verify),
                        ButtonKind::Secondary,
                    )
                    .into(),
                ),
                None,
            ),
            widgets::list_row(
                None,
                "Catalog",
                Some(if report.database_ok {
                    "No problems found".to_owned()
                } else {
                    report.database_message.clone()
                }),
                None,
                None,
            ),
        ];
        checks.push(widgets::list_row(
            None,
            "Video Support",
            Some(if report.missing_video_decoders.is_empty() {
                "Every common video format plays".to_owned()
            } else {
                format!(
                    "No decoder for {} on this computer. Those videos are kept safe but show no \
                     picture.",
                    report.missing_video_decoders.join(", ")
                )
            }),
            None,
            None,
        ));
        content = content.push(widgets::group(
            Some("Checks"),
            Some("Every file is read again now and then and compared with what was imported."),
            checks,
        ));

        let mut backups: Vec<Element<'a, Message>> = report
            .backups
            .iter()
            .take(BACKUPS_SHOWN)
            .map(|backup| {
                widgets::list_row(
                    None,
                    format::ago(backup.created_ms),
                    Some(format::bytes(backup.size)),
                    Some(
                        widgets::text_button(
                            None,
                            "Restore…",
                            Some(Message::Restore(backup.path.clone())),
                            ButtonKind::Secondary,
                        )
                        .into(),
                    ),
                    None,
                )
            })
            .collect();
        if backups.is_empty() {
            backups.push(widgets::list_row(None, "No backups yet", None, None, None));
        }
        content = content.push(
            column![
                row![
                    widgets::heading("Catalog Backups", size::BODY),
                    Space::new().width(Length::Fill),
                    self.backup_button()
                ]
                .align_y(Alignment::Center)
                .padding(iced::Padding::from([0, 4])),
                container(widgets::muted(
                    "Backups keep your tags, dates and other changes. Your photos themselves are \
                     files in the library folder; back that folder up with your usual backup \
                     tool."
                ))
                .padding(iced::Padding::from([0, 4])),
                widgets::group(None, None, backups),
            ]
            .spacing(space::S),
        );

        let mut cache = vec![widgets::list_row(
            None,
            "Thumbnails and Previews",
            Some(format!(
                "{} · {}",
                format::bytes(report.cache.thumbnails),
                format::bytes(report.cache.previews)
            )),
            None,
            None,
        )];
        if stats.thumbs_failed > 0 {
            cache.push(widgets::list_row(
                None,
                format::count(
                    stats.thumbs_failed,
                    "thumbnail could not be made",
                    "thumbnails could not be made",
                ),
                None,
                Some(
                    widgets::text_button(
                        None,
                        "Try Again",
                        Some(Message::RetryThumbnails),
                        ButtonKind::Secondary,
                    )
                    .into(),
                ),
                None,
            ));
        }
        content = content.push(widgets::group(Some("Cache"), None, cache));

        let linked = report
            .sources
            .iter()
            .filter(|source| source.kind == SourceKind::Linked)
            .count() as u64;
        if linked > 0 {
            content = content.push(widgets::group(
                None,
                None,
                vec![widgets::list_row(
                    Some(icons::FOLDER),
                    format::count(linked, "linked folder", "linked folders"),
                    None,
                    None,
                    Some(Message::Go(Section::Folders)),
                )],
            ));
        }
        content.into()
    }

    fn backup_button(&self) -> Element<'_, Message> {
        widgets::text_button(
            None,
            if self.backing_up {
                "Backing Up…"
            } else {
                "Back Up Now"
            },
            (!self.backing_up).then_some(Message::BackUp),
            ButtonKind::Secondary,
        )
        .into()
    }
}

/// How the library is doing, in a sentence and a mark.
fn status(report: &HealthReport, healthy: bool) -> Element<'_, Message> {
    let mark = container(
        if healthy {
            icons::CHECK
        } else {
            icons::WARNING
        }
        .view(28.0)
        .style(move |theme: &Theme, _| {
            let t = theme::tokens(theme);
            iced::widget::svg::Style {
                color: Some(if healthy { t.accent_text } else { t.danger }),
            }
        }),
    )
    .padding(14)
    .style(move |theme: &Theme| {
        let t = theme::tokens(theme);
        container::Style {
            background: Some(iced::Background::Color(if healthy {
                t.accent_soft
            } else {
                t.danger.scale_alpha(0.14)
            })),
            border: iced::border::rounded(theme::radius::PILL),
            ..container::Style::default()
        }
    });
    row![
        mark,
        column![
            widgets::heading(report.headline(), size::TITLE),
            widgets::muted(if healthy {
                "Every file matches what was imported. They are checked again from time to time."
            } else {
                "A few things need a look. Nothing has been changed or deleted."
            })
            .size(size::BODY),
        ]
        .spacing(space::XS)
    ]
    .spacing(space::L)
    .align_y(Alignment::Center)
    .padding(iced::Padding::from([space::M, 4.0]))
    .into()
}
