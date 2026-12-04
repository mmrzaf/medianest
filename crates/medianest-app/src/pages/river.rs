//! The River: the front page of a library. A cover from this day or a
//! random trip or moment, then the moments of your life flowing downward, newest first.
//! A trip is a large mosaic, a day out a wide card and every other moment a
//! small tile, so the size of a card tells how much it mattered.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use medianest_service::catalog::{Db, Sort, View};
use medianest_service::core::query::Query;
use medianest_service::core::{AssetId, MomentId, MomentKind};
use medianest_service::moments::MOMENTS_PAGE_MIN_ITEMS;
use medianest_service::{Event, Library, Memory};

use super::Section;
use super::timeline::{TimelineKind, TimelineOptions, TimelinePage};
use crate::chrome::Chrome;
use crate::context::{Ctx, Destination};
use crate::i18n::{tr, trf};
use crate::moment_text;
use crate::textures::{self, Pixels};
use crate::tile::{self, GAP, Tile};
use crate::util::{self, Debounce};

const COLUMNS: i32 = 4;
const ROW_HEIGHT: i32 = 170;
const HERO_HEIGHT: i32 = 360;
/// How far from the end of the page the next year is prepared.
const LOOKAHEAD: f64 = 900.0;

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
    fn span(self) -> (i32, i32) {
        match self {
            Self::Large => (2, 2),
            Self::Wide => (2, 1),
            Self::Small => (1, 1),
        }
    }
}

/// One trip or moment in the river.
#[derive(Clone)]
struct Entry {
    year: i32,
    size: Size,
    title: String,
    subtitle: String,
    /// What a small card says under its title, shorter than `subtitle`.
    caption: String,
    target: Destination,
    cover: Option<AssetId>,
    /// The query that finds its photos, for the pictures of a mosaic.
    query: String,
}

struct Cover {
    kicker: String,
    title: String,
    subtitle: String,
    target: Destination,
    pixels: Option<Pixels>,
}

enum Index {
    /// No photos at all.
    Empty,
    /// Moments are turned off, or none exist yet.
    NoMoments { understanding: bool },
    Moments {
        cover: Cover,
        entries: Vec<Entry>,
        /// The query of the entry chosen at random for the cover, if the
        /// cover is one, so that it can stay while the page reloads.
        chosen: Option<String>,
    },
}

pub struct RiverPage {
    this: std::rc::Weak<Self>,
    ctx: Rc<Ctx>,
    nav: adw::NavigationView,
    stack: gtk::Stack,
    notice: adw::StatusPage,
    scroller: gtk::ScrolledWindow,
    cover_slot: gtk::Box,
    years: gtk::Box,
    entries: RefCell<Rc<Vec<Entry>>>,
    /// How many entries have been given a card.
    built: Cell<usize>,
    building: Cell<bool>,
    /// Bumped on every reload so that late answers are dropped.
    generation: Cell<u64>,
    stale: Cell<bool>,
    debounce: Debounce,
    /// The entry that is the cover, when no memory is: chosen once, so that
    /// the cover does not change whenever the library does.
    chosen: RefCell<Option<String>>,
}

