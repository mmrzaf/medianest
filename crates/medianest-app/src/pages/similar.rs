//! Similar photos: bursts and near-duplicates, best first, with the others
//! suggested for the trash.

use std::collections::{HashMap, HashSet};

use iced::widget::{Space, column, container, row};
use iced::{Element, Length, Task};
use medianest_service::Library;
use medianest_service::catalog::Asset;
use medianest_service::core::AssetId;

use super::{Action, Context};
use crate::card::{Card, Emphasis};
use crate::format;
use crate::icons;
use crate::shot::Shot;
use crate::theme::{self, space};
use crate::widgets::{self, Kind as ButtonKind};

const MAX_WIDTH: f32 = 980.0;
const CARD_WIDTH: f32 = 168.0;
const CARD_HEIGHT: f32 = 150.0;
/// Groups shown at once; the rest come once these are handled.
const SHOWN: usize = 60;

/// One photo of a group.
#[derive(Clone, Debug)]
pub struct Member {
    shot: Shot,
    /// Its size, in pixels and bytes.
    detail: String,
}

#[derive(Clone, Debug)]
pub struct Loaded {
    groups: Vec<Vec<Member>>,
    /// All groups found, of which the first [`SHOWN`] are listed.
    total: usize,
}

#[derive(Debug, Default)]
pub struct Similar {
    loaded: Option<Result<Loaded, String>>,
    /// Photos chosen for the trash.
    chosen: HashSet<AssetId>,
    generation: u64,
}

#[derive(Clone, Debug)]
pub enum Message {
    Loaded(u64, Result<Loaded, String>),
    Toggle(AssetId),
    NotSimilar(usize),
    Dismissed(Result<(), String>),
    Trash,
    Back,
}

