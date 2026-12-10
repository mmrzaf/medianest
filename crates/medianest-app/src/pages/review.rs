//! Review: everything that needs a person's decision, explained plainly.

use std::collections::{BTreeMap, HashSet};

use iced::widget::{Space, column, row};
use iced::{Alignment, Element, Length, Task};
use medianest_service::catalog::{ReviewItem, View};
use medianest_service::core::query::Query;
use medianest_service::core::{ReviewId, ReviewKind};
use medianest_service::{Library, ReviewAction};

use super::{Action, Destination, PhotoSet, Section, timeline};
use crate::dialogs::{Dialog, review as dialog};
use crate::format;
use crate::icons::{self, Icon};
use crate::theme::{size, space};
use crate::widgets::{self, Kind as ButtonKind};

const MAX_WIDTH: f32 = 820.0;
/// Items listed per kind before "and n more".
const SHOWN_PER_KIND: usize = 50;

/// The heading of a kind.
#[must_use]
pub fn title(kind: ReviewKind) -> &'static str {
    match kind {
        ReviewKind::NeedsDate => "Needs a Date",
        ReviewKind::MissingFile => "Missing Files",
        ReviewKind::ChangedFile => "Changed Files",
        ReviewKind::FailedImport => "Failed Imports",
        ReviewKind::PendingRemoval => "Originals Waiting for Removal",
        ReviewKind::InterruptedOperation => "Interrupted Work",
        ReviewKind::Unreadable => "Unreadable Files",
    }
}

/// What a kind means and what to do about it.
#[must_use]
pub fn explain(kind: ReviewKind) -> &'static str {
    match kind {
        ReviewKind::NeedsDate => {
            "These have no reliable date, so they may appear on the wrong day. Select them and \
             press Ctrl+D to set the date."
        }
        ReviewKind::MissingFile => {
            "These files were moved or deleted outside MediaNest, or their disk is not connected."
        }
        ReviewKind::ChangedFile => {
            "The content of these files changed since they were checked. If you edited them on \
             purpose, use the new version. Otherwise the file may be damaged; restore it from a \
             backup."
        }
        ReviewKind::FailedImport => {
            "These could not be imported. Try again once the problem is fixed."
        }
        ReviewKind::PendingRemoval => {
            "These were copied into the library, but the originals could not be removed safely. \
             Remove them or keep them."
        }
        ReviewKind::InterruptedOperation => {
            "MediaNest was stopped while working on these. Nothing was lost; check them again to \
             finish."
        }
        ReviewKind::Unreadable => {
            "These files could not be read. They may be damaged or in a format MediaNest does \
             not know."
        }
    }
}

/// The buttons of a kind: the main action, and another if there is one.
#[must_use]
pub fn actions(kind: ReviewKind) -> (&'static str, Option<&'static str>) {
    match kind {
        ReviewKind::NeedsDate => ("Set Date…", None),
        ReviewKind::MissingFile => ("Remove From Library", Some("Look Again")),
        ReviewKind::ChangedFile => ("Use the New Version", None),
        ReviewKind::FailedImport => ("Try Again", None),
        ReviewKind::PendingRemoval => ("Remove Original", Some("Keep Original")),
        ReviewKind::InterruptedOperation => ("Check Again", None),
        ReviewKind::Unreadable => ("Look Again", None),
    }
}

fn icon(kind: ReviewKind) -> Icon {
    match kind {
        ReviewKind::NeedsDate => icons::CALENDAR,
        ReviewKind::MissingFile => icons::FOLDER,
        ReviewKind::ChangedFile | ReviewKind::Unreadable => icons::WARNING,
        ReviewKind::FailedImport => icons::CLOSE,
        ReviewKind::PendingRemoval => icons::TRASH,
        ReviewKind::InterruptedOperation => icons::PAUSE,
    }
}

#[derive(Clone, Debug)]
pub struct Loaded {
    counts: Vec<(ReviewKind, u64)>,
    items: BTreeMap<i64, Vec<ReviewItem>>,
    unknown_dates: u64,
    uncertain_dates: u64,
}

