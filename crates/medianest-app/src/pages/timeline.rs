//! A page of photos in a grid: the Gallery, the Trash, a tag's photos, or
//! any other set the library can find.

use std::sync::Arc;
use std::time::Duration;

use iced::widget::{Space, button, column, container, row, scrollable, stack, text, text_input};
use iced::{Alignment, Element, Length, Padding, Point, Task};
use medianest_service::Library;
use medianest_service::catalog::{Scope, Sort, Tag, TimelineItem, View, flags};
use medianest_service::core::query::Query;
use medianest_service::core::{AssetId, TagId, now_ms};

use iced::keyboard;

use super::{Action, Command, Context};
use crate::actions::Change;
use crate::config::Setting;
use crate::dialogs::Dialog;
use crate::dialogs::date::Date;
use crate::dialogs::export::Export;
use crate::format;
use crate::grid::{Grid, GridEvent, GridState, Sections};
use crate::icons::{self, Icon};
use crate::menu::{Entry, Menu};
use crate::shortcuts::{self, Shortcut};
use crate::system::FileUse;
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind as ButtonKind};

/// How the Gallery is narrowed, chosen above it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Favorites,
    Videos,
    Recent,
}

impl Filter {
    const ALL: [Self; 4] = [Self::All, Self::Favorites, Self::Videos, Self::Recent];
    const RECENT_DAYS: i64 = 30;

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Favorites => "Favorites",
            Self::Videos => "Videos",
            Self::Recent => "Recently Added",
        }
    }

    fn view(self) -> View {
        match self {
            Self::All => View::library(),
            Self::Favorites => View::library().with_query(Query::parse("is:fav")),
            Self::Videos => View::library().with_query(Query::parse("is:video")),
            Self::Recent => View {
                scope: Scope::AddedSince(now_ms() - Self::RECENT_DAYS * 86_400_000),
                query: Query::default(),
                sort: Sort::RecentlyAdded,
            },
        }
    }

    fn empty(self) -> (Icon, &'static str, &'static str) {
        match self {
            Self::All => (
                icons::PHOTO,
                "No Photos Yet",
                "Import photos and videos from a camera, phone or folder to get started.",
            ),
            Self::Favorites => (
                icons::HEART,
                "No Favorites",
                "Mark photos with the heart, or press F, to find them here.",
            ),
            Self::Videos => (icons::VIDEO, "No Videos", "Videos you import appear here."),
            Self::Recent => (
                icons::CLOCK,
                "Nothing Added Recently",
                "Items added in the last 30 days appear here.",
            ),
        }
    }
}

/// Which set of photos the page shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// The whole library, with filters and search.
    Gallery,
    Trash,
    /// The photos of a tag, which can be taken off some of them.
    Tag(TagId),
    /// A fixed set, such as a moment, a place or a folder.
    Fixed,
}

#[derive(Clone, Debug, PartialEq)]
enum Load {
    Loading,
    Ready,
    Failed(String),
}

/// What a reload found.
#[derive(Clone, Debug)]
pub enum Found {
    Items(Arc<Vec<TimelineItem>>, Option<Tag>),
    /// The page's tag was merged or deleted.
    Gone,
}

#[derive(Debug)]
pub struct Timeline {
    kind: Kind,
    title: String,
    /// The page's tag as last loaded, to name and edit it.
    tag: Option<Tag>,
    filter: Filter,
    base: View,
    query: String,
    searching: bool,
    /// Counts keystrokes in the search, so a pause is told from a key since.
    typing: u64,
    /// Words that finish the one being typed, with how many items each finds.
    suggestions: Vec<Suggestion>,
    suggest_generation: u64,
    tips: bool,
    pub grid: GridState,
    load: Load,
    generation: u64,
}

/// A way to finish the word being typed in the search.
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    label: String,
    /// What replaces the word, such as `tag:beach`.
    words: String,
    count: u64,
}

/// The line of suggestions under the search field.
const SUGGESTIONS_HEIGHT: f32 = 30.0;

