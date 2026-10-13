//! Moments: trips as large cards and the other moments as rows, grouped by
//! year, newest first.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use medianest_service::Event;
use medianest_service::catalog::{Moment, Sort, Trip, View};
use medianest_service::core::query::Query;
use medianest_service::core::{AssetId, AssetUuid, MomentId};
use medianest_service::moments::MOMENTS_PAGE_MIN_ITEMS;

use super::Section;
use super::timeline::{TimelineKind, TimelineOptions, TimelinePage};
use crate::context::{Ctx, Destination};
use crate::i18n::{tr, trn};
use crate::moment_text;
use crate::thumb::Thumb;
use crate::util::{self, Debounce};

const TRIP_COVER: i32 = 200;
const ROW_COVER: i32 = 48;

/// One line of the list.
enum Row {
    Year(i32),
    Trips(Vec<Trip>),
    Moment(Moment),
}

/// Everything the page shows, as loaded from the library.
#[derive(Default)]
struct Loaded {
    trips: Vec<Trip>,
    /// Moments outside trips, newest first.
    moments: Vec<Moment>,
    covers: HashMap<AssetId, AssetUuid>,
    /// What most photos of each moment show.
    labels: HashMap<MomentId, Vec<String>>,
}

fn year_of(local_ms: i64) -> i32 {
    medianest_service::core::naive_from_local_ms(local_ms).map_or(0, |time| {
        use chrono::Datelike;
        time.year()
    })
}

pub struct MomentsPage {
    this: std::rc::Weak<Self>,
    ctx: Rc<Ctx>,
    nav: adw::NavigationView,
    stack: gtk::Stack,
    empty: adw::StatusPage,
    store: gio::ListStore,
    show_all: gtk::ToggleButton,
    loaded: RefCell<Rc<Loaded>>,
    /// Covers on screen, waiting for their thumbnails.
    waiting: RefCell<Vec<(glib::WeakRef<Thumb>, AssetId, AssetUuid)>>,
    building: Cell<bool>,
    stale: Cell<bool>,
    debounce: Debounce,
    want_debounce: Debounce,
}