#[derive(Debug, Default)]
pub struct Review {
    loaded: Option<Result<Loaded, String>>,
    /// Items being resolved, whose buttons wait.
    busy: HashSet<ReviewId>,
    generation: u64,
}

#[derive(Clone, Debug)]
pub enum Message {
    Loaded(u64, Result<Loaded, String>),
    Resolve(ReviewId, ReviewAction),
    Resolved(ReviewId, Result<String, String>),
    ResolveAll(ReviewKind),
    Dates(&'static str, &'static str),
    Similar,
    Back,
}

impl Review {
    pub fn reload(&mut self, library: &Library) -> Task<Message> {
        self.generation += 1;
        let generation = self.generation;
        Task::perform(
            library.run(|library| {
                let load = || -> medianest_service::Result<Loaded> {
                    let counts = library.review_counts()?;
                    let stats = library.read(medianest_service::catalog::Db::stats)?;
                    let mut items: BTreeMap<i64, Vec<ReviewItem>> = BTreeMap::new();
                    for item in library.review_items(None)? {
                        items.entry(item.kind.code()).or_default().push(item);
                    }
                    Ok(Loaded {
                        counts,
                        items,
                        unknown_dates: stats.unknown_dates,
                        uncertain_dates: stats.uncertain_dates,
                    })
                };
                load().map_err(|error| error.to_string())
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
                    self.loaded = Some(result);
                    self.busy.clear();
                }
                Action::None
            }
            Message::Resolve(id, action) => {
                if !self.busy.insert(id) {
                    return Action::None;
                }
                Action::Run(Task::perform(
                    library.run(move |library| {
                        library
                            .resolve_review(id, action)
                            .map_err(|error| error.to_string())
                    }),
                    move |result| {
                        Message::Resolved(
                            id,
                            result.unwrap_or_else(|| Err("the library closed".to_owned())),
                        )
                    },
                ))
            }
            Message::Resolved(id, result) => {
                self.busy.remove(&id);
                match result {
                    Ok(note) if note.is_empty() => Action::None,
                    Ok(note) => Action::Note(note),
                    Err(error) => Action::Error(format!("Could not do that: {error}")),
                }
            }
            Message::ResolveAll(kind) => {
                let count = self
                    .loaded
                    .as_ref()
                    .and_then(|loaded| loaded.as_ref().ok())
                    .and_then(|loaded| loaded.items.get(&kind.code()))
                    .map_or(0, Vec::len);
                Action::Dialog(Dialog::ResolveAll(dialog::ResolveAll::new(kind, count)))
            }
            Message::Dates(query, title) => Action::Go(Destination::Photos(PhotoSet {
                kind: timeline::Kind::Fixed,
                title: title.to_owned(),
                view: View::library().with_query(Query::parse(query)),
            })),
            Message::Similar => Action::Go(Destination::Section(Section::Similar)),
            Message::Back => Action::Back,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let total: u64 = match &self.loaded {
            Some(Ok(loaded)) => loaded.counts.iter().map(|(_, count)| count).sum(),
            _ => 0,
        };
        let header = widgets::back_header(
            "Review".to_owned(),
            (total > 0).then(|| format::items(total)),
            Message::Back,
            Space::new(),
        );
        let body: Element<'_, Message> = match &self.loaded {
            None => Space::new().width(Length::Fill).height(Length::Fill).into(),
            Some(Err(error)) => widgets::empty(
                icons::WARNING,
                "Could Not Load the Review",
                error.as_str(),
                Vec::new(),
            ),
            Some(Ok(loaded)) if loaded.counts.is_empty() => widgets::empty(
                icons::CHECK,
                "All Clear",
                "Nothing needs your attention.",
                vec![
                    widgets::text_button(
                        Some(icons::COPY),
                        "Find Similar Photos",
                        Some(Message::Similar),
                        ButtonKind::Secondary,
                    )
                    .into(),
                ],
            ),
            Some(Ok(loaded)) => {
                let mut content = column![].spacing(space::XL);
                for (kind, count) in &loaded.counts {
                    content = content.push(self.kind_view(loaded, *kind, *count));
                }
                content = content.push(widgets::group(
                    Some("Tidy Up"),
                    None,
                    vec![widgets::list_row(
                        Some(icons::COPY),
                        "Similar Photos",
                        Some("Bursts, resized copies and near-duplicates".to_owned()),
                        None,
                        Some(Message::Similar),
                    )],
                ));
                widgets::page_scroll(content, MAX_WIDTH)
            }
        };
        column![header, body].into()
    }