impl RiverPage {
    pub fn new(ctx: Rc<Ctx>, chrome: &Chrome) -> Rc<Self> {
        let header = adw::HeaderBar::builder()
            .title_widget(&adw::WindowTitle::new(
                &crate::library_view::library_title(&ctx),
                "",
            ))
            .css_classes(["flat"])
            .build();
        chrome.dress(&header);

        let cover_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let years = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(28)
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(28)
            .margin_top(6)
            .margin_bottom(96)
            .margin_start(18)
            .margin_end(18)
            .build();
        content.append(&cover_slot);
        content.append(&years);
        let clamp = adw::Clamp::builder()
            .maximum_size(1180)
            .child(&content)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .vexpand(true)
            .build();
        let notice = adw::StatusPage::builder().vexpand(true).build();
        let loading = adw::Spinner::builder()
            .width_request(32)
            .height_request(32)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        stack.add_named(&loading, Some("loading"));
        stack.add_named(&scroller, Some("river"));
        stack.add_named(&notice, Some("notice"));

        let overlay = gtk::Overlay::builder().child(&stack).build();
        overlay.add_overlay(&dock());

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&overlay));
        let root = adw::NavigationPage::builder()
            .title(tr("Home"))
            .tag("river")
            .child(&toolbar)
            .build();
        let nav = adw::NavigationView::new();
        nav.add(&root);

        let this = Rc::new_cyclic(|weak| Self {
            this: weak.clone(),
            ctx,
            nav,
            stack,
            notice,
            scroller,
            cover_slot,
            years,
            entries: RefCell::default(),
            built: Cell::new(0),
            building: Cell::new(false),
            generation: Cell::new(0),
            stale: Cell::new(true),
            debounce: Debounce::new(400),
            chosen: RefCell::default(),
        });
        let weak = this.this.clone();
        this.scroller.vadjustment().connect_value_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.build_more();
            }
        });
        this
    }

    fn reload(&self) {
        self.stale.set(false);
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let ctx = Rc::clone(&self.ctx);
        let weak = self.this.clone();
        let keep = self.chosen.borrow().clone();
        util::spawn(async move {
            let index = ctx.call(move |library| load_index(library, keep)).await;
            let Some(this) = weak.upgrade() else { return };
            if this.generation.get() != generation {
                return;
            }
            match index {
                Ok(index) => this.show_index(index),
                Err(error) => ctx.error(&tr("Could not load the library"), &error),
            }
        });
    }

    fn show_index(&self, index: Index) {
        while let Some(child) = self.cover_slot.first_child() {
            self.cover_slot.remove(&child);
        }
        while let Some(child) = self.years.first_child() {
            self.years.remove(&child);
        }
        self.built.set(0);
        self.building.set(false);
        self.entries.replace(Rc::default());
        match index {
            Index::Empty => self.say(
                "image-x-generic-symbolic",
                &tr("No Photos Yet"),
                &tr("Import photos and videos from a camera, phone or folder to get started."),
                &[("win.import", tr("_Import…"), true), ("win.add-folder", tr("_Add a Folder…"), false)],
            ),
            Index::NoMoments { understanding: false } => self.say(
                "mn-moments-symbolic",
                &tr("Your Life, as Moments"),
                &tr("Turn on Understand my library in Preferences and MediaNest groups your photos into trips and moments here."),
                &[("win.preferences", tr("_Preferences"), true), ("win.go-photos", tr("Open the _Gallery"), false)],
            ),
            Index::NoMoments { understanding: true } => self.say(
                "mn-moments-symbolic",
                &tr("Getting to Know Your Library"),
                &tr("Moments appear here once MediaNest has looked at where and when your photos were taken."),
                &[("win.go-photos", tr("Open the _Gallery"), true)],
            ),
            Index::Moments {
                cover,
                entries,
                chosen,
            } => {
                self.chosen.replace(chosen);
                self.cover_slot.append(&self.cover(&cover));
                self.entries.replace(Rc::new(entries));
                self.stack.set_visible_child_name("river");
                self.scroller.vadjustment().set_value(0.0);
                self.build_more();
            }
        }
    }

    fn say(&self, icon: &str, title: &str, description: &str, buttons: &[(&str, String, bool)]) {
        self.notice.set_icon_name(Some(icon));
        self.notice.set_title(title);
        self.notice.set_description(Some(description));
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .halign(gtk::Align::Center)
            .build();
        for (action, label, primary) in buttons {
            column.append(
                &gtk::Button::builder()
                    .label(label)
                    .use_underline(true)
                    .action_name(*action)
                    .css_classes(if *primary {
                        vec!["pill", "suggested-action"]
                    } else {
                        vec!["pill"]
                    })
                    .build(),
            );
        }
        self.notice.set_child(Some(&column));
        self.stack.set_visible_child_name("notice");
    }

    /// Gives the next year its cards when the reader is nearing the end.
    fn build_more(&self) {
        let entries = Rc::clone(&self.entries.borrow());
        let start = self.built.get();
        if self.building.get() || start >= entries.len() {
            return;
        }
        let adjustment = self.scroller.vadjustment();
        let remaining = adjustment.upper() - adjustment.value() - adjustment.page_size();
        if start > 0 && remaining > LOOKAHEAD {
            return;
        }
        let year = entries[start].year;
        let end = start
            + entries[start..]
                .iter()
                .take_while(|entry| entry.year == year)
                .count();
        self.building.set(true);
        let generation = self.generation.get();
        let batch: Vec<Entry> = entries[start..end].to_vec();
        let ctx = Rc::clone(&self.ctx);
        let weak = self.this.clone();
        util::spawn(async move {
            let tiles = ctx.call(move |library| load_tiles(library, &batch)).await;
            let Some(this) = weak.upgrade() else { return };
            if this.generation.get() != generation {
                return;
            }
            this.building.set(false);
            match tiles {
                Ok(tiles) => {
                    this.years
                        .append(&this.year(year, &entries[start..end], tiles));
                    this.built.set(end);
                    // A short page has nothing to scroll, so ask for more now.
                    let weak = this.this.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(this) = weak.upgrade() {
                            this.build_more();
                        }
                    });
                }
                Err(error) => ctx.error(&tr("Could not load the library"), &error),
            }
        });
    }

    fn cover(&self, cover: &Cover) -> gtk::Widget {
        let textures: Vec<gdk::Texture> = cover
            .pixels
            .clone()
            .map(Pixels::texture)
            .into_iter()
            .collect();
        let picture = tile::pictures(&textures, HERO_HEIGHT);
        picture.add_css_class("river-cover");
        let kicker = gtk::Label::builder()
            .label(&cover.kicker)
            .xalign(0.0)
            .css_classes(["caption-heading", "river-kicker"])
            .build();
        let title = gtk::Label::builder()
            .label(&cover.title)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["title-1"])
            .build();
        let subtitle = gtk::Label::builder()
            .label(&cover.subtitle)
            .xalign(0.0)
            .css_classes(["tile-subtitle"])
            .build();
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .valign(gtk::Align::End)
            .css_classes(["tile-scrim", "river-cover-scrim"])
            .build();
        text.append(&kicker);
        text.append(&title);
        text.append(&subtitle);
        let overlay = gtk::Overlay::builder().child(&picture).build();
        overlay.add_overlay(&text);
        let button = gtk::Button::builder()
            .child(&overlay)
            .css_classes(["flat", "tile"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&format!(
            "{}: {}",
            cover.kicker, cover.title
        ))]);
        self.open_on_click(&button, cover.target.clone());
        button.upcast()
    }

    /// A year: its number, then its cards packed into a grid.
    fn year(&self, year: i32, entries: &[Entry], tiles: Vec<Vec<gdk::Texture>>) -> gtk::Widget {
        let heading = gtk::Label::builder()
            .label(if year > 0 {
                year.to_string()
            } else {
                tr("Undated")
            })
            .xalign(0.0)
            .css_classes(["river-year"])
            .build();
        let grid = gtk::Grid::builder()
            .column_spacing(GAP)
            .row_spacing(GAP)
            .column_homogeneous(true)
            .build();
        let spans: Vec<(i32, i32)> = entries.iter().map(|entry| entry.size.span()).collect();
        for ((entry, textures), (column, row)) in
            entries.iter().zip(tiles).zip(pack(&spans, COLUMNS))
        {
            let (width, height) = entry.size.span();
            grid.attach(&self.tile(entry, &textures), column, row, width, height);
        }
        let section = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();
        section.append(&heading);
        section.append(&grid);
        section.upcast()
    }

    fn tile(&self, entry: &Entry, textures: &[gdk::Texture]) -> gtk::Widget {
        let (_, rows) = entry.size.span();
        let button = Tile {
            textures,
            title: &entry.title,
            subtitle: if entry.size == Size::Small {
                &entry.caption
            } else {
                &entry.subtitle
            },
            height: rows * ROW_HEIGHT + (rows - 1) * GAP,
            placeholder_icon: Some("mn-moments-symbolic"),
            badge: None,
            small: entry.size == Size::Small,
        }
        .build();
        self.open_on_click(&button, entry.target.clone());
        button.upcast()
    }

    fn open_on_click(&self, button: &gtk::Button, target: Destination) {
        let ctx = Rc::clone(&self.ctx);
        button.connect_clicked(move |_| ctx.go(target.clone()));
    }

    fn push_grid(&self, title: String, query: String) {
        let page = TimelinePage::new(
            Rc::clone(&self.ctx),
            TimelineOptions {
                title,
                view: View::library()
                    .with_query(Query::parse(&query))
                    .sorted(Sort::OldestFirst),
                kind: TimelineKind::Filtered,
                searchable: false,
                empty_icon: "mn-moments-symbolic",
                empty_title: tr("Nothing Here Anymore"),
                empty_description: tr(
                    "The photos of this moment were moved to another day, hidden or deleted.",
                ),
            },
        );
        self.nav.pop_to_tag("river");
        self.nav.push(&page.navigation_page());
    }
}

