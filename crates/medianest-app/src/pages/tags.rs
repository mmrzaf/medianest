//! Tags: every name on your photos, given by you or found by MediaNest.

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Element, Length, Task};
use medianest_service::Library;
use medianest_service::catalog::{Tag, View};
use medianest_service::core::query::Query;

use super::{Action, Context, Destination, PhotoSet, timeline};
use crate::card::{Card, Emphasis};
use crate::dialogs::Dialog;
use crate::format;
use crate::icons;
use crate::mosaic::Mosaic;
use crate::shot::Shot;
use crate::theme::{self, size, space};
use crate::widgets;

const MAX_WIDTH: f32 = 1180.0;
const MIN_CARD_WIDTH: f32 = 200.0;
/// A card: the picture and the caption under it.
const CARD_HEIGHT: f32 = 206.0;
/// Past this many tags the page offers a filter.
const FILTER_FROM: usize = 12;

/// A tag with the picture that stands for it.
#[derive(Clone, Debug)]
pub struct Entry {
    tag: Tag,
    cover: Option<Shot>,
    subtitle: String,
}

#[derive(Debug, Default)]
pub struct Tags {
    entries: Option<Result<Vec<Entry>, String>>,
    filter: String,
    generation: u64,
}

#[derive(Clone, Debug)]
pub enum Message {
    Loaded(u64, Result<Vec<Entry>, String>),
    Filter(String),
    Open(usize),
    New,
    Back,
}

/// The query that finds a tag's photos.
#[must_use]
pub fn query(name: &str) -> String {
    format!("tag:\"{}\"", name.replace('"', ""))
}

/// The page of a tag's photos.
#[must_use]
pub fn photos(tag: &Tag) -> PhotoSet {
    PhotoSet {
        kind: timeline::Kind::Tag(tag.id),
        title: tag.name.clone(),
        view: View::library().with_query(Query::parse(&query(&tag.name))),
    }
}

impl Tags {
    pub fn reload(&mut self, library: &Library) -> Task<Message> {
        self.generation += 1;
        let generation = self.generation;
        Task::perform(
            library.run(|library| load(library).map_err(|error| error.to_string())),
            move |result| {
                Message::Loaded(
                    generation,
                    result.unwrap_or_else(|| Err("the library closed".to_owned())),
                )
            },
        )
    }

    pub fn update(&mut self, _library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Loaded(generation, result) => {
                if generation == self.generation {
                    self.entries = Some(result);
                }
                Action::None
            }
            Message::Filter(filter) => {
                self.filter = filter;
                Action::None
            }
            Message::Open(index) => match &self.entries {
                Some(Ok(entries)) => match entries.get(index) {
                    Some(entry) => Action::Go(Destination::Photos(photos(&entry.tag))),
                    None => Action::None,
                },
                _ => Action::None,
            },
            Message::New => Action::Dialog(Dialog::new_tag()),
            Message::Back => Action::Back,
        }
    }

    pub fn view<'a>(&'a self, context: Context<'a>) -> Element<'a, Message> {
        let header = widgets::header(
            widgets::icon_button(icons::BACK, "Back", Some(Message::Back)),
            widgets::title_block(
                "Tags".to_owned(),
                match &self.entries {
                    Some(Ok(entries)) if !entries.is_empty() => {
                        Some(format::count(entries.len() as u64, "tag", "tags"))
                    }
                    _ => None,
                },
            ),
            widgets::icon_button(icons::ADD, "New Tag", Some(Message::New)),
        );
        let body: Element<'a, Message> = match &self.entries {
            None => Space::new().width(Length::Fill).height(Length::Fill).into(),
            Some(Err(error)) => widgets::empty(
                icons::WARNING,
                "Could Not Load Tags",
                error.as_str(),
                Vec::new(),
            ),
            Some(Ok(entries)) if entries.is_empty() => widgets::empty(
                icons::TAG,
                "No Tags",
                "Select photos and press T to tag them. With a recognition model, MediaNest \
                 also tags photos by what they show.",
                vec![
                    widgets::text_button(
                        Some(icons::ADD),
                        "New Tag…",
                        Some(Message::New),
                        widgets::Kind::Primary,
                    )
                    .into(),
                ],
            ),
            Some(Ok(entries)) => {
                let needle = self.filter.trim().to_lowercase();
                let shown: Vec<(usize, &Entry)> = entries
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| {
                        needle.is_empty() || entry.tag.name.to_lowercase().contains(&needle)
                    })
                    .collect();
                context.thumbnails.want(
                    2.0 * MIN_CARD_WIDTH * crate::thumbnails::WIDEST,
                    shown
                        .iter()
                        .filter_map(|(_, entry)| entry.cover)
                        .map(Shot::key),
                );
                let (pictured, empty): (Vec<_>, Vec<_>) = shown
                    .into_iter()
                    .partition(|(_, entry)| entry.tag.count > 0);
                let mut mosaic = Mosaic::new(8, MIN_CARD_WIDTH, CARD_HEIGHT);
                for (index, entry) in pictured {
                    mosaic = mosaic.push(
                        1,
                        1,
                        Card::new(&entry.tag.name)
                            .subtitle(&entry.subtitle)
                            .pictures(
                                entry
                                    .cover
                                    .and_then(|shot| shot.picture(context.thumbnails))
                                    .into_iter()
                                    .collect(),
                            )
                            .emphasis(Emphasis::Small)
                            .on_press(Message::Open(index)),
                    );
                }
                // Tags no photo has yet, such as those the recognition model
                // looks for, are names to pick, not empty pictures.
                let unused = (!empty.is_empty()).then(|| {
                    column![
                        widgets::heading("No photos yet", size::BODY),
                        row(empty.into_iter().map(|(index, entry)| {
                            button(text(entry.tag.name.as_str()).size(size::SMALL))
                                .padding([5, 12])
                                .style(theme::chip(false))
                                .on_press(Message::Open(index))
                                .into()
                        }))
                        .spacing(space::S)
                        .wrap()
                        .vertical_spacing(space::S),
                    ]
                    .spacing(space::M)
                });
                let mut content = column![].spacing(space::XL);
                if entries.len() > FILTER_FROM {
                    content = content.push(
                        container(
                            text_input("Filter tags", &self.filter)
                                .on_input(Message::Filter)
                                .padding(10)
                                .size(size::BODY)
                                .style(theme::field),
                        )
                        .max_width(420),
                    );
                }
                content = content.push(mosaic);
                if let Some(unused) = unused {
                    content = content.push(unused);
                }
                widgets::page_scroll(content, MAX_WIDTH)
            }
        };
        column![header, body].into()
    }
}

fn load(library: &Library) -> medianest_service::Result<Vec<Entry>> {
    let mut tags = library.read(|db| db.tags())?;
    tags.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let mut entries = Vec::with_capacity(tags.len());
    for tag in tags {
        let cover = if tag.count > 0 {
            library
                .tag_cover(&tag)?
                .and_then(|id| library.read(|db| db.asset(id)).ok())
                .map(|asset| Shot::of(&asset))
        } else {
            None
        };
        let subtitle = if tag.count == 0 {
            "No photos yet".to_owned()
        } else {
            format::items(tag.count)
        };
        entries.push(Entry {
            tag,
            cover,
            subtitle,
        });
    }
    Ok(entries)
}