/// Examples of the search language, with what each finds.
const TIPS: [(&str, &str); 11] = [
    (
        "beach",
        "Words in names, tags, places, cameras and captions",
    ),
    ("tag:family", "Items with a tag"),
    ("place:Lisbon", "Taken in a place"),
    ("2023, july, 2023-07", "Taken in a year, month or day"),
    ("camera:pixel", "Taken with a camera"),
    (
        "is:fav, is:video, is:live",
        "Favorites, videos, Live Photos",
    ),
    ("rating>=4", "Rated four stars or more"),
    ("has:location, is:hidden", "With a location; hidden items"),
    (
        "from:camera, from:chats",
        "Whose: camera, chats, screenshot, download or scan",
    ),
    ("is:trip, is:dayout", "Taken on a trip or a day out"),
    ("-tag:work", "A leading minus leaves out"),
];

/// How long the search field must be still before the photos are searched.
const TYPING_PAUSE: Duration = Duration::from_millis(250);

#[derive(Clone, Debug)]
pub enum Message {
    Loaded(u64, Result<Found, String>),
    Suggested(u64, Vec<Suggestion>),
    /// Use a suggestion, by its place in the list.
    Suggest(usize),
    ToggleTips,
    Command(Command),
    Grid(GridEvent),
    Filter(Filter),
    ToggleSearch,
    /// The search field has been still for [`TYPING_PAUSE`] since this key.
    QueryDue(u64),
    Query(String),
    ZoomIn,
    ZoomOut,
    ToggleSquare,
    ToggleSelect,
    SelectAll,
    /// Applies a change to the selection.
    ToSelection(SelectionChange),
    ShowMenu,
    EditTag,
    MergeTag,
    DeleteTag,
}

/// Changes the selection bar and context menu offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionChange {
    Favorite,
    Unfavorite,
    RotateLeft,
    RotateRight,
    Hide,
    Unhide,
    Trash,
    Restore,
    Forget,
    RemoveTag,
    AddTag,
    ChangeDate,
    Rate(u8),
    Export,
    Copy,
    File(FileUse),
}

impl Timeline {
    #[must_use]
    pub fn new(kind: Kind, title: String, view: View, zoom: usize, square: bool) -> Self {
        let sections = match view.sort {
            Sort::RecentlyAdded => Sections::None,
            _ => Sections::ByDate,
        };
        Self {
            kind,
            title,
            tag: None,
            filter: Filter::All,
            base: view,
            query: String::new(),
            searching: false,
            typing: 0,
            suggestions: Vec::new(),
            suggest_generation: 0,
            tips: false,
            grid: GridState::new(zoom, square, sections),
            load: Load::Loading,
            generation: 0,
        }
    }

    #[must_use]
    pub fn gallery(zoom: usize, square: bool) -> Self {
        Self::new(
            Kind::Gallery,
            "Gallery".to_owned(),
            View::library(),
            zoom,
            square,
        )
    }

    #[must_use]
    pub fn trash(zoom: usize, square: bool) -> Self {
        let view = View {
            scope: Scope::Trash,
            query: Query::default(),
            sort: Sort::NewestFirst,
        };
        Self::new(Kind::Trash, "Trash".to_owned(), view, zoom, square)
    }

    #[must_use]
    pub fn kind(&self) -> &Kind {
        &self.kind
    }

    fn effective_view(&self) -> View {
        let mut view = if self.kind == Kind::Gallery {
            self.filter.view()
        } else {
            self.base.clone()
        };
        for term in Query::parse(&self.query).terms {
            view.query.push(term);
        }
        view
    }

    /// Loads the items again, as after a change in the library.
    /// Looks for ways to finish the word being typed.
    fn suggest(&mut self, library: &Library) -> Task<Message> {
        self.suggest_generation += 1;
        let generation = self.suggest_generation;
        let word = if self.query.ends_with(char::is_whitespace) {
            ""
        } else {
            self.query
                .rsplit(char::is_whitespace)
                .next()
                .unwrap_or_default()
        };
        if word.chars().count() < 2 || word.contains(':') {
            self.suggestions.clear();
            return Task::none();
        }
        let word = word.to_owned();
        Task::perform(
            library.run(move |library| {
                let understanding = library.settings().understand_library;
                library
                    .read(|db| suggestions(db, &word, understanding))
                    .unwrap_or_default()
            }),
            move |found| Message::Suggested(generation, found.unwrap_or_default()),
        )
    }

