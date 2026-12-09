//! Home: the front page of a library. A cover from this day years ago, or a
//! trip or moment chosen at random; then the moments of your life flowing
//! downward, newest first. A trip is a large mosaic, a day out a wide card
//! and every other moment a small one, so the size of a card tells how much
//! it mattered.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use iced::widget::scrollable::{self, Viewport};
use iced::widget::{Space, column, container, scrollable as scroll, stack, text};
use iced::{Element, Length, Padding, Task};
use medianest_service::catalog::{Db, Sort, View};
use medianest_service::core::query::Query;
use medianest_service::core::{AssetId, AssetUuid, MomentId, MomentKind};
use medianest_service::moments::MOMENTS_PAGE_MIN_ITEMS;
use medianest_service::{Library, Memory};

use super::{Action, Command, Context, Counts, Destination, PhotoSet, Section, timeline};
use crate::card::{Card, Emphasis};
use crate::format;
use crate::icons;
use crate::menu::{Entry, Menu};
use crate::moment_text;
use crate::mosaic::Mosaic;
use crate::shortcuts::{self, Shortcut};
use crate::shot::Shot;
use crate::theme::{self, size, space};
use crate::thumbnails::{self, Thumbnails};
use crate::widgets::{self, Kind as ButtonKind};

/// Widest the river grows; wider windows get margins instead.
const MAX_WIDTH: f32 = 1180.0;
const COLUMNS: usize = 4;
const MIN_COLUMN_WIDTH: f32 = 180.0;
const ROW_HEIGHT: f32 = 170.0;
const COVER_HEIGHT: f32 = 380.0;
/// Cards are made for this many more years whenever the reader nears the
/// end of the ones made.
const YEARS_AT_A_TIME: usize = 2;
/// How near the end, in pixels, counts as nearing it.
const LOOKAHEAD: f32 = 900.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Size {
    /// A trip: a mosaic two cards wide and two tall.
    Large,
    /// A day out.
    Wide,
    /// Any other moment.
    Small,
}

impl Size {
    fn span(self) -> (usize, usize) {
        match self {
            Self::Large => (2, 2),
            Self::Wide => (2, 1),
            Self::Small => (1, 1),
        }
    }
}

/// One trip or moment in the river.
#[derive(Clone, Debug)]
pub struct Tile {
    year: i32,
    size: Size,
    title: String,
    subtitle: String,
    /// What a small card says under its title, shorter than `subtitle`.
    caption: String,
    set: PhotoSet,
    /// The cover, then two more for a trip's mosaic.
    shots: Vec<Shot>,
}

#[derive(Clone, Debug)]
pub struct Cover {
    kicker: String,
    title: String,
    subtitle: String,
    set: PhotoSet,
    shot: Option<Shot>,
}

/// What the page shows, as loaded.
#[derive(Clone, Debug)]
pub enum Index {
    /// No photos at all.
    Empty,
    /// Moments are turned off, or none exist yet.
    NoMoments { understanding: bool },
    Moments {
        cover: Box<Cover>,
        entries: Arc<Vec<Tile>>,
    },
}

#[derive(Debug)]
pub struct Home {
    name: String,
    counts: Counts,
    index: Option<Result<Index, String>>,
    /// The cover's picture, larger than a thumbnail.
    cover_picture: Option<(AssetUuid, iced_runtime::image::Allocation)>,
    /// How many entries have cards.
    shown: usize,
    /// The query of the entry chosen at random for the cover, so the cover
    /// stays the same while the library changes.
    chosen: Option<String>,
    generation: u64,
}

#[derive(Clone, Debug)]
pub enum Message {
    Loaded(u64, Result<(Index, Option<String>), String>),
    CoverPicture(
        u64,
        AssetUuid,
        Result<iced_runtime::image::Allocation, String>,
    ),
    Scrolled(Viewport),
    Open(PhotoSet),
    Go(Destination),
    Command(Command),
    ShowMenu,
}

