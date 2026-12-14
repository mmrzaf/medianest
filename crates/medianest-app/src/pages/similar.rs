//! Similar photos: bursts and near-duplicates, best first, with the others
//! suggested for the trash.

use std::collections::{HashMap, HashSet};

use iced::widget::{Space, column, container, row};
use iced::{Element, Length, Task};
use medianest_service::Library;
use medianest_service::catalog::Asset;
use medianest_service::core::AssetId;

use super::{Action, Context};
use crate::card::Card;
use crate::format;
use crate::icons;
use crate::shot::Shot;
use crate::theme::{self, space};
use crate::widgets::{self, Kind as ButtonKind};

const MAX_WIDTH: f32 = 980.0;
const CARD_WIDTH: f32 = 168.0;
/// From this window width the trash button has room for its words.
const LABELLED_FROM: f32 = 640.0;
/// Groups shown at once; the rest come once these are handled.
const SHOWN: usize = 60;
/// The explanation above the first group, with the room under it.
const INTRO_HEIGHT: f32 = 64.0;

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
    /// Every photo listed before, so that a reload keeps what the reader
    /// decided about them and suggests only for photos it has not shown.
    seen: HashSet<AssetId>,
    /// How far the page is scrolled, in pixels.
    scrolled: f32,
    generation: u64,
}

#[derive(Clone, Debug)]
pub enum Message {
    Loaded(u64, Result<Loaded, String>),
    Toggle(AssetId),
    Scrolled(f32),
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
                    // The best of each group is kept and the others are offered
                    // for the trash, but only for photos not shown before:
                    // what the reader chose stays chosen.
                    match result {
                        Ok(loaded) => {
                            let listed =
                                loaded.groups.iter().flatten().map(|member| member.shot.id);
                            let listed: HashSet<AssetId> = listed.collect();
                            let mut chosen: HashSet<AssetId> =
                                self.chosen.intersection(&listed).copied().collect();
                            chosen.extend(
                                loaded
                                    .groups
                                    .iter()
                                    .flat_map(|group| group.iter().skip(1))
                                    .map(|member| member.shot.id)
                                    .filter(|id| !self.seen.contains(id)),
                            );
                            self.chosen = chosen;
                            self.seen.extend(listed);
                            self.loaded = Some(Ok(loaded));
                        }
                        // The groups and the choices stay when only a refresh
                        // fails: the next change tries again.
                        Err(error) if matches!(self.loaded, Some(Ok(_))) => {
                            tracing::warn!(%error, "could not refresh Similar Photos");
                        }
                        Err(error) => {
                            self.chosen.clear();
                            self.loaded = Some(Err(error));
                        }
                    }
                }
                Action::None
            }
            Message::Scrolled(offset) => {
                self.scrolled = offset;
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
        let trash = (chosen > 0).then_some(Message::Trash);
        let end: Element<'a, Message> = if context.window.width < LABELLED_FROM {
            widgets::icon_button(icons::TRASH, "Trash the Chosen Photos", trash)
        } else {
            widgets::text_button(
                Some(icons::TRASH),
                if chosen > 0 {
                    format!("Trash {}", format::count(chosen, "Photo", "Photos"))
                } else {
                    "Trash".to_owned()
                },
                trash,
                ButtonKind::Destructive,
            )
            .into()
        };
        let header = widgets::back_header("Similar Photos".to_owned(), None, Message::Back, end);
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
                // Pictures are asked for the groups near the screen.
                let width = (context.window.width - widgets::PAGE_PADDING.x()).min(MAX_WIDTH);
                let screen = context.window.height;
                let mut top = INTRO_HEIGHT;
                let mut near = Vec::new();
                for group in &loaded.groups {
                    let height = group_height(group.len(), width);
                    if top + height >= self.scrolled - screen && top <= self.scrolled + 2.0 * screen
                    {
                        near.extend(group.iter().map(|member| {
                            member.shot.sized(CARD_WIDTH * crate::thumbnails::WIDEST)
                        }));
                    }
                    top += height + space::L;
                }
                context.thumbnails.want(near);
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
                widgets::page_scroll_tracked(content, MAX_WIDTH, Some(Message::Scrolled))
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
                .subtitle(if position == 0 { "Best" } else { "" })
                .picture(member.shot.picture(context.thumbnails))
                .placeholder(icons::PHOTO)
                .on_press(Message::Toggle(member.shot.id));
            if self.chosen.contains(&member.shot.id) {
                card = card.badge(icons::TRASH);
            }
            photos = photos.push(container(card).width(CARD_WIDTH));
        }
        container(
            column![
                photos.wrap().vertical_spacing(space::M),
                row![
                    Space::new().width(Length::Fill),
                    widgets::text_button(
                        None,
                        "Not Similar",
                        Some(Message::NotSimilar(index)),
                        ButtonKind::Flat,
                    ),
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

/// About how tall a group of `members` photos is in a page `width` wide:
/// the cards in rows as many as fit, and the button under them. Pictures are
/// asked for with a screen to spare, so an estimate is enough.
fn group_height(members: usize, width: f32) -> f32 {
    let inner = width - 2.0 * space::M;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let per_row = (((inner + space::M) / (CARD_WIDTH + space::M)).floor() as usize).max(1);
    let rows = members.div_ceil(per_row).max(1);
    #[allow(clippy::cast_precision_loss)]
    let rows = rows as f32;
    rows * crate::card::height(CARD_WIDTH) + (rows - 1.0) * space::M + 36.0 + 3.0 * space::M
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

#[cfg(test)]
mod tests {
    use medianest_service::Settings;
    use medianest_service::core::AssetUuid;

    use super::*;

    fn member(id: i64) -> Member {
        Member {
            shot: Shot {
                id: AssetId(id),
                uuid: AssetUuid::new(),
                turns: 0,
            },
            detail: String::new(),
        }
    }

    fn loaded(groups: &[&[i64]]) -> Loaded {
        Loaded {
            groups: groups
                .iter()
                .map(|group| group.iter().map(|id| member(*id)).collect())
                .collect(),
            total: groups.len(),
        }
    }

    #[test]
    fn a_reload_keeps_what_the_reader_chose() {
        let folder = tempfile::tempdir().expect("folder");
        let library =
            Library::create(&folder.path().join("library"), Settings::default()).expect("library");
        let mut page = Similar {
            generation: 1,
            ..Similar::default()
        };
        let _ = page.update(
            &library,
            Message::Loaded(1, Ok(loaded(&[&[1, 2], &[3, 4]]))),
        );
        // The others are suggested for the trash, the best kept.
        assert_eq!(page.chosen, HashSet::from([AssetId(2), AssetId(4)]));

        // The reader keeps photo 2 and also chooses the best of the other group.
        let _ = page.update(&library, Message::Toggle(AssetId(2)));
        let _ = page.update(&library, Message::Toggle(AssetId(3)));

        // A change in the library reloads the page, with a new group.
        page.generation = 2;
        let _ = page.update(
            &library,
            Message::Loaded(2, Ok(loaded(&[&[1, 2], &[3, 4], &[5, 6]]))),
        );
        assert_eq!(
            page.chosen,
            HashSet::from([AssetId(3), AssetId(4), AssetId(6)]),
            "decisions stay, and only the new group gets suggestions"
        );

        // A reload that fails changes nothing.
        page.generation = 3;
        let _ = page.update(&library, Message::Loaded(3, Err("disk error".to_owned())));
        assert_eq!(
            page.chosen,
            HashSet::from([AssetId(3), AssetId(4), AssetId(6)])
        );
        assert!(matches!(page.loaded, Some(Ok(_))));
    }
}