    pub fn reload(&mut self, library: &Library) -> Task<Message> {
        self.generation += 1;
        let generation = self.generation;
        let mut view = self.effective_view();
        let kind = self.kind.clone();
        let query = self.query.clone();
        Task::perform(
            library.run(move |library| {
                library
                    .read(|db| {
                        // A tag's photos are found by its current name, so the
                        // page follows a rename.
                        let tag = match kind {
                            Kind::Tag(id) => {
                                match db.tags()?.into_iter().find(|tag| tag.id == id) {
                                    Some(tag) => {
                                        view.query = Query::parse(&super::tags::query(&tag.name));
                                        for term in Query::parse(&query).terms {
                                            view.query.push(term);
                                        }
                                        Some(tag)
                                    }
                                    None => return Ok(Found::Gone),
                                }
                            }
                            _ => None,
                        };
                        Ok(Found::Items(Arc::new(db.timeline(&view)?), tag))
                    })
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

    /// Starts searching for `text`.
    pub fn search(&mut self, library: &Library, text: &str) -> Task<Message> {
        self.searching = true;
        self.query = text.to_owned();
        self.reload(library)
    }

    pub fn update(&mut self, library: &Library, message: Message) -> Action<Message> {
        match message {
            Message::Command(command) => Action::Command(command),
            Message::Loaded(generation, result) => {
                if generation != self.generation {
                    return Action::None;
                }
                match result {
                    Ok(Found::Items(items, tag)) => {
                        if let Some(tag) = &tag {
                            self.title.clone_from(&tag.name);
                        }
                        self.tag = tag;
                        self.grid.set_items(items);
                        self.load = Load::Ready;
                    }
                    Ok(Found::Gone) => return Action::Back,
                    Err(error) => self.load = Load::Failed(error),
                }
                Action::None
            }
            Message::Grid(event) => self.grid_event(event),
            Message::Filter(filter) => {
                self.filter = filter;
                self.grid.set_items(Arc::default());
                self.grid.scroll_to_top();
                self.load = Load::Loading;
                Action::Run(self.reload(library))
            }
            Message::ToggleSearch => {
                self.searching = !self.searching;
                self.suggestions.clear();
                self.suggest_generation += 1;
                if self.searching {
                    Action::Run(iced::widget::operation::focus("search"))
                } else if self.query.is_empty() {
                    Action::None
                } else {
                    self.query.clear();
                    Action::Run(self.reload(library))
                }
            }
            Message::Query(query) => {
                self.query = query;
                // The photos are searched once typing pauses; the field and
                // its suggestions follow every key.
                self.typing += 1;
                let typing = self.typing;
                let pause = Task::perform(smol::Timer::after(TYPING_PAUSE), move |_| {
                    Message::QueryDue(typing)
                });
                Action::Run(Task::batch([pause, self.suggest(library)]))
            }
            Message::QueryDue(typing) => {
                if typing == self.typing {
                    Action::Run(self.reload(library))
                } else {
                    Action::None
                }
            }
            Message::Suggested(generation, suggestions) => {
                if generation == self.suggest_generation {
                    self.suggestions = suggestions;
                }
                Action::None
            }
            Message::Suggest(index) => {
                let Some(suggestion) = self.suggestions.get(index) else {
                    return Action::None;
                };
                let typed = self.query.trim_end_matches(|c: char| !c.is_whitespace());
                self.query = format!("{typed}{} ", suggestion.words);
                self.suggestions.clear();
                self.suggest_generation += 1;
                Action::Run(Task::batch([
                    self.reload(library),
                    iced::widget::operation::focus("search"),
                    iced::widget::operation::move_cursor_to_end("search"),
                ]))
            }
            Message::ToggleTips => {
                self.tips = !self.tips;
                Action::None
            }
            Message::ZoomIn => {
                Action::Zoom((self.grid.zoom() + 1).min(crate::grid::ZOOM_SIZES.len() - 1))
            }
            Message::ZoomOut => Action::Zoom(self.grid.zoom().saturating_sub(1)),
            Message::ToggleSquare => {
                Action::Configure(Setting::SquareTiles(!self.grid.is_square()))
            }
            Message::ToggleSelect => {
                let on = !self.grid.is_selection_mode();
                self.grid.set_selection_mode(on);
                Action::None
            }
            Message::SelectAll => {
                self.grid.select_all();
                Action::None
            }
            Message::ToSelection(change) => {
                let ids = self.grid.selection();
                if ids.is_empty() {
                    return Action::None;
                }
                self.selection_change(change, ids)
            }
            Message::ShowMenu => Action::Menu(self.view_menu()),
            Message::EditTag => self.tag.as_ref().map_or(Action::None, |tag| {
                Action::Dialog(Dialog::EditTag(crate::dialogs::tag::Form::edit(tag)))
            }),
            Message::MergeTag => self.tag.clone().map_or(Action::None, |tag| {
                Action::Dialog(Dialog::MergeTag(crate::dialogs::tag::Merge::new(tag)))
            }),
            Message::DeleteTag => self.tag.clone().map_or(Action::None, |tag| {
                Action::Dialog(Dialog::DeleteTag(crate::dialogs::tag::Delete::new(tag)))
            }),
        }
    }

    /// What to do with the chosen items. Items that leave the page with the
    /// change (trashed, hidden, restored) leave the selection with it, so
    /// cancelling a question keeps everything chosen.
    fn selection_change(&mut self, change: SelectionChange, ids: Vec<AssetId>) -> Action<Message> {
        match change {
            SelectionChange::Favorite => Action::Apply(Change::Favorite(ids, true)),
            SelectionChange::Unfavorite => Action::Apply(Change::Favorite(ids, false)),
            SelectionChange::RotateLeft => Action::Apply(Change::Rotate(ids, -90)),
            SelectionChange::RotateRight => Action::Apply(Change::Rotate(ids, 90)),
            SelectionChange::Hide => Action::Apply(Change::Hidden(ids, true)),
            SelectionChange::Rate(stars) => Action::Apply(Change::Rating(ids, stars)),
            SelectionChange::Unhide => Action::Apply(Change::Hidden(ids, false)),
            SelectionChange::Trash => Action::Trash(ids),
            SelectionChange::Restore => Action::Apply(Change::Restore(ids)),
            SelectionChange::Forget => Action::Dialog(Dialog::Forget(ids)),
            SelectionChange::RemoveTag => match self.kind {
                Kind::Tag(tag) => Action::Apply(Change::RemoveTag(ids, tag)),
                _ => Action::None,
            },
            SelectionChange::AddTag => Action::Dialog(Dialog::add_tag(ids)),
            SelectionChange::ChangeDate => {
                let items = self.grid.items();
                let current = ids
                    .first()
                    .and_then(|id| items.iter().find(|item| item.id == *id))
                    .and_then(|item| item.local_ms);
                Action::Dialog(Dialog::Date(Date::new(ids, current)))
            }
            SelectionChange::Export => Action::Dialog(Dialog::Export(Export::new(ids))),
            SelectionChange::Copy => Action::Copy(ids),
            SelectionChange::File(how) => match ids.as_slice() {
                [id] => Action::File(*id, how),
                _ => Action::None,
            },
        }
    }

    fn grid_event(&mut self, event: GridEvent) -> Action<Message> {
        match event {
            GridEvent::Open(index) => Action::Open(self.grid.items(), index),
            GridEvent::Selection => Action::None,
            GridEvent::Zoom(zoom) => Action::Zoom(zoom),
            GridEvent::Delete => {
                let ids = self.grid.selection();
                if self.kind == Kind::Trash {
                    Action::Dialog(Dialog::Forget(ids))
                } else {
                    Action::Trash(ids)
                }
            }
            GridEvent::Escape => {
                if self.searching {
                    self.searching = false;
                    Action::None
                } else {
                    Action::Back
                }
            }
            GridEvent::Menu(index, at) => {
                if let Some(index) = index
                    && let Some(item) = self.grid.item(index)
                    && !self.grid.selection().contains(&item.id)
                {
                    self.grid.clear_selection();
                    self.grid.toggle_index(index);
                }
                // Over empty space with nothing chosen, there is nothing to act on.
                if self.grid.selection_count() == 0 {
                    return Action::None;
                }
                Action::Menu(self.selection_menu(at))
            }
        }
    }

    fn view_menu(&self) -> Menu<Message> {
        let menu = Menu::top_right(vec![
            Entry::new(icons::ZOOM_IN, "Zoom In", Message::ZoomIn),
            Entry::new(icons::ZOOM_OUT, "Zoom Out", Message::ZoomOut),
            Entry::new(icons::GRID, "Square Tiles", Message::ToggleSquare)
                .checked(self.grid.is_square()),
            Entry::new(icons::SELECT, "Select All", Message::SelectAll),
        ]);
        if self.tag.is_some() {
            menu.group(vec![
                Entry::new(icons::EDIT, "Edit Tag…", Message::EditTag),
                Entry::new(icons::TAG, "Merge Into Another Tag…", Message::MergeTag),
                Entry::new(icons::TRASH, "Delete Tag…", Message::DeleteTag).destructive(),
            ])
        } else {
            menu
        }
    }

    fn selection_menu(&self, at: Point) -> Menu<Message> {
        let change = |c| Message::ToSelection(c);
        let mut entries = Vec::new();
        if self.kind == Kind::Trash {
            entries.push(Entry::new(
                icons::RESTORE,
                "Restore",
                change(SelectionChange::Restore),
            ));
            entries.push(
                Entry::new(
                    icons::TRASH,
                    "Remove From Library…",
                    change(SelectionChange::Forget),
                )
                .destructive(),
            );
            return Menu::at(at, entries);
        }
        if self.grid.all_selected_have(flags::FAVORITE) {
            entries.push(Entry::new(
                icons::HEART,
                "Remove From Favorites",
                change(SelectionChange::Unfavorite),
            ));
        } else {
            entries.push(Entry::new(
                icons::HEART_FILLED,
                "Add to Favorites",
                change(SelectionChange::Favorite),
            ));
        }
        entries.push(Entry::new(
            icons::TAG,
            "Add Tag…",
            change(SelectionChange::AddTag),
        ));
        if matches!(self.kind, Kind::Tag(_)) {
            entries.push(Entry::new(
                icons::CLOSE,
                "Remove This Tag",
                change(SelectionChange::RemoveTag),
            ));
        }
        entries.push(Entry::rating(self.grid.common_rating(), |stars| {
            change(SelectionChange::Rate(stars))
        }));
        entries.push(Entry::new(
            icons::CALENDAR,
            "Change Date…",
            change(SelectionChange::ChangeDate),
        ));
        if !self.grid.all_selected_have(flags::VIDEO) {
            entries.push(Entry::new(
                icons::ROTATE,
                "Rotate Right",
                change(SelectionChange::RotateRight),
            ));
        }
        if self.grid.all_selected_have(flags::HIDDEN) {
            entries.push(Entry::new(
                icons::VISIBLE,
                "Show Again",
                change(SelectionChange::Unhide),
            ));
        } else {
            entries.push(Entry::new(
                icons::HIDDEN,
                "Hide",
                change(SelectionChange::Hide),
            ));
        }
        let mut files = vec![
            Entry::new(icons::EXPORT, "Export…", change(SelectionChange::Export)),
            Entry::new(icons::COPY, "Copy", change(SelectionChange::Copy)),
        ];
        if self.grid.selection_count() == 1 {
            files.push(Entry::new(
                icons::FOLDER,
                "Show in Files",
                change(SelectionChange::File(FileUse::Reveal)),
            ));
            files.push(Entry::new(
                icons::OPEN_EXTERNAL,
                "Open in Default App",
                change(SelectionChange::File(FileUse::Open)),
            ));
        }
        Menu::at(at, entries).group(files).group(vec![
            Entry::new(
                icons::TRASH,
                "Move to Trash",
                change(SelectionChange::Trash),
            )
            .destructive(),
        ])
    }

    fn count_text(&self) -> String {
        let items = self.grid.items();
        let videos = items.iter().filter(|item| item.has(flags::VIDEO)).count() as u64;
        format::photos_and_videos(items.len() as u64 - videos, videos)
    }

    /// A shortcut on the selection, from a key no widget used.
    pub fn key(&mut self, event: &keyboard::Event) -> Action<Message> {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
            return Action::None;
        };
        // The grid answers Escape itself while it has the focus; this is
        // the same answer when it does not.
        if *key == keyboard::Key::Named(keyboard::key::Named::Escape) && modifiers.is_empty() {
            if self.grid.is_selection_mode() || self.grid.selection_count() > 0 {
                self.grid.clear_selection();
                self.grid.set_selection_mode(false);
                return Action::None;
            }
            return self.grid_event(GridEvent::Escape);
        }
        let Some(shortcut) = shortcuts::find(shortcuts::Scope::Photos, key, *modifiers) else {
            return Action::None;
        };
        let ids = self.grid.selection();
        if ids.is_empty() {
            return Action::None;
        }
        let trash = self.kind == Kind::Trash;
        let change = match shortcut {
            Shortcut::SelectNone => {
                self.grid.clear_selection();
                return Action::None;
            }
            _ if trash => return Action::None,
            Shortcut::Favorite => {
                if self.grid.all_selected_have(flags::FAVORITE) {
                    SelectionChange::Unfavorite
                } else {
                    SelectionChange::Favorite
                }
            }
            Shortcut::AddTag => SelectionChange::AddTag,
            Shortcut::Rate(stars) => return Action::Apply(Change::Rating(ids, stars)),
            Shortcut::RotateRight => SelectionChange::RotateRight,
            Shortcut::RotateLeft => SelectionChange::RotateLeft,
            Shortcut::Hide => {
                if self.grid.all_selected_have(flags::HIDDEN) {
                    SelectionChange::Unhide
                } else {
                    SelectionChange::Hide
                }
            }
            Shortcut::ChangeDate => SelectionChange::ChangeDate,
            Shortcut::Export => SelectionChange::Export,
            Shortcut::Copy => SelectionChange::Copy,
            _ => return Action::None,
        };
        self.selection_change(change, ids)
    }

    pub fn view<'a>(&'a self, context: Context<'a>) -> Element<'a, Message> {
        let (thumbnails, root) = (context.thumbnails, context.root);
        let selecting = self.grid.is_selection_mode();
        let selected = self.grid.selection_count();
        let title = if selecting {
            widgets::title_block(
                if selected == 0 {
                    "Select Items".to_owned()
                } else {
                    format!("{} selected", format::items(selected as u64))
                },
                None,
            )
        } else {
            widgets::title_block(
                if self.kind == Kind::Gallery && self.filter != Filter::All {
                    self.filter.label().to_owned()
                } else {
                    self.title.clone()
                },
                (self.load == Load::Ready).then(|| self.count_text()),
            )
        };
        let start: Element<'a, Message> = if root {
            Space::new().into()
        } else {
            widgets::icon_button(icons::BACK, "Back", Some(Message::Grid(GridEvent::Escape)))
        };
        let mut end = row![].spacing(space::XS).align_y(Alignment::Center);
        if self.kind == Kind::Gallery {
            end = end.push(widgets::toggle_button(
                icons::SEARCH,
                "Search",
                self.searching,
                Message::ToggleSearch,
            ));
        }
        end = end.push(widgets::toggle_button(
            icons::SELECT,
            if selecting { "Done" } else { "Select" },
            selecting,
            Message::ToggleSelect,
        ));
        end = end.push(widgets::icon_button(
            icons::MORE,
            "View",
            Some(Message::ShowMenu),
        ));

        let mut page = column![widgets::header(start, title, end)];
        if self.kind == Kind::Gallery {
            if self.searching {
                page = page.push(self.search_view());
            }
            let mut chips = row![].spacing(space::S);
            for filter in Filter::ALL {
                chips = chips.push(
                    button(text(filter.label()).size(size::SMALL).font(theme::MEDIUM))
                        .padding(Padding::from([6, 14]))
                        .style(theme::chip(self.filter == filter))
                        .on_press(Message::Filter(filter)),
                );
            }
            page = page.push(container(chips).padding(Padding::from([8, 24])));
        }

        let body: Element<'a, Message> = match &self.load {
            Load::Loading => Space::new().width(Length::Fill).height(Length::Fill).into(),
            Load::Failed(error) => {
                widgets::empty(icons::WARNING, "Could Not Load", error.as_str(), Vec::new())
            }
            Load::Ready if self.grid.len() == 0 => self.empty_view(),
            Load::Ready => Grid::new(&self.grid, thumbnails, Message::Grid).into(),
        };
        page = page.push(body);

        // Always two layers, so the bar coming and going rebuilds nothing.
        let bar: Element<'_, Message> = if self.shows_bar() {
            container(self.selection_bar())
                .width(Length::Fill)
                .height(Length::Fill)
                .align_bottom(Length::Fill)
                .center_x(Length::Fill)
                .padding(space::XL)
                .into()
        } else {
            Space::new().into()
        };
        stack![page, bar].into()
    }