impl Home {
    #[must_use]
    pub fn new(name: String) -> Self {
        Self {
            name,
            counts: Counts::default(),
            index: None,
            cover_picture: None,
            shown: 0,
            chosen: None,
            generation: 0,
        }
    }

    /// The numbers the main menu shows.
    pub fn set_counts(&mut self, counts: Counts) {
        self.counts = counts;
    }

    pub fn reload(&mut self, library: &Library) -> Task<Message> {
        self.generation += 1;
        let generation = self.generation;
        let keep = self.chosen.clone();
        Task::perform(
            library.run(move |library| load_index(library, keep).map_err(|e| e.to_string())),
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
                if generation != self.generation {
                    return Action::None;
                }
                let first = self.index.is_none();
                match result {
                    Ok((index, chosen)) => {
                        self.chosen = chosen;
                        let cover = match &index {
                            Index::Moments { cover, entries } => {
                                // Keep the cards made so far, so a change does
                                // not throw the reader back to the top.
                                self.shown = if first {
                                    years_end(entries, 0, YEARS_AT_A_TIME)
                                } else {
                                    self.shown.max(years_end(entries, 0, YEARS_AT_A_TIME))
                                }
                                .min(entries.len());
                                cover.shot
                            }
                            _ => None,
                        };
                        self.index = Some(Ok(index));
                        match cover {
                            Some(shot)
                                if self
                                    .cover_picture
                                    .as_ref()
                                    .is_none_or(|(uuid, _)| *uuid != shot.uuid) =>
                            {
                                Action::Run(load_cover(library, generation, shot))
                            }
                            _ => Action::None,
                        }
                    }
                    Err(error) => {
                        self.index = Some(Err(error));
                        Action::None
                    }
                }
            }
            Message::CoverPicture(generation, uuid, picture) => {
                match picture {
                    Ok(picture) if generation == self.generation => {
                        self.cover_picture = Some((uuid, picture));
                    }
                    Ok(_) => {}
                    Err(error) => tracing::debug!(%error, "no cover picture"),
                }
                Action::None
            }
            Message::Scrolled(viewport) => {
                let remaining = viewport.content_bounds().height
                    - viewport.absolute_offset().y
                    - viewport.bounds().height;
                if remaining < LOOKAHEAD
                    && let Some(Ok(Index::Moments { entries, .. })) = &self.index
                    && self.shown < entries.len()
                {
                    self.shown = years_end(entries, self.shown, YEARS_AT_A_TIME);
                }
                Action::None
            }
            Message::Open(set) => Action::Go(Destination::Photos(set)),
            Message::Go(destination) => Action::Go(destination),
            Message::Command(command) => Action::Command(command),
            Message::ShowMenu => Action::Menu(Self::main_menu(self.counts)),
        }
    }

    /// The main menu, which reaches every page and the library's commands.
    #[must_use]
    fn main_menu(counts: Counts) -> Menu<Message> {
        let go = |section| Message::Go(Destination::Section(section));
        let count = |entry: Entry<Message>, count: u64| {
            if count > 0 {
                entry.detail(format::number(count))
            } else {
                entry
            }
        };
        let command = |command| Message::Command(command);
        let keys = |shortcut| shortcuts::keys_of(shortcut).unwrap_or_default();
        Menu::top_right(vec![
            Entry::new(icons::TAG, "Tags", go(Section::Tags)).detail(keys(Shortcut::Tags)),
            Entry::new(icons::FOLDER, "Folders", go(Section::Folders)),
            count(
                Entry::new(icons::REVIEW, "Review", go(Section::Review)),
                counts.review,
            ),
            count(
                Entry::new(icons::TRASH, "Trash", go(Section::Trash)),
                counts.trashed,
            ),
            Entry::new(icons::HEALTH, "Library Health", go(Section::Health)),
        ])
        .group(vec![
            Entry::new(icons::IMPORT, "Import…", command(Command::Import))
                .detail(keys(Shortcut::Import)),
            Entry::new(icons::ADD, "Add a Folder…", command(Command::AddFolder)),
        ])
        .group(vec![
            Entry::new(
                icons::LIBRARY,
                "Open Library…",
                command(Command::OpenLibrary),
            )
            .detail(keys(Shortcut::OpenLibrary)),
            Entry::new(icons::ADD, "New Library…", command(Command::NewLibrary)),
            Entry::new(
                icons::CLOSE,
                "Close Library",
                command(Command::CloseLibrary),
            ),
        ])
        .group(vec![
            Entry::new(
                icons::SETTINGS,
                "Preferences",
                command(Command::Preferences),
            )
            .detail(keys(Shortcut::Preferences)),
            Entry::new(
                icons::INFO,
                "Keyboard Shortcuts",
                command(Command::Shortcuts),
            )
            .detail(keys(Shortcut::Shortcuts)),
            Entry::new(icons::PHOTO, "About MediaNest", command(Command::About)),
        ])
    }

    pub fn view<'a>(&'a self, context: Context<'a>) -> Element<'a, Message> {
        let import = widgets::icon_button(
            icons::IMPORT,
            "Import Photos and Videos",
            Some(Message::Command(Command::Import)),
        );
        let menu_button: Element<'a, Message> = {
            let button = widgets::icon_button(icons::MENU, "Main Menu", Some(Message::ShowMenu));
            if self.counts.review > 0 {
                stack![
                    button,
                    container(container(Space::new().width(8).height(8)).style(theme::badge))
                        .padding(Padding::from([7, 7]))
                        .width(36)
                        .align_right(36)
                ]
                .into()
            } else {
                button
            }
        };
        let header = widgets::header(
            import,
            widgets::title_block(self.name.clone(), None),
            menu_button,
        );

        let body: Element<'a, Message> = match &self.index {
            None => Space::new().width(Length::Fill).height(Length::Fill).into(),
            Some(Err(error)) => widgets::empty(
                icons::WARNING,
                "Could Not Load the Library",
                error.as_str(),
                Vec::new(),
            ),
            Some(Ok(Index::Empty)) => widgets::empty(
                icons::PHOTO,
                "No Photos Yet",
                "Import photos and videos from a camera, phone or folder, or add a folder \
                 MediaNest keeps an eye on.",
                vec![
                    widgets::text_button(
                        Some(icons::IMPORT),
                        "Import…",
                        Some(Message::Command(Command::Import)),
                        ButtonKind::Primary,
                    )
                    .into(),
                    widgets::text_button(
                        Some(icons::FOLDER),
                        "Add a Folder…",
                        Some(Message::Command(Command::AddFolder)),
                        ButtonKind::Secondary,
                    )
                    .into(),
                ],
            ),
            Some(Ok(Index::NoMoments {
                understanding: false,
            })) => widgets::empty(
                icons::MOMENTS,
                "Your Life, as Moments",
                "Turn on “Understand my library” in Preferences and MediaNest groups your \
                 photos into trips and moments here.",
                vec![
                    widgets::text_button(
                        Some(icons::SETTINGS),
                        "Preferences",
                        Some(Message::Command(Command::Preferences)),
                        ButtonKind::Primary,
                    )
                    .into(),
                    widgets::text_button(
                        Some(icons::GRID),
                        "Open the Gallery",
                        Some(Message::Go(Destination::Section(Section::Gallery))),
                        ButtonKind::Secondary,
                    )
                    .into(),
                ],
            ),
            Some(Ok(Index::NoMoments {
                understanding: true,
            })) => widgets::empty(
                icons::MOMENTS,
                "Getting to Know Your Library",
                "Moments appear here once MediaNest has looked at where and when your photos \
                 were taken.",
                vec![
                    widgets::text_button(
                        Some(icons::GRID),
                        "Open the Gallery",
                        Some(Message::Go(Destination::Section(Section::Gallery))),
                        ButtonKind::Primary,
                    )
                    .into(),
                ],
            ),
            Some(Ok(Index::Moments { cover, entries })) => self.river(
                cover,
                &entries[..self.shown.min(entries.len())],
                context.thumbnails,
            ),
        };

        let dock = container(
            column![
                widgets::dock_button(
                    icons::MAP,
                    "Places",
                    Message::Go(Destination::Section(Section::Places))
                ),
                widgets::dock_button(
                    icons::GRID,
                    "Gallery and Search",
                    Message::Go(Destination::Section(Section::Gallery))
                ),
            ]
            .spacing(space::S),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_right(Length::Fill)
        .align_bottom(Length::Fill)
        .padding(space::XL);

        column![header, stack![body, dock]].into()
    }

    fn river<'a>(
        &'a self,
        cover: &'a Cover,
        entries: &'a [Tile],
        thumbnails: &'a Thumbnails,
    ) -> Element<'a, Message> {
        // What is about to be drawn is decoded first: the cover, then each
        // card in reading order.
        thumbnails.want(
            COVER_HEIGHT * thumbnails::WIDEST,
            cover
                .shot
                .iter()
                .chain(entries.iter().flat_map(|entry| entry.shots.iter()))
                .map(|shot| shot.key()),
        );
        let picture = |shot: &Shot| shot.picture(thumbnails);

        let cover_pictures: Vec<_> = match (&self.cover_picture, cover.shot) {
            (Some((uuid, picture)), Some(shot)) if *uuid == shot.uuid => {
                vec![(picture.handle().clone(), shot.turns)]
            }
            (_, Some(shot)) => picture(&shot).into_iter().collect(),
            _ => Vec::new(),
        };
        let mut content = column![
            Card::new(&cover.title)
                .kicker(&cover.kicker)
                .subtitle(&cover.subtitle)
                .pictures(cover_pictures)
                .placeholder(icons::MOMENTS)
                .emphasis(Emphasis::Hero)
                .height(COVER_HEIGHT)
                .on_press(Message::Open(cover.set.clone()))
        ]
        .spacing(space::XXL);

        let mut start = 0;
        while start < entries.len() {
            let year = entries[start].year;
            let end = start
                + entries[start..]
                    .iter()
                    .take_while(|entry| entry.year == year)
                    .count();
            let mut mosaic = Mosaic::new(COLUMNS, MIN_COLUMN_WIDTH, ROW_HEIGHT);
            for entry in &entries[start..end] {
                let (wide, tall) = entry.size.span();
                let mut pictures: Vec<_> = entry.shots.iter().filter_map(picture).collect();
                // A mosaic needs all three; otherwise the cover stands alone.
                if pictures.len() != 3 {
                    pictures.truncate(1);
                }
                let small = entry.size == Size::Small;
                mosaic = mosaic.push(
                    wide,
                    tall,
                    Card::new(&entry.title)
                        .subtitle(if small {
                            &entry.caption
                        } else {
                            &entry.subtitle
                        })
                        .pictures(pictures)
                        .placeholder(icons::MOMENTS)
                        .emphasis(if small {
                            Emphasis::Small
                        } else {
                            Emphasis::Regular
                        })
                        .on_press(Message::Open(entry.set.clone())),
                );
            }
            content = content.push(
                column![
                    text(if year > 0 {
                        year.to_string()
                    } else {
                        "Undated".to_owned()
                    })
                    .size(size::DISPLAY)
                    .font(theme::FONT)
                    .style(|theme: &iced::Theme| text::Style {
                        color: Some(theme::tokens(theme).muted),
                    }),
                    mosaic,
                ]
                .spacing(space::M),
            );
            start = end;
        }

        scroll(
            container(
                container(content)
                    .max_width(MAX_WIDTH)
                    .padding(widgets::PAGE_PADDING),
            )
            .center_x(Length::Fill),
        )
        .on_scroll(Message::Scrolled)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6)
                .scroller_width(6)
                .margin(2),
        ))
        .style(theme::scrollbars)
        .height(Length::Fill)
        .into()
    }
}