    fn kind_view<'a>(
        &'a self,
        loaded: &'a Loaded,
        kind: ReviewKind,
        count: u64,
    ) -> Element<'a, Message> {
        let mut heading = row![
            icon(kind).view(18.0),
            widgets::heading(title(kind), size::BODY),
            widgets::muted(format::number(count)),
            Space::new().width(Length::Fill),
        ]
        .spacing(space::S)
        .align_y(Alignment::Center);
        let items = loaded.items.get(&kind.code());
        let rows: Vec<Element<'a, Message>> = if kind == ReviewKind::NeedsDate {
            let mut rows = Vec::new();
            if loaded.unknown_dates > 0 {
                rows.push(widgets::list_row(
                    None,
                    format::count(
                        loaded.unknown_dates,
                        "item without a date",
                        "items without a date",
                    ),
                    None,
                    None,
                    Some(Message::Dates("date:unknown", "No Date")),
                ));
            }
            if loaded.uncertain_dates > 0 {
                rows.push(widgets::list_row(
                    None,
                    format::count(
                        loaded.uncertain_dates,
                        "item with a guessed date",
                        "items with a guessed date",
                    ),
                    None,
                    None,
                    Some(Message::Dates("date:uncertain", "Guessed Dates")),
                ));
            }
            rows
        } else {
            let list = items.map_or(&[][..], Vec::as_slice);
            if list.len() > 1 {
                heading = heading.push(widgets::text_button(
                    None,
                    format!("{} for All…", actions(kind).0),
                    Some(Message::ResolveAll(kind)),
                    ButtonKind::Flat,
                ));
            }
            let mut rows: Vec<Element<'a, Message>> = list
                .iter()
                .take(SHOWN_PER_KIND)
                .map(|item| self.item_row(item))
                .collect();
            if list.len() > SHOWN_PER_KIND {
                rows.push(widgets::list_row(
                    None,
                    format!(
                        "and {} more",
                        format::number((list.len() - SHOWN_PER_KIND) as u64)
                    ),
                    None,
                    None,
                    None,
                ));
            }
            rows
        };
        column![
            column![heading, widgets::muted(explain(kind))].spacing(2),
            widgets::group(None, None, rows)
        ]
        .spacing(space::S)
        .into()
    }

    fn item_row<'a>(&'a self, item: &'a ReviewItem) -> Element<'a, Message> {
        let mut detail = item
            .path
            .as_ref()
            .map(|path| path.display())
            .unwrap_or_default();
        if let Some(reason) = item.detail.get("reason").and_then(|value| value.as_str()) {
            if !detail.is_empty() {
                detail.push('\n');
            }
            detail.push_str(reason);
        }
        let busy = self.busy.contains(&item.id);
        let (primary, secondary) = actions(item.kind);
        let when = |action| (!busy).then_some(Message::Resolve(item.id, action));
        let mut buttons = row![].spacing(space::XS).align_y(Alignment::Center);
        if let Some(secondary) = secondary {
            buttons = buttons.push(widgets::text_button(
                None,
                secondary,
                when(ReviewAction::Secondary),
                ButtonKind::Secondary,
            ));
        }
        buttons = buttons
            .push(widgets::text_button(
                None,
                primary,
                when(ReviewAction::Primary),
                ButtonKind::Secondary,
            ))
            .push(widgets::icon_button(
                icons::CLOSE,
                "Dismiss",
                when(ReviewAction::Dismiss),
            ));
        widgets::list_row(
            None,
            item.subject.as_str(),
            (!detail.is_empty()).then_some(detail),
            Some(buttons.into()),
            None,
        )
    }
}