impl MomentsPage {
    pub fn new(ctx: Rc<Ctx>, toggle: gtk::ToggleButton) -> Rc<Self> {
        let show_all = gtk::ToggleButton::builder()
            .label(tr("Show _All"))
            .use_underline(true)
            .tooltip_text(tr("Show moments with only a few photos too"))
            .build();
        let header = adw::HeaderBar::new();
        header.pack_start(&toggle);
        header.pack_end(&show_all);

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let factory = gtk::SignalListItemFactory::new();
        let list = gtk::ListView::builder()
            .model(&gtk::NoSelection::new(Some(store.clone())))
            .factory(&factory)
            .single_click_activate(true)
            .css_classes(["moments-list"])
            .build();
        let clamp = adw::ClampScrollable::builder()
            .maximum_size(960)
            .child(&list)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .vexpand(true)
            .build();
        let empty = adw::StatusPage::builder()
            .icon_name("mn-moments-symbolic")
            .vexpand(true)
            .build();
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
        stack.add_named(&scroller, Some("list"));
        stack.add_named(&empty, Some("empty"));
        stack.set_visible_child_name("loading");

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&stack));
        let root = adw::NavigationPage::builder()
            .title(tr("Moments"))
            .tag("moments")
            .child(&toolbar)
            .build();
        let nav = adw::NavigationView::new();
        nav.add(&root);

        let this = Rc::new_cyclic(|weak| Self {
            this: weak.clone(),
            ctx,
            nav,
            stack,
            empty,
            store,
            show_all,
            loaded: RefCell::default(),
            waiting: RefCell::default(),
            building: Cell::new(false),
            stale: Cell::new(true),
            debounce: Debounce::new(300),
            want_debounce: Debounce::new(60),
        });
        this.setup(&factory, &list);
        this
    }

    fn setup(&self, factory: &gtk::SignalListItemFactory, list: &gtk::ListView) {
        factory.connect_setup(|_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                item.set_child(Some(&adw::Bin::new()));
            }
        });
        let weak = self.this.clone();
        factory.connect_bind(move |_, item| {
            let (Some(this), Some(item)) = (weak.upgrade(), item.downcast_ref::<gtk::ListItem>())
            else {
                return;
            };
            let (Some(object), Some(bin)) = (
                item.item().and_downcast::<glib::BoxedAnyObject>(),
                item.child().and_downcast::<adw::Bin>(),
            ) else {
                return;
            };
            let row = object.borrow::<Row>();
            item.set_activatable(matches!(*row, Row::Moment(_)));
            bin.set_child(Some(&this.row_widget(&row)));
        });
        factory.connect_unbind(|_, item| {
            if let Some(bin) = item
                .downcast_ref::<gtk::ListItem>()
                .and_then(|item| item.child().and_downcast::<adw::Bin>())
            {
                bin.set_child(None::<&gtk::Widget>);
            }
        });
        let weak = self.this.clone();
        list.connect_activate(move |list, position| {
            let Some(this) = weak.upgrade() else { return };
            let Some(object) = list
                .model()
                .and_then(|model| model.item(position))
                .and_downcast::<glib::BoxedAnyObject>()
            else {
                return;
            };
            if let Row::Moment(moment) = &*object.borrow::<Row>() {
                this.open_moment(moment);
            }
        });
        let weak = self.this.clone();
        self.show_all.connect_toggled(move |_| {
            if let Some(this) = weak.upgrade() {
                this.fill();
            }
        });
        let weak = self.this.clone();
        self.ctx.loader.connect_loaded(move || {
            if let Some(this) = weak.upgrade() {
                this.refresh_covers();
            }
        });
    }

    fn reload(&self) {
        self.stale.set(false);
        let ctx = Rc::clone(&self.ctx);
        let weak = self.this.clone();
        util::spawn(async move {
            let loaded = ctx
                .call(|library| {
                    let (trips, moments) = library.read(|db| Ok((db.trips()?, db.moments()?)))?;
                    let moments: Vec<Moment> =
                        moments.into_iter().filter(|m| m.trip.is_none()).collect();
                    let covers: Vec<AssetId> = trips
                        .iter()
                        .filter_map(|trip| trip.cover)
                        .chain(moments.iter().filter_map(|moment| moment.cover))
                        .collect();
                    let covers = library
                        .read(|db| db.assets(&covers))?
                        .into_iter()
                        .map(|asset| (asset.id, asset.uuid))
                        .collect();
                    let labels = if library.settings().understand_library {
                        library.read(|db| db.moment_labels())?
                    } else {
                        HashMap::new()
                    };
                    let building = library
                        .jobs()
                        .iter()
                        .any(|job| job.kind == "moments" && !job.state.is_finished());
                    Ok((
                        Loaded {
                            trips,
                            moments,
                            covers,
                            labels,
                        },
                        building,
                    ))
                })
                .await;
            let Some(this) = weak.upgrade() else { return };
            match loaded {
                Ok((loaded, building)) => {
                    this.building.set(building);
                    *this.loaded.borrow_mut() = Rc::new(loaded);
                    this.fill();
                }
                Err(error) => this.ctx.error(&tr("Could not load moments"), &error),
            }
        });
    }

    /// Lays out what was loaded, honouring “Show All”.
    fn fill(&self) {
        let loaded = Rc::clone(&self.loaded.borrow());
        let show_all = self.show_all.is_active();
        let mut years: BTreeMap<i32, (Vec<Trip>, Vec<Moment>)> = BTreeMap::new();
        for trip in &loaded.trips {
            years
                .entry(year_of(trip.start_local))
                .or_default()
                .0
                .push(trip.clone());
        }
        let mut hidden = 0u64;
        for moment in &loaded.moments {
            if show_all || moment.item_count >= MOMENTS_PAGE_MIN_ITEMS {
                years
                    .entry(year_of(moment.start_local))
                    .or_default()
                    .1
                    .push(moment.clone());
            } else {
                hidden += 1;
            }
        }
        let mut rows: Vec<glib::BoxedAnyObject> = Vec::new();
        for (year, (trips, moments)) in years.into_iter().rev() {
            rows.push(glib::BoxedAnyObject::new(Row::Year(year)));
            if !trips.is_empty() {
                rows.push(glib::BoxedAnyObject::new(Row::Trips(trips)));
            }
            rows.extend(
                moments
                    .into_iter()
                    .map(|moment| glib::BoxedAnyObject::new(Row::Moment(moment))),
            );
        }
        self.waiting.borrow_mut().clear();
        self.store.splice(0, self.store.n_items(), &rows);
        self.show_all.set_visible(hidden > 0 || show_all);
        self.show_all.set_tooltip_text(Some(&trn(
            "Show {} moment with only a few photos",
            "Show {} moments with only a few photos",
            hidden,
        )));
        if !rows.is_empty() {
            self.stack.set_visible_child_name("list");
            return;
        }
        let nothing_at_all = loaded.trips.is_empty() && loaded.moments.is_empty();
        if nothing_at_all && self.building.get() {
            self.empty.set_icon_name(None);
            self.empty
                .set_paintable(Some(&adw::SpinnerPaintable::new(Some(&self.empty))));
            self.empty.set_title(&tr("Getting to Know Your Library"));
            self.empty.set_description(Some(&tr(
                "Photos are being grouped into moments and trips on this computer. \
                 This takes a while the first time.",
            )));
        } else {
            self.empty.set_paintable(None::<&gtk::gdk::Paintable>);
            self.empty.set_icon_name(Some("mn-moments-symbolic"));
            self.empty.set_title(&tr("No Moments Yet"));
            self.empty.set_description(Some(&if nothing_at_all {
                tr("Photos and videos with a date are grouped into moments as they arrive.")
            } else {
                tr("So far every moment has only a few photos. Choose “Show All” to see them.")
            }));
        }
        self.stack.set_visible_child_name("empty");
    }

    fn row_widget(&self, row: &Row) -> gtk::Widget {
        match row {
            Row::Year(year) => gtk::Label::builder()
                .label(year.to_string())
                .xalign(0.0)
                .css_classes(["title-2"])
                .margin_top(24)
                .margin_bottom(6)
                .margin_start(12)
                .margin_end(12)
                .build()
                .upcast(),
            Row::Trips(trips) => {
                let flow = gtk::FlowBox::builder()
                    .selection_mode(gtk::SelectionMode::None)
                    .homogeneous(true)
                    .column_spacing(12)
                    .row_spacing(12)
                    .min_children_per_line(1)
                    .max_children_per_line(4)
                    .margin_start(6)
                    .margin_end(6)
                    .margin_bottom(12)
                    .build();
                for trip in trips {
                    flow.append(&self.trip_card(trip));
                }
                flow.upcast()
            }
            Row::Moment(moment) => self.moment_row(moment),
        }
    }

    fn cover(&self, size: i32, radius: f32, cover: Option<AssetId>) -> Thumb {
        let thumb = Thumb::new(size, radius);
        let uuid =
            cover.and_then(|id| self.loaded.borrow().covers.get(&id).map(|uuid| (id, *uuid)));
        if let Some((id, uuid)) = uuid {
            match self.ctx.loader.get(uuid) {
                Some(texture) => thumb.set_texture(Some(&texture)),
                None => {
                    self.waiting
                        .borrow_mut()
                        .push((thumb.downgrade(), id, uuid));
                    self.want_covers();
                }
            }
        }
        thumb
    }

    fn trip_card(&self, trip: &Trip) -> gtk::Widget {
        let picture = self.cover(TRIP_COVER, 12.0, trip.cover);
        picture.add_css_class("album-cover");
        let frame = gtk::Overlay::builder().child(&picture).build();
        let badge = gtk::Label::builder()
            .label(tr("Trip"))
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .margin_top(8)
            .margin_start(8)
            .css_classes(["osd", "trip-badge"])
            .build();
        frame.add_overlay(&badge);
        let title = moment_text::trip_title(trip);
        let subtitle = moment_text::subtitle(trip.start_local, trip.end_local, trip.item_count);
        let name = gtk::Label::builder()
            .label(&title)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(22)
            .css_classes(["heading"])
            .build();
        let detail = gtk::Label::builder()
            .label(&subtitle)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        content.append(&frame);
        content.append(&name);
        content.append(&detail);
        let button = gtk::Button::builder()
            .child(&content)
            .css_classes(["flat", "album-card"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&format!(
            "{title}, {subtitle}"
        ))]);
        let weak = self.this.clone();
        let trip = trip.clone();
        button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.open_trip(&trip);
            }
        });
        button.upcast()
    }

    fn moment_row(&self, moment: &Moment) -> gtk::Widget {
        let picture = self.cover(ROW_COVER, 8.0, moment.cover);
        let title = moment_text::moment_title(moment);
        let mut subtitle =
            moment_text::subtitle(moment.start_local, moment.end_local, moment.item_count);
        if let Some(names) = self.loaded.borrow().labels.get(&moment.id) {
            subtitle.push_str(" · ");
            subtitle.push_str(&names.join(", "));
        }
        let labels = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .spacing(2)
            .hexpand(true)
            .build();
        labels.append(
            &gtk::Label::builder()
                .label(&title)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        labels.append(
            &gtk::Label::builder()
                .label(&subtitle)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        let content = gtk::Box::builder()
            .spacing(12)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(12)
            .margin_end(12)
            .css_classes(["moment-row"])
            .build();
        content.append(&picture);
        content.append(&labels);
        content.append(&gtk::Image::from_icon_name("go-next-symbolic"));
        content.update_property(&[gtk::accessible::Property::Label(&format!(
            "{title}, {subtitle}"
        ))]);
        content.upcast()
    }

    /// Asks for the thumbnails of covers on screen, once binding settles.
    fn want_covers(&self) {
        let weak = self.this.clone();
        self.want_debounce.call(move || {
            let Some(this) = weak.upgrade() else { return };
            let wanted: Vec<(AssetId, AssetUuid)> = {
                let mut waiting = this.waiting.borrow_mut();
                waiting.retain(|(thumb, _, _)| thumb.upgrade().is_some());
                waiting.iter().map(|(_, id, uuid)| (*id, *uuid)).collect()
            };
            if !wanted.is_empty() {
                this.ctx.loader.want(&wanted);
            }
        });
    }

    fn refresh_covers(&self) {
        self.waiting.borrow_mut().retain(|(thumb, _, uuid)| {
            let Some(thumb) = thumb.upgrade() else {
                return false;
            };
            match self.ctx.loader.get(*uuid) {
                Some(texture) => {
                    thumb.set_texture(Some(&texture));
                    false
                }
                None => true,
            }
        });
        // The photo grid asks for its own thumbnails while it fades out,
        // which replaces this page's request: ask again for what is missing.
        if !self.waiting.borrow().is_empty() && self.nav.is_mapped() {
            self.want_covers();
        }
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
                sidebar_toggle: None,
            },
        );
        self.nav.pop_to_tag("moments");
        self.nav.push(&page.navigation_page());
    }

    fn open_trip(&self, trip: &Trip) {
        self.push_grid(moment_text::trip_title(trip), format!("trip:{}", trip.id));
    }

    fn open_moment(&self, moment: &Moment) {
        self.push_grid(
            moment_text::moment_title(moment),
            format!("moment:{}", moment.id),
        );
    }
}

