//! Home: the front page of a library. A cover from this day years ago, or a
//! trip or moment chosen at random; then every trip and moment by year,
//! newest first, each a card.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::rc::Rc;
use std::sync::Arc;

use iced::keyboard;
use iced::widget::scrollable::{self, Viewport};
use iced::widget::{Space, column, container, pin, row, scrollable as scroll, stack, text};
use iced::{Element, Length, Padding, Task};
use medianest_service::catalog::{Db, Sort, View};
use medianest_service::core::query::Query;
use medianest_service::core::{AssetId, AssetUuid, MomentId, MomentKind};
use medianest_service::moments::MOMENTS_PAGE_MIN_ITEMS;
use medianest_service::{Library, Memory};

use super::river::{self, Size};
use super::{Action, Command, Context, Counts, Destination, PhotoSet, Section, timeline};
use crate::card::{self, Card};
use crate::format;
use crate::icons;
use crate::menu::{Entry, Menu};
use crate::moment_text;
use crate::shortcuts::{self, Shortcut};
use crate::shot::Shot;
use crate::theme::{self, size, space};
use crate::thumbnails;
use crate::widgets::{self, Kind as ButtonKind};

const COVER_HEIGHT: f32 = 380.0;
/// The page's scrolling area, to move it by.
const SCROLL: &str = "home-river";
/// Cards are made for this many more years whenever the reader nears the
/// end of the ones made.
const YEARS_AT_A_TIME: usize = 2;
/// How near the end, in pixels, counts as nearing it.
const LOOKAHEAD: f32 = 900.0;
/// Pictures are asked for this far, in screens, above and below the ones in
/// view.
const SCREENS_AHEAD: f32 = 1.0;
/// The room a year's number and the page's header take above the cards.
const HEADER_HEIGHT: f32 = 56.0;

/// A card of the river, and where it lay in the window.
#[derive(Debug)]
struct Anchor {
    view: View,
    /// Below the top of the window, which is negative when it is partly above.
    offset: f32,
    /// The width of the river it was laid out in.
    width: f32,
}