    /// Whether the bar of things to do with the selection floats at the
    /// bottom.
    #[must_use]
    pub fn shows_bar(&self) -> bool {
        self.grid.selection_count() > 0
    }

    /// The search field, with ways to finish the word typed and the tips.
    fn search_view(&self) -> Element<'_, Message> {
        let field = row![
            text_input("Search places, tags, cameras, dates…", &self.query)
                .id("search")
                .on_input(Message::Query)
                .padding(10)
                .size(size::BODY)
                .style(theme::field),
            widgets::toggle_button(icons::HELP, "Search Tips", self.tips, Message::ToggleTips),
        ]
        .spacing(space::S)
        .align_y(Alignment::Center);
        // One line, there even when empty, so the photos below never jump.
        let chips = self
            .suggestions
            .iter()
            .enumerate()
            .map(|(index, suggestion)| {
                button(
                    row![
                        text(suggestion.label.as_str()).size(size::SMALL),
                        widgets::muted(format::number(suggestion.count)).size(size::SMALL),
                    ]
                    .spacing(space::S),
                )
                .padding(Padding::from([5, 12]))
                .style(theme::chip(false))
                .on_press(Message::Suggest(index))
                .into()
            });
        let line = scrollable(row(chips).spacing(space::XS))
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new().width(0).scroller_width(0),
            ))
            .height(SUGGESTIONS_HEIGHT);
        let mut search = column![field, line].spacing(space::S).max_width(720);
        if self.tips {
            let rows = TIPS.iter().map(|(example, meaning)| {
                row![
                    text(*example)
                        .size(size::SMALL)
                        .font(theme::MEDIUM)
                        .width(Length::FillPortion(2)),
                    widgets::muted(*meaning)
                        .size(size::SMALL)
                        .width(Length::FillPortion(3)),
                ]
                .spacing(space::L)
                .into()
            });
            search = search.push(
                container(column(rows).spacing(space::S))
                    .padding(space::L)
                    .width(Length::Fill)
                    .style(theme::surface),
            );
        }
        container(search).padding(Padding::from([0, 24])).into()
    }

    fn empty_view(&self) -> Element<'_, Message> {
        if !self.query.trim().is_empty() {
            return widgets::empty(
                icons::SEARCH,
                "Nothing Found",
                "Try other words, or search for a place, a tag, a camera or a year.",
                Vec::new(),
            );
        }
        match self.kind {
            Kind::Gallery => {
                let (icon, title, description) = self.filter.empty();
                let actions = if self.filter == Filter::All {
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
                    ]
                } else {
                    Vec::new()
                };
                widgets::empty(icon, title, description, actions)
            }
            Kind::Trash => widgets::empty(
                icons::TRASH,
                "Trash Is Empty",
                "Deleted items move to the system trash. You can restore them from here until \
                 the trash is emptied.",
                Vec::new(),
            ),
            Kind::Tag(_) => widgets::empty(
                icons::TAG,
                "No Photos With This Tag",
                "Add the tag to photos from their menu, or press T with photos selected.",
                Vec::new(),
            ),
            Kind::Fixed => widgets::empty(
                icons::MOMENTS,
                "Nothing Here Anymore",
                "The photos here were moved to another day, hidden or deleted.",
                Vec::new(),
            ),
        }
    }

    fn selection_bar(&self) -> Element<'_, Message> {
        let change = |c| Some(Message::ToSelection(c));
        let mut bar = row![].spacing(space::XS).align_y(Alignment::Center);
        if self.kind == Kind::Trash {
            bar = bar
                .push(widgets::text_button(
                    Some(icons::RESTORE),
                    "Restore",
                    change(SelectionChange::Restore),
                    ButtonKind::Secondary,
                ))
                .push(widgets::text_button(
                    Some(icons::TRASH),
                    "Remove…",
                    change(SelectionChange::Forget),
                    ButtonKind::Destructive,
                ));
        } else {
            let favorite = self.grid.all_selected_have(flags::FAVORITE);
            bar = bar
                .push(widgets::icon_button(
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
                    change(if favorite {
                        SelectionChange::Unfavorite
                    } else {
                        SelectionChange::Favorite
                    }),
                ))
                .push(widgets::icon_button(
                    icons::TAG,
                    "Add Tag…",
                    change(SelectionChange::AddTag),
                ))
                .push(widgets::icon_button(
                    icons::TRASH,
                    "Move to Trash",
                    change(SelectionChange::Trash),
                ));
        }
        container(bar)
            .height(widgets::FLOATING_BAR_HEIGHT)
            .padding(Padding::from([6, 10]))
            .center_y(widgets::FLOATING_BAR_HEIGHT)
            .style(theme::floating)
            .into()
    }
}