impl Similar {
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

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Loaded(generation, result) => {
                if generation == self.generation {
                    // The best of each group is kept; the others are offered
                    // for the trash.
                    self.chosen = match &result {
                        Ok(loaded) => loaded
                            .groups
                            .iter()
                            .flat_map(|group| group.iter().skip(1))
                            .map(|member| member.shot.id)
                            .collect(),
                        Err(_) => HashSet::new(),
                    };
                    self.loaded = Some(result);
                }
                Action::None
            }
            Message::Toggle(id) => {
                if !self.chosen.remove(&id) {
                    self.chosen.insert(id);
                }
                Action::None
            }
            Message::NotSimilar(index) => {
                let Some(Ok(loaded)) = &mut self.loaded else {
                    return Action::None;
                };
                if index >= loaded.groups.len() {
                    return Action::None;
                }
                let group = loaded.groups.remove(index);
                loaded.total = loaded.total.saturating_sub(1);
                let ids: Vec<AssetId> = group.iter().map(|member| member.shot.id).collect();
                for id in &ids {
                    self.chosen.remove(id);
                }
                Action::Run(Task::perform(
                    library.run(move |library| {
                        for (index, a) in ids.iter().enumerate() {
                            for b in &ids[index + 1..] {
                                library
                                    .dismiss_similar(*a, *b)
                                    .map_err(|error| error.to_string())?;
                            }
                        }
                        Ok(())
                    }),
                    |result| {
                        Message::Dismissed(
                            result.unwrap_or_else(|| Err("the library closed".into())),
                        )
                    },
                ))
            }
            Message::Dismissed(Ok(())) => Action::None,
            Message::Dismissed(Err(error)) => {
                Action::Error(format!("Could not remember that: {error}"))
            }
            Message::Trash => {
                let ids: Vec<AssetId> = self.chosen.drain().collect();
                if ids.is_empty() {
                    Action::None
                } else {
                    Action::Trash(ids)
                }
            }
            Message::Back => Action::Back,
        }
    }

    pub fn view<'a>(&'a self, context: Context<'a>) -> Element<'a, Message> {
        let chosen = self.chosen.len() as u64;
        let header = widgets::back_header(
            "Similar Photos".to_owned(),
            None,
            Message::Back,
            widgets::text_button(
                Some(icons::TRASH),
                if chosen > 0 {
                    format!("Trash {}", format::count(chosen, "Photo", "Photos"))
                } else {
                    "Trash".to_owned()
                },
                (chosen > 0).then_some(Message::Trash),
                ButtonKind::Destructive,
            ),
        );
        let body: Element<'a, Message> = match &self.loaded {
            None => widgets::empty(
                icons::COPY,
                "Comparing Photos…",
                "This takes a moment in a large library.",
                Vec::new(),
            ),
            Some(Err(error)) => widgets::empty(
                icons::WARNING,
                "Could Not Compare Photos",
                error.as_str(),
                Vec::new(),
            ),
            Some(Ok(loaded)) if loaded.groups.is_empty() => widgets::empty(
                icons::CHECK,
                "No Similar Photos",
                "Nothing in your library looks like a near-duplicate.",
                Vec::new(),
            ),
            Some(Ok(loaded)) => {
                context.thumbnails.want(
                    CARD_WIDTH.max(CARD_HEIGHT) * crate::thumbnails::WIDEST,
                    loaded
                        .groups
                        .iter()
                        .flatten()
                        .map(|member| member.shot.key()),
                );
                let intro = format!(
                    "{}. The best of each is kept; the others are chosen for the trash. Click a \
                     photo to change that.{}",
                    format::count(loaded.total as u64, "group", "groups"),
                    if loaded.total > SHOWN {
                        format!(" Showing the first {SHOWN}.")
                    } else {
                        String::new()
                    }
                );
                let mut content = column![widgets::muted(intro)].spacing(space::L);
                for (index, group) in loaded.groups.iter().enumerate() {
                    content = content.push(self.group_view(context, index, group));
                }
                widgets::page_scroll(content, MAX_WIDTH)
            }
        };
        column![header, body].into()
    }

    fn group_view<'a>(
        &'a self,
        context: Context<'a>,
        index: usize,
        group: &'a [Member],
    ) -> Element<'a, Message> {
        let mut photos = row![].spacing(space::M);
        for (position, member) in group.iter().enumerate() {
            let mut card = Card::new(&member.detail)
                .emphasis(Emphasis::Small)
                .height(CARD_HEIGHT)
                .pictures(
                    member
                        .shot
                        .picture(context.thumbnails)
                        .into_iter()
                        .collect(),
                )
                .placeholder(icons::PHOTO)
                .on_press(Message::Toggle(member.shot.id));
            if position == 0 {
                card = card.kicker("Best");
            }
            if self.chosen.contains(&member.shot.id) {
                card = card.badge(icons::TRASH);
            }
            photos = photos.push(container(card).width(CARD_WIDTH));
        }
        container(
            column![
                photos.wrap().vertical_spacing(space::M),
                row![
                    widgets::text_button(
                        None,
                        "Not Similar",
                        Some(Message::NotSimilar(index)),
                        ButtonKind::Flat,
                    ),
                    Space::new().width(Length::Fill),
                ]
            ]
            .spacing(space::M),
        )
        .padding(space::M)
        .width(Length::Fill)
        .style(theme::surface)
        .into()
    }
}

fn load(library: &Library) -> medianest_service::Result<Loaded> {
    let groups = library.similar_groups()?;
    let total = groups.len();
    let ids: Vec<AssetId> = groups
        .iter()
        .take(SHOWN)
        .flat_map(|group| group.assets.iter().copied())
        .collect();
    let assets: HashMap<AssetId, Asset> = library
        .read(|db| db.assets(&ids))?
        .into_iter()
        .map(|asset| (asset.id, asset))
        .collect();
    let groups = groups
        .iter()
        .take(SHOWN)
        .map(|group| {
            group
                .assets
                .iter()
                .filter_map(|id| assets.get(id))
                .map(|asset| {
                    let mut detail = Vec::new();
                    if let Some((width, height)) = asset.display_size() {
                        detail.push(format!("{width}×{height}"));
                    }
                    detail.push(format::bytes(asset.size));
                    Member {
                        shot: Shot::of(asset),
                        detail: detail.join(" · "),
                    }
                })
                .collect::<Vec<_>>()
        })
        .filter(|group| group.len() > 1)
        .collect();
    Ok(Loaded { groups, total })
}