/// One trip or moment in the river.
#[derive(Clone, Debug)]
pub struct Tile {
    year: i32,
    trip: bool,
    size: Size,
    title: String,
    /// When, and how many items.
    line: String,
    set: PhotoSet,
    cover: Option<Shot>,
    /// The two other pictures of a trip's mosaic.
    more: Vec<Shot>,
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
    /// How far the page is scrolled, in pixels.
    scrolled: f32,
    /// The query of the entry chosen at random for the cover, so the cover
    /// stays the same while the library changes.
    chosen: Option<String>,
    generation: u64,
    /// Where the cards of the entries shown lie, for the width they were
    /// laid out at. Drawing again for a scroll or a picture reuses it.
    layout: RefCell<Option<Rc<river::River>>>,
    /// The card the arrow keys have reached, by its place among the cards.
    focus: Option<usize>,
    /// How tall the scrolled area is.
    view_height: f32,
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
            scrolled: 0.0,
            chosen: None,
            generation: 0,
            layout: RefCell::default(),
            focus: None,
            view_height: 0.0,
        }
    }

    /// The card the reader is looking at, and how far below the top of the
    /// page it lies, so it can be found again whatever is added around it.
    fn anchor(&self) -> Option<Anchor> {
        let Some(Ok(Index::Moments { entries, .. })) = &self.index else {
            return None;
        };
        let layout = self.layout.borrow().clone()?;
        let top = self.scrolled - widgets::PAGE_PADDING.top;
        if top <= 0.0 {
            // At the top, the reader stays there.
            return None;
        }
        let (index, area) = layout.first_below(top)?;
        Some(Anchor {
            view: entries.get(index)?.set.view.clone(),
            offset: area.y - top,
            width: layout.width,
        })
    }

    /// Scrolls to where the anchored card now lies, if it moved.
    fn restore(&mut self, anchor: &Anchor) -> Option<Task<Message>> {
        let Some(Ok(Index::Moments { entries, .. })) = &self.index else {
            return None;
        };
        let shown = &entries[..self.shown.min(entries.len())];
        let layout = Rc::new(lay(shown, anchor.width));
        *self.layout.get_mut() = Some(Rc::clone(&layout));
        let index = shown
            .iter()
            .position(|entry| entry.set.view == anchor.view)?;
        let area = layout.area_of(index)?;
        let target = (area.y - anchor.offset + widgets::PAGE_PADDING.top).max(0.0);
        if (target - self.scrolled).abs() < 0.5 {
            return None;
        }
        self.scrolled = target;
        Some(iced::widget::operation::scroll_to(
            SCROLL,
            scrollable::AbsoluteOffset { x: 0.0, y: target },
        ))
    }

    /// The view of the focused card, to find it again after a reload.
    fn focused_view(&self) -> Option<View> {
        let Some(Ok(Index::Moments { entries, .. })) = &self.index else {
            return None;
        };
        Some(entries.get(self.focus?)?.set.view.clone())
    }

    fn position_of(&self, view: &View) -> Option<usize> {
        let Some(Ok(Index::Moments { entries, .. })) = &self.index else {
            return None;
        };
        entries[..self.shown.min(entries.len())]
            .iter()
            .position(|entry| entry.set.view == *view)
    }

    /// Arrow keys move a ring between the cards, Enter or Space opens the
    /// card it is on, and Escape puts it away. The page scrolls to follow.
    pub fn key(&mut self, event: &keyboard::Event) -> Action<Message> {
        use keyboard::key::Named;
        let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
            return Action::None;
        };
        let Some(Ok(Index::Moments { entries, .. })) = &self.index else {
            return Action::None;
        };
        if !modifiers.is_empty() {
            return Action::None;
        }
        let count = self.shown.min(entries.len());
        let step = match key {
            keyboard::Key::Named(Named::ArrowLeft) => river::Step::Previous,
            keyboard::Key::Named(Named::ArrowRight) => river::Step::Next,
            keyboard::Key::Named(Named::ArrowUp) => river::Step::Above,
            keyboard::Key::Named(Named::ArrowDown) => river::Step::Below,
            keyboard::Key::Named(Named::Enter | Named::Space) => {
                return self
                    .focus
                    .and_then(|index| entries.get(index))
                    .map_or(Action::None, |entry| {
                        Action::Go(Destination::Photos(entry.set.clone()))
                    });
            }
            keyboard::Key::Named(Named::Escape) => {
                self.focus = None;
                return Action::None;
            }
            _ => return Action::None,
        };
        let Some(layout) = self.layout.borrow().clone() else {
            return Action::None;
        };
        let top = self.scrolled - widgets::PAGE_PADDING.top;
        let next = match self.focus.filter(|index| *index < count) {
            Some(index) => layout.step(index, step, count).unwrap_or(index),
            // The first press lands on the card the reader is looking at.
            None => match layout.first_below(top) {
                Some((index, _)) if index < count => index,
                _ => return Action::None,
            },
        };
        self.focus = Some(next);
        let Some(area) = layout.area_of(next) else {
            return Action::None;
        };
        match river::reveal(area, top.max(0.0), self.view_height, 16.0) {
            Some(new_top) => {
                let target = new_top + widgets::PAGE_PADDING.top;
                self.scrolled = target;
                Action::Run(iced::widget::operation::scroll_to(
                    SCROLL,
                    scrollable::AbsoluteOffset { x: 0.0, y: target },
                ))
            }
            None => Action::None,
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
                        let anchor = self.anchor();
                        let focused = self.focused_view();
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
                        *self.layout.get_mut() = None;
                        self.index = Some(Ok(index));
                        self.focus = focused.and_then(|view| self.position_of(&view));
                        let keep_place = anchor.and_then(|anchor| self.restore(&anchor));
                        let cover = match cover {
                            Some(shot)
                                if self
                                    .cover_picture
                                    .as_ref()
                                    .is_none_or(|(uuid, _)| *uuid != shot.uuid) =>
                            {
                                Some(load_cover(library, generation, shot))
                            }
                            _ => None,
                        };
                        match (cover, keep_place) {
                            (None, None) => Action::None,
                            (one, other) => Action::Run(Task::batch(one.into_iter().chain(other))),
                        }
                    }
                    // What is shown stays when only a refresh fails: the next
                    // change tries again.
                    Err(error) if matches!(self.index, Some(Ok(_))) => {
                        tracing::warn!(%error, "could not refresh Home");
                        Action::None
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
                self.scrolled = viewport.absolute_offset().y;
                self.view_height = viewport.bounds().height;
                let remaining = viewport.content_bounds().height
                    - viewport.absolute_offset().y
                    - viewport.bounds().height;
                if remaining < LOOKAHEAD
                    && let Some(Ok(Index::Moments { entries, .. })) = &self.index
                    && self.shown < entries.len()
                {
                    self.shown = years_end(entries, self.shown, YEARS_AT_A_TIME);
                    *self.layout.get_mut() = None;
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
            Entry::new(icons::ADD, "Import…", command(Command::Import))
                .detail(keys(Shortcut::Import)),
            Entry::new(icons::FOLDER, "Add a Folder…", command(Command::AddFolder)),
        ])
        .group(vec![
            Entry::new(
                icons::LIBRARY,
                "Open Library…",
                command(Command::OpenLibrary),
            )
            .detail(keys(Shortcut::OpenLibrary)),
            Entry::new(icons::LIBRARY, "New Library…", command(Command::NewLibrary)),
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
            icons::ADD,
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
            row![
                widgets::icon_button(
                    icons::MAP,
                    "Places",
                    Some(Message::Go(Destination::Section(Section::Places))),
                ),
                widgets::icon_button(
                    icons::GRID,
                    "Gallery",
                    Some(Message::Go(Destination::Section(Section::Gallery))),
                ),
                menu_button,
            ]
            .spacing(space::XS)
            .align_y(iced::Alignment::Center),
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
                 to show its photos where they are.",
                vec![
                    widgets::text_button(
                        Some(icons::ADD),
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
                "Moments Are Off",
                "Turn on Moments and Trips in Preferences to group your photos by when and \
                 where they were taken.",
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
                "Grouping Photos Into Moments",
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
            Some(Ok(Index::Moments { cover, entries })) => {
                self.river(cover, &entries[..self.shown.min(entries.len())], context)
            }
        };

        column![header, body].into()
    }

    fn river<'a>(
        &'a self,
        cover: &'a Cover,
        entries: &'a [Tile],
        context: Context<'a>,
    ) -> Element<'a, Message> {
        let thumbnails = context.thumbnails;
        let width = (context.window.width - widgets::PAGE_PADDING.x()).clamp(0.0, river::MAX_WIDTH);
        let layout = {
            let mut kept = self.layout.borrow_mut();
            match &*kept {
                Some(layout) if layout.width.to_bits() == width.to_bits() => Rc::clone(layout),
                _ => {
                    let layout = Rc::new(lay(entries, width));
                    *kept = Some(Rc::clone(&layout));
                    layout
                }
            }
        };

        // What is about to be drawn is decoded first: the cover, then the
        // cards in view, then those a screen above and below. The rest is
        // left alone, however many years have cards.
        let screen = (context.window.height - HEADER_HEIGHT).max(1.0);
        // The river starts below the page's top padding.
        let top = self.scrolled - widgets::PAGE_PADDING.top;
        let view = (top, top + screen);
        let near = layout.meeting(view, screen * SCREENS_AHEAD);
        // Each picture at the size it is drawn at: a mosaic's parts are
        // smaller than the card.
        let cover_edge = width.max(COVER_HEIGHT);
        thumbnails.want(cover.shot.iter().map(|shot| shot.sized(cover_edge)).chain(
            near.iter().flat_map(|(index, area)| {
                let entry = &entries[*index];
                let (main, side) = if entry.more.is_empty() {
                    (area.width.max(area.height), 0.0)
                } else {
                    (
                        (area.width * card::MOSAIC_MAIN).max(area.height),
                        (area.width * (1.0 - card::MOSAIC_MAIN)).max(area.height / 2.0),
                    )
                };
                entry
                    .cover
                    .iter()
                    .map(move |shot| shot.sized(main))
                    .chain(entry.more.iter().map(move |shot| shot.sized(side)))
            }),
        ));

        let built: HashSet<usize> = near.iter().map(|(index, _)| *index).collect();
        let picture = |shot: &Shot| shot.picture(thumbnails);
        let cover_picture = match (&self.cover_picture, cover.shot) {
            (Some((uuid, picture)), Some(shot)) if *uuid == shot.uuid => {
                Some((picture.handle().clone(), shot.turns))
            }
            (_, Some(shot)) => picture(&shot),
            _ => None,
        };
        let mut content = column![
            Card::hero(&cover.title, COVER_HEIGHT)
                .kicker(&cover.kicker)
                .subtitle(&cover.subtitle)
                .picture(cover_picture)
                .on_press(Message::Open(cover.set.clone()))
        ]
        .spacing(river::SECTION_GAP);

        for year in &layout.years {
            // Only the cards near the screen are built; the rest are space.
            let cards = year
                .cells
                .iter()
                .filter(|cell| built.contains(&cell.index))
                .map(|cell| {
                    let entry = &entries[cell.index];
                    let mosaic: Vec<_> = entry.more.iter().filter_map(picture).collect();
                    let card = Card::tile(
                        &entry.title,
                        iced::Size::new(cell.area.width, cell.area.height),
                    )
                    .subtitle(&entry.line)
                    .picture(entry.cover.as_ref().and_then(picture))
                    .placeholder(icons::MOMENTS)
                    .focused(self.focus == Some(cell.index))
                    .on_press(Message::Open(entry.set.clone()));
                    let card = if mosaic.len() == entry.more.len() {
                        card.mosaic(mosaic)
                    } else {
                        card
                    };
                    pin(card).x(cell.area.x).y(cell.area.y).into()
                });
            content = content.push(
                column![
                    text(if year.year > 0 {
                        year.year.to_string()
                    } else {
                        "Undated".to_owned()
                    })
                    .size(size::TITLE)
                    .font(theme::SEMIBOLD)
                    .height(river::YEAR_HEIGHT),
                    stack(cards).width(width).height(year.body),
                ]
                .spacing(river::YEAR_GAP),
            );
        }

        scroll(
            container(
                container(content)
                    .width(width + widgets::PAGE_PADDING.x())
                    .padding(widgets::PAGE_PADDING),
            )
            .center_x(Length::Fill),
        )
        .id(SCROLL)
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

/// Where the cards of `entries` lie in a river `width` wide.
fn lay(entries: &[Tile], width: f32) -> river::River {
    let cards: Vec<(i32, Size)> = entries
        .iter()
        .map(|entry| (entry.year, entry.size))
        .collect();
    river::lay_out(&cards, width, COVER_HEIGHT + river::SECTION_GAP)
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

/// The two other pictures of a trip's mosaic, a third and two thirds of the
/// way through it. A mosaic needs both, so a trip with fewer shows its cover
/// alone.
fn mosaic_of(db: &Db, query: &str, cover: Option<AssetId>) -> Vec<Shot> {
    let view = View::library()
        .with_query(Query::parse(query))
        .sorted(Sort::OldestFirst);
    let Ok(count) = db.count(&view) else {
        return Vec::new();
    };
    // Asked for by position: a trip holds hundreds of pictures and the page
    // needs two of them.
    let more: Vec<Shot> = [1, 2]
        .into_iter()
        .filter_map(|third| db.view_id_at(&view, count * third / 3).ok().flatten())
        .filter(|id| Some(*id) != cover)
        .filter_map(|id| shot_of(db, Some(id)))
        .collect();
    if more.len() == 2 { more } else { Vec::new() }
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
    let started = std::time::Instant::now();
    let loaded = build_index(library, keep);
    if let Ok((Index::Moments { entries, .. }, _)) = &loaded {
        tracing::debug!(
            target: "medianest::diag",
            entries = entries.len(),
            took_ms = started.elapsed().as_millis(),
            "home index built"
        );
    }
    loaded
}

fn build_index(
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
            let query_text = query.clone();
            let title = moment_text::trip_title(trip);
            entries.push((
                trip.start_local,
                Tile {
                    year: year_of(trip.start_local),
                    trip: true,
                    size: Size::Large,
                    line: moment_text::card_line(
                        &title,
                        trip.start_local,
                        trip.end_local,
                        trip.item_count,
                    ),
                    set: photos(title.clone(), query),
                    title,
                    cover: shot_of(db, trip.cover),
                    more: mosaic_of(db, &query_text, trip.cover),
                },
            ));
        }
        for moment in moments
            .iter()
            .filter(|moment| moment.trip.is_none() && moment.item_count >= MOMENTS_PAGE_MIN_ITEMS)
        {
            let described = tags_of(&tags, moment.id);
            let title = moment_text::moment_title(moment, described);
            entries.push((
                moment.start_local,
                Tile {
                    year: year_of(moment.start_local),
                    trip: false,
                    size: if moment.kind == MomentKind::DayOut {
                        Size::Wide
                    } else {
                        Size::Small
                    },
                    line: moment_text::card_line(
                        &title,
                        moment.start_local,
                        moment.end_local,
                        moment.item_count,
                    ),
                    set: photos(title.clone(), format!("moment:{}", moment.id)),
                    title,
                    cover: shot_of(db, moment.cover),
                    more: Vec::new(),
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
                let (title, start, end, count, query) = match &found.memory {
                    Memory::Trip(trip) => (
                        moment_text::trip_title(trip),
                        trip.start_local,
                        trip.end_local,
                        trip.item_count,
                        format!("trip:{}", trip.id),
                    ),
                    Memory::Moment(moment) => (
                        moment_text::moment_title(moment, tags_of(&tags, moment.id)),
                        moment.start_local,
                        moment.end_local,
                        moment.item_count,
                        format!("moment:{}", moment.id),
                    ),
                };
                let subtitle = moment_text::card_line(&title, start, end, count);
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
                    .filter(|&at| entries[at].cover.is_some())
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
                    kicker: if entry.trip {
                        format!("A trip from {}", entry.year)
                    } else {
                        format!("A moment from {}", entry.year)
                    },
                    title: entry.title.clone(),
                    subtitle: entry.line.clone(),
                    set: entry.set.clone(),
                    shot: entry.cover,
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