impl Section for MomentsPage {
    fn widget(&self) -> gtk::Widget {
        self.nav.clone().upcast()
    }

    fn shown(&self) {
        if self.stale.get() {
            self.reload();
        } else {
            self.want_covers();
        }
    }

    fn event(&self, event: &Event, visible: bool) {
        match event {
            Event::MomentsChanged | Event::LabelsChanged => {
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
            Event::Job(job) if job.kind == "moments" => {
                let building = !job.state.is_finished();
                if building != self.building.get() {
                    self.building.set(building);
                    if self.store.n_items() == 0 && !self.stale.get() {
                        self.fill();
                    }
                }
            }
            _ => {}
        }
    }

    fn open(&self, destination: &Destination) {
        let ctx = Rc::clone(&self.ctx);
        let weak = self.this.clone();
        match *destination {
            Destination::Moment(id) => util::spawn(async move {
                if let Ok(moment) = ctx
                    .call(move |library| library.read(|db| db.moment(id)))
                    .await
                {
                    if let Some(this) = weak.upgrade() {
                        this.open_moment(&moment);
                    }
                }
            }),
            Destination::Trip(id) => util::spawn(async move {
                if let Ok(trip) = ctx
                    .call(move |library| library.read(|db| db.trip(id)))
                    .await
                {
                    if let Some(this) = weak.upgrade() {
                        this.open_trip(&trip);
                    }
                }
            }),
            _ => {}
        }
    }
}