/// Ways to finish `word`: tags, places and cameras that start with it,
/// where photos came from, and trips and day outs.
fn suggestions(
    db: &medianest_service::catalog::Db,
    word: &str,
    understanding: bool,
) -> medianest_service::catalog::Result<Vec<Suggestion>> {
    let quoted = |value: &str| {
        if value.contains(char::is_whitespace) {
            format!("\"{value}\"")
        } else {
            value.to_owned()
        }
    };
    let mut found = Vec::new();
    for (key, name, facets) in [
        ("tag", "Tag", db.tag_suggestions(word, 4)?),
        ("place", "Place", db.places(word, 4)?),
        ("camera", "Camera", db.cameras(word, 3)?),
    ] {
        found.extend(facets.into_iter().map(|facet| Suggestion {
            label: format!("{name}: {}", facet.value),
            words: format!("{key}:{}", quoted(&facet.value)),
            count: facet.count,
        }));
    }
    let typed = word.to_lowercase();
    let starts = |name: &str| name.to_lowercase().starts_with(&typed);
    for (source, count) in db.source_counts()? {
        let name = crate::moment_text::source_name(source);
        if source != medianest_service::core::AssetSource::Unknown
            && count > 0
            && (starts(source.key()) || starts(name))
        {
            found.push(Suggestion {
                label: format!("From: {name}"),
                words: format!("from:{}", source.key()),
                count,
            });
        }
    }
    if understanding {
        for (words, name) in [("is:trip", "Trips"), ("is:dayout", "Day outs")] {
            let key = &words[3..];
            if starts(key) || starts(name) {
                let count = db.count(&View::library().with_query(Query::parse(words)))?;
                if count > 0 {
                    found.push(Suggestion {
                        label: name.to_owned(),
                        words: words.to_owned(),
                        count,
                    });
                }
            }
        }
    }
    Ok(found)
}