/// The end of the `years` years of entries starting at `start`.
fn years_end(entries: &[Tile], start: usize, years: usize) -> usize {
    let mut end = start;
    for _ in 0..years {
        let Some(year) = entries.get(end).map(|entry| entry.year) else {
            break;
        };
        end += entries[end..]
            .iter()
            .take_while(|entry| entry.year == year)
            .count();
    }
    end
}

fn load_cover(library: &Library, generation: u64, shot: Shot) -> Task<Message> {
    thumbnails::ready_to_draw(Task::perform(
        library.run(move |library| {
            let path = library
                .preview(shot.id)
                .map_err(|error| error.to_string())?;
            thumbnails::decode_jpeg(&path)
                .map(thumbnails::Pixels::handle)
                .map_err(|error| error.to_string())
        }),
        |decoded| decoded.unwrap_or_else(|| Err("the library closed".to_owned())),
    ))
    .map(move |picture| Message::CoverPicture(generation, shot.uuid, picture))
}

fn year_of(local_ms: i64) -> i32 {
    medianest_service::core::naive_from_local_ms(local_ms).map_or(0, |time| {
        use chrono::Datelike;
        time.year()
    })
}

/// The tags describing a moment, the most distinctive first.
fn tags_of(tags: &HashMap<MomentId, Vec<String>>, moment: MomentId) -> &[String] {
    tags.get(&moment).map_or(&[], Vec::as_slice)
}