/// The floating buttons over the river.
fn dock() -> gtk::Widget {
    let dock = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .margin_end(22)
        .margin_bottom(22)
        .build();
    for (icon, action, tip) in [
        ("mn-map-symbolic", "win.go-places", tr("Map")),
        (
            "image-x-generic-symbolic",
            "win.go-photos",
            tr("Gallery and Search"),
        ),
    ] {
        dock.append(
            &gtk::Button::builder()
                .icon_name(icon)
                .action_name(action)
                .tooltip_text(tip)
                .css_classes(["circular", "osd", "river-dock-button"])
                .build(),
        );
    }
    dock.upcast()
}

/// Places cards of the given `(width, height)` in a grid `columns` wide, each
/// in the first free spot from the top, and returns their `(column, row)`.
fn pack(spans: &[(i32, i32)], columns: i32) -> Vec<(i32, i32)> {
    let mut taken: Vec<Vec<bool>> = Vec::new();
    spans
        .iter()
        .map(|&(width, height)| {
            let width = width.min(columns);
            let mut row = 0;
            loop {
                while taken.len() < (row + height) as usize {
                    taken.push(vec![false; columns as usize]);
                }
                let free = (0..=columns - width).find(|&column| {
                    (row..row + height)
                        .all(|r| (column..column + width).all(|c| !taken[r as usize][c as usize]))
                });
                if let Some(column) = free {
                    for r in row..row + height {
                        for c in column..column + width {
                            taken[r as usize][c as usize] = true;
                        }
                    }
                    return (column, row);
                }
                row += 1;
            }
        })
        .collect()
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

/// A thumbnail of `id`, decoded and ready to become a texture.
fn thumbnail(library: &Library, id: Option<AssetId>) -> Option<Pixels> {
    let id = id?;
    let asset = library.read(|db| db.asset(id)).ok()?;
    textures::decode_jpeg(&library.thumbnail_path(asset.uuid)).ok()
}

/// What the page needs before it can draw anything: the cover, and every
/// trip and moment, newest first, without their pictures.
fn load_index(library: &Library, keep: Option<String>) -> medianest_service::Result<Index> {
    let stats = library.read(Db::stats)?;
    if stats.assets.saturating_sub(stats.trashed) == 0 {
        return Ok(Index::Empty);
    }
    let understanding = library.settings().understand_library;
    if !understanding {
        return Ok(Index::NoMoments { understanding });
    }
    let (trips, moments) = library.read(|db| Ok((db.trips()?, db.moments()?)))?;
    let tags: HashMap<MomentId, Vec<String>> = library.read(Db::moment_tags)?;

    let mut entries: Vec<(i64, Entry)> = Vec::new();
    for trip in &trips {
        entries.push((
            trip.start_local,
            Entry {
                year: year_of(trip.start_local),
                size: Size::Large,
                title: moment_text::trip_title(trip),
                subtitle: moment_text::subtitle(trip.start_local, trip.end_local, trip.item_count),
                caption: String::new(),
                target: Destination::Trip(trip.id),
                cover: trip.cover,
                query: format!("trip:{}", trip.id),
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
            subtitle = format!("{} · {}", shown.join(", "), subtitle);
        }
        entries.push((
            moment.start_local,
            Entry {
                year: year_of(moment.start_local),
                size: if moment.kind == MomentKind::DayOut {
                    Size::Wide
                } else {
                    Size::Small
                },
                title,
                subtitle,
                caption: moment_text::caption(moment.start_local, moment.end_local),
                target: Destination::Moment(moment.id),
                cover: moment.cover,
                query: format!("moment:{}", moment.id),
            },
        ));
    }
    if entries.is_empty() {
        return Ok(Index::NoMoments { understanding });
    }
    entries.sort_by_key(|(start, _)| std::cmp::Reverse(*start));
    let entries: Vec<Entry> = entries.into_iter().map(|(_, entry)| entry).collect();

    let today = chrono::Local::now().date_naive();
    let mut chosen = None;
    let cover = match library.on_this_day(today)? {
        Some(found) => {
            let (title, subtitle, target) = match &found.memory {
                Memory::Trip(trip) => (
                    moment_text::trip_title(trip),
                    moment_text::subtitle(trip.start_local, trip.end_local, trip.item_count),
                    Destination::Trip(trip.id),
                ),
                Memory::Moment(moment) => (
                    moment_text::moment_title(moment, tags_of(&tags, moment.id)),
                    moment_text::subtitle(moment.start_local, moment.end_local, moment.item_count),
                    Destination::Moment(moment.id),
                ),
            };
            Cover {
                kicker: format!(
                    "{} · {}",
                    tr("On this day"),
                    moment_text::years_ago(found.years_ago)
                ),
                title,
                subtitle,
                target,
                pixels: thumbnail(library, found.memory.cover()),
            }
        }
        // Otherwise one of the moments, or trips, picked at random.
        None => {
            let shown: Vec<usize> = (0..entries.len())
                .filter(|&at| entries[at].cover.is_some())
                .collect();
            let kept = shown
                .iter()
                .copied()
                .find(|&at| keep.as_deref() == Some(entries[at].query.as_str()));
            let at = kept.unwrap_or_else(|| {
                let draw = glib::random_int_range(0, i32::try_from(shown.len()).unwrap_or(1));
                shown
                    .get(usize::try_from(draw).unwrap_or(0))
                    .copied()
                    .unwrap_or(0)
            });
            let entry = &entries[at];
            chosen = Some(entry.query.clone());
            let year = entry.year.to_string();
            Cover {
                kicker: if entry.size == Size::Large {
                    trf("A trip from {}", &[&year])
                } else {
                    trf("A moment from {}", &[&year])
                },
                title: entry.title.clone(),
                subtitle: entry.subtitle.clone(),
                target: entry.target.clone(),
                pixels: thumbnail(library, entry.cover),
            }
        }
    };
    Ok(Index::Moments {
        cover,
        entries,
        chosen,
    })
}

/// The pictures of a year of cards: one each, three for a trip.
fn load_tiles(
    library: &Library,
    entries: &[Entry],
) -> medianest_service::Result<Vec<Vec<gdk::Texture>>> {
    entries
        .iter()
        .map(|entry| {
            let mut textures: Vec<gdk::Texture> = thumbnail(library, entry.cover)
                .into_iter()
                .map(Pixels::texture)
                .collect();
            if entry.size == Size::Large && !textures.is_empty() {
                let view = View::library()
                    .with_query(Query::parse(&entry.query))
                    .sorted(Sort::OldestFirst);
                let items = library.read(|db| db.timeline(&view))?;
                for third in [1, 2] {
                    let Some(item) = items.get(items.len() * third / 3) else {
                        continue;
                    };
                    if Some(item.id) == entry.cover {
                        continue;
                    }
                    if let Ok(pixels) = textures::decode_jpeg(&library.thumbnail_path(item.uuid)) {
                        textures.push(pixels.texture());
                    }
                }
                // A mosaic needs all three; otherwise the cover stands alone.
                textures.truncate(if textures.len() >= 3 { 3 } else { 1 });
            }
            Ok(textures)
        })
        .collect()
}

impl Section for RiverPage {
    fn widget(&self) -> gtk::Widget {
        self.nav.clone().upcast()
    }

    fn shown(&self) {
        if self.stale.get() {
            self.reload();
        }
    }

    fn event(&self, event: &Event, visible: bool) {
        if !matches!(
            event,
            Event::ContentChanged | Event::AssetsChanged(_) | Event::MomentsChanged
        ) {
            return;
        }
        self.stale.set(true);
        if visible {
            let weak = self.this.clone();
            self.debounce.call(move || {
                if let Some(this) = weak.upgrade() {
                    this.reload();
                }
            });
        }
    }

    fn open(&self, destination: &Destination) {
        let ctx = Rc::clone(&self.ctx);
        let weak = self.this.clone();
        match *destination {
            Destination::Moment(id) => util::spawn(async move {
                let found = ctx
                    .call(move |library| {
                        library.read(|db| {
                            let tags = db.moment_tags()?.remove(&id).unwrap_or_default();
                            Ok((db.moment(id)?, tags))
                        })
                    })
                    .await;
                if let (Ok((moment, tags)), Some(this)) = (found, weak.upgrade()) {
                    this.push_grid(
                        moment_text::moment_title(&moment, &tags),
                        format!("moment:{id}"),
                    );
                }
            }),
            Destination::Trip(id) => util::spawn(async move {
                if let Ok(trip) = ctx
                    .call(move |library| library.read(|db| db.trip(id)))
                    .await
                {
                    if let Some(this) = weak.upgrade() {
                        this.push_grid(moment_text::trip_title(&trip), format!("trip:{id}"));
                    }
                }
            }),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::pack;

    #[test]
    fn cards_fill_the_first_free_spot() {
        // A large card, then small ones beside it, then a wide card below.
        let spots = pack(&[(2, 2), (1, 1), (1, 1), (1, 1), (1, 1), (2, 1)], 4);
        assert_eq!(spots, [(0, 0), (2, 0), (3, 0), (2, 1), (3, 1), (0, 2)]);
    }

    #[test]
    fn a_wide_card_waits_for_a_row_it_fits_in() {
        let spots = pack(&[(1, 1), (1, 1), (1, 1), (2, 1), (1, 1)], 4);
        assert_eq!(spots, [(0, 0), (1, 0), (2, 0), (0, 1), (3, 0)]);
    }
}