fn shot_of(db: &Db, id: Option<AssetId>) -> Option<Shot> {
    db.asset(id?).ok().map(|asset| Shot::of(&asset))
}

fn photos(title: String, query: String) -> PhotoSet {
    PhotoSet {
        kind: timeline::Kind::Fixed,
        title,
        view: View::library()
            .with_query(Query::parse(&query))
            .sorted(Sort::OldestFirst),
    }
}

/// A number from the system's random source, below `bound`.
fn random_below(bound: usize) -> usize {
    if bound == 0 {
        return 0;
    }
    let draw = RandomState::new().hash_one(std::time::SystemTime::now());
    usize::try_from(draw % bound as u64).unwrap_or(0)
}

/// Everything the page shows: the cover, and every trip and moment, newest
/// first. `keep` is the query of the entry chosen for the cover before.
fn load_index(
    library: &Library,
    keep: Option<String>,
) -> medianest_service::Result<(Index, Option<String>)> {
    let stats = library.read(Db::stats)?;
    if stats.assets.saturating_sub(stats.trashed) == 0 {
        return Ok((Index::Empty, None));
    }
    let understanding = library.settings().understand_library;
    if !understanding {
        return Ok((Index::NoMoments { understanding }, None));
    }
    let today = chrono::Local::now().date_naive();
    let memory = library.on_this_day(today)?;
    library.read(|db| {
        let trips = db.trips()?;
        let moments = db.moments()?;
        let tags = db.moment_tags()?;

        let mut entries: Vec<(i64, Tile)> = Vec::new();
        for trip in &trips {
            let query = format!("trip:{}", trip.id);
            let mut shots: Vec<Shot> = shot_of(db, trip.cover).into_iter().collect();
            if !shots.is_empty() {
                let view = View::library()
                    .with_query(Query::parse(&query))
                    .sorted(Sort::OldestFirst);
                let items = db.timeline(&view)?;
                for third in [1, 2] {
                    if let Some(item) = items.get(items.len() * third / 3)
                        && Some(item.id) != trip.cover
                    {
                        shots.push(Shot::from_item(item));
                    }
                }
            }
            let title = moment_text::trip_title(trip);
            entries.push((
                trip.start_local,
                Tile {
                    year: year_of(trip.start_local),
                    size: Size::Large,
                    subtitle: moment_text::subtitle(
                        trip.start_local,
                        trip.end_local,
                        trip.item_count,
                    ),
                    caption: String::new(),
                    set: photos(title.clone(), query),
                    title,
                    shots,
                },
            ));
        }
        for moment in moments
            .iter()
            .filter(|moment| moment.trip.is_none() && moment.item_count >= MOMENTS_PAGE_MIN_ITEMS)
        {
            let described = tags_of(&tags, moment.id);
            let title = moment_text::moment_title(moment, described);
            let mut subtitle =
                moment_text::subtitle(moment.start_local, moment.end_local, moment.item_count);
            // A tag that names the moment is not said twice.
            let shown: Vec<&str> = described
                .iter()
                .map(String::as_str)
                .filter(|tag| !tag.eq_ignore_ascii_case(&title))
                .take(2)
                .collect();
            if !shown.is_empty() {
                subtitle = format!("{} · {subtitle}", shown.join(", "));
            }
            entries.push((
                moment.start_local,
                Tile {
                    year: year_of(moment.start_local),
                    size: if moment.kind == MomentKind::DayOut {
                        Size::Wide
                    } else {
                        Size::Small
                    },
                    subtitle,
                    caption: moment_text::caption(moment.start_local, moment.end_local),
                    set: photos(title.clone(), format!("moment:{}", moment.id)),
                    title,
                    shots: shot_of(db, moment.cover).into_iter().collect(),
                },
            ));
        }
        if entries.is_empty() {
            return Ok((Index::NoMoments { understanding }, None));
        }
        entries.sort_by_key(|(start, _)| std::cmp::Reverse(*start));
        let entries: Vec<Tile> = entries.into_iter().map(|(_, entry)| entry).collect();

        let mut chosen = None;
        let cover = match &memory {
            Some(found) => {
                let (title, subtitle, query) = match &found.memory {
                    Memory::Trip(trip) => (
                        moment_text::trip_title(trip),
                        moment_text::subtitle(trip.start_local, trip.end_local, trip.item_count),
                        format!("trip:{}", trip.id),
                    ),
                    Memory::Moment(moment) => (
                        moment_text::moment_title(moment, tags_of(&tags, moment.id)),
                        moment_text::subtitle(
                            moment.start_local,
                            moment.end_local,
                            moment.item_count,
                        ),
                        format!("moment:{}", moment.id),
                    ),
                };
                Cover {
                    kicker: format!("On this day · {}", moment_text::years_ago(found.years_ago)),
                    set: photos(title.clone(), query),
                    title,
                    subtitle,
                    shot: shot_of(db, found.memory.cover()),
                }
            }
            // Otherwise one of the trips or moments, picked at random.
            None => {
                let pictured: Vec<usize> = (0..entries.len())
                    .filter(|&at| !entries[at].shots.is_empty())
                    .collect();
                let kept = pictured
                    .iter()
                    .copied()
                    .find(|&at| keep.as_deref() == Some(query_of(&entries[at].set).as_str()));
                let at = kept.unwrap_or_else(|| {
                    pictured
                        .get(random_below(pictured.len()))
                        .copied()
                        .unwrap_or(0)
                });
                let entry = &entries[at];
                chosen = Some(query_of(&entry.set));
                Cover {
                    kicker: if entry.size == Size::Large {
                        format!("A trip from {}", entry.year)
                    } else {
                        format!("A moment from {}", entry.year)
                    },
                    title: entry.title.clone(),
                    subtitle: entry.subtitle.clone(),
                    set: entry.set.clone(),
                    shot: entry.shots.first().copied(),
                }
            }
        };
        Ok((
            Index::Moments {
                cover: Box::new(cover),
                entries: Arc::new(entries),
            },
            chosen,
        ))
    })
}

/// The search words of a set of photos, which name a trip or moment.
fn query_of(set: &PhotoSet) -> String {
    set.view.query.to_string()
}
