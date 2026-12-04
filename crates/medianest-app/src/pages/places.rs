//! Places: a map of where photos were taken, and a list of countries and
//! cities. Place names come from an offline database; map images are
//! downloaded only when online maps are allowed.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use medianest_service::Event;
use medianest_service::catalog::{Facet, MapPoint, View};
use medianest_service::core::query::Query;
use medianest_service::core::{AssetId, AssetUuid};
use shumate::prelude::*;

use super::Section;
use super::timeline::{TimelineKind, TimelineOptions, TimelinePage};
use crate::context::Ctx;
use crate::frame;
use crate::i18n::tr;
use crate::thumb::Thumb;
use crate::util::{self, Debounce};

/// Points closer than this on screen join one marker.
const CLUSTER_PIXELS: f64 = 72.0;
const LIST_WIDTH: i32 = 320;
/// Below this map width the list starts closed.
const NARROW_MAP: f64 = 720.0;
/// Space under the floating list, for the map's scale.
const LIST_BOTTOM: i32 = 64;
const MARKER_SIZE: i32 = 56;
/// Pixels of one map tile, so that the world is this wide at zoom 0.
const TILE_SIZE: f64 = 256.0;
/// Space kept between the photos and the edge of the map when framing them.
const FIT_MARGIN: f64 = 72.0;
const MIN_FIT_ZOOM: f64 = 2.0;
const MAX_FIT_ZOOM: f64 = 13.0;

struct Cluster {
    latitude: f64,
    longitude: f64,
    count: u64,
    cover: AssetId,
}

pub struct PlacesPage {
    this: std::rc::Weak<Self>,
    ctx: Rc<Ctx>,
    nav: adw::NavigationView,
    map: Option<shumate::Map>,
    layer: Option<shumate::MarkerLayer>,
    countries: gtk::ListBox,
    cities: gtk::ListBox,
    stack: gtk::Stack,
    points: RefCell<Vec<MapPoint>>,
    uuids: RefCell<HashMap<AssetId, AssetUuid>>,
    list: gtk::Revealer,
    markers: RefCell<Vec<(shumate::Marker, Thumb, AssetId)>>,
    zoom: Cell<i32>,
    /// Whether the map has been framed around the photos yet.
    framed: Cell<bool>,
    stale: Cell<bool>,
    debounce: Debounce,
}

impl PlacesPage {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Self> {
        let online = ctx.config.borrow().online_maps;
        let header = frame::header(&tr("Places"));

        let countries = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        let cities = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        let list_content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(18)
            .margin_bottom(18)
            .margin_start(12)
            .margin_end(12)
            .build();
        list_content.append(
            &gtk::Label::builder()
                .label(tr("Countries"))
                .xalign(0.0)
                .css_classes(["heading"])
                .build(),
        );
        list_content.append(&countries);
        list_content.append(
            &gtk::Label::builder()
                .label(tr("Cities"))
                .xalign(0.0)
                .margin_top(12)
                .css_classes(["heading"])
                .build(),
        );
        list_content.append(&cities);
        let list_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .hexpand(true)
            .child(&list_content)
            .build();
        // The list floats over the map as a rounded card, like the pictures
        // of the front page, instead of walling the map in.
        let list_card = gtk::Box::builder()
            .width_request(LIST_WIDTH)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .margin_top(frame::MARGIN)
            // Leaves the scale at the bottom of the map in view.
            .margin_bottom(LIST_BOTTOM)
            .margin_start(frame::MARGIN)
            .css_classes(["floating-card"])
            .build();
        list_card.set_overflow(gtk::Overflow::Hidden);
        list_card.append(&list_scroller);
        let list_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideRight)
            .reveal_child(true)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .child(&list_card)
            .build();

        let (map, layer, content): (
            Option<shumate::Map>,
            Option<shumate::MarkerLayer>,
            gtk::Widget,
        ) = if online {
            let simple = shumate::SimpleMap::new();
            let registry = shumate::MapSourceRegistry::with_defaults();
            if let Some(source) = registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK) {
                simple.set_map_source(Some(&source));
            }
            simple.set_show_zoom_buttons(true);
            simple.set_hexpand(true);
            simple.set_vexpand(true);
            let map = simple.map();
            let layer = simple.viewport().map(|viewport| {
                let layer = shumate::MarkerLayer::new(&viewport);
                simple.add_overlay_layer(&layer);
                layer
            });
            if let Some(viewport) = simple.viewport() {
                viewport.set_zoom_level(2.0);
            }
            (map, layer, simple.upcast())
        } else {
            let status = frame::status(
                "mn-map-symbolic",
                &tr("Maps Are Off"),
                &tr(
                    "Turn on online maps in Preferences to see photos on a map. The list of places works offline.",
                ),
            );
            (None, None, status.upcast())
        };
        let split = gtk::Overlay::builder().child(&content).build();
        split.add_overlay(&list_revealer);
        let list_toggle = gtk::ToggleButton::builder()
            .icon_name("view-list-symbolic")
            .tooltip_text(tr("Show List"))
            .build();
        list_revealer
            .bind_property("reveal-child", &list_toggle, "active")
            .bidirectional()
            .sync_create()
            .build();
        header.pack_end(&list_toggle);

        let empty = frame::status(
            "mn-map-symbolic",
            &tr("No Places Yet"),
            &tr("Photos with a location appear here. Most phones record where a photo was taken."),
        );
        let stack = gtk::Stack::new();
        stack.add_named(&split, Some("places"));
        stack.add_named(&empty, Some("empty"));

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&stack));
        let nav = adw::NavigationView::new();
        nav.add(
            &adw::NavigationPage::builder()
                .title(tr("Places"))
                .tag("places")
                .child(&toolbar)
                .build(),
        );

        let this = Rc::new_cyclic(|weak| Self {
            this: weak.clone(),
            ctx,
            nav,
            map,
            layer,
            countries,
            cities,
            list: list_revealer,
            stack,
            points: RefCell::default(),
            uuids: RefCell::default(),
            markers: RefCell::default(),
            zoom: Cell::new(-1),
            framed: Cell::new(false),
            stale: Cell::new(true),
            debounce: Debounce::new(400),
        });
        if let Some(map) = &this.map {
            // The tiles are light, so a dark theme inverts them; the markers
            // are inverted back in the stylesheet.
            let style = adw::StyleManager::default();
            map.set_css_classes(if style.is_dark() { &["dark-map"] } else { &[] });
            let map = map.downgrade();
            style.connect_dark_notify(move |style| {
                if let Some(map) = map.upgrade() {
                    if style.is_dark() {
                        map.add_css_class("dark-map");
                    } else {
                        map.remove_css_class("dark-map");
                    }
                }
            });
        }
        if let Some(viewport) = this.map.as_ref().and_then(shumate::Map::viewport) {
            let weak = this.this.clone();
            viewport.connect_zoom_level_notify(move |viewport| {
                if let Some(this) = weak.upgrade() {
                    #[allow(clippy::cast_possible_truncation)]
                    let zoom = viewport.zoom_level().floor() as i32;
                    if zoom != this.zoom.get() {
                        this.zoom.set(zoom);
                        this.cluster();
                    }
                }
            });
        }
        let weak = this.this.clone();
        this.ctx.loader.connect_loaded(move || {
            if let Some(this) = weak.upgrade() {
                this.refresh_covers();
            }
        });
        this
    }

    fn reload(&self) {
        self.stale.set(false);
        let ctx = Rc::clone(&self.ctx);
        let weak = self.this.clone();
        util::spawn(async move {
            let data = ctx
                .call(|library| {
                    library.read(|db| {
                        let view = View::library();
                        let points = db.map_points(&view)?;
                        let uuids: HashMap<AssetId, AssetUuid> = db
                            .timeline(&view)?
                            .into_iter()
                            .map(|item| (item.id, item.uuid))
                            .collect();
                        Ok((points, uuids, db.countries()?, db.places("", 200)?))
                    })
                })
                .await;
            let Some(this) = weak.upgrade() else { return };
            match data {
                Ok((points, uuids, countries, cities)) => {
                    let empty = points.is_empty() && countries.is_empty();
                    this.stack
                        .set_visible_child_name(if empty { "empty" } else { "places" });
                    *this.points.borrow_mut() = points;
                    *this.uuids.borrow_mut() = uuids;
                    this.fill_list(&this.countries, countries, true);
                    this.fill_list(&this.cities, cities, false);
                    this.frame_photos();
                    this.cluster();
                }
                Err(error) => this.ctx.error(&tr("Could not load places"), &error),
            }
        });
    }

    /// Opens the map on where the photos are, not on the whole world. It
    /// waits for the map to have a size, which it only gets once shown.
    fn frame_photos(self: &Rc<Self>) {
        let Some(map) = self.map.clone() else { return };
        if self.framed.get() || self.points.borrow().is_empty() {
            return;
        }
        let weak = self.this.clone();
        map.add_tick_callback(move |map, _| {
            let Some(this) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let (width, height) = (f64::from(map.width()), f64::from(map.height()));
            if width < 1.0 || height < 1.0 {
                return glib::ControlFlow::Continue;
            }
            // Beside a list that wide the map would have no room left.
            if width < NARROW_MAP {
                this.list.set_reveal_child(false);
            }
            if let Some((latitude, longitude, zoom)) = this.fit(width, height) {
                if let Some(viewport) = map.viewport() {
                    viewport.set_zoom_level(zoom);
                }
                map.center_on(latitude, longitude);
            }
            this.framed.set(true);
            glib::ControlFlow::Break
        });
    }

    /// The centre and zoom that show every photo in a map `width` by
    /// `height` pixels, leaving room for the list that floats over its left.
    fn fit(&self, width: f64, height: f64) -> Option<(f64, f64, f64)> {
        let points = self.points.borrow();
        let projected: Vec<(f64, f64)> = points
            .iter()
            .map(|point| project(point.latitude, point.longitude, TILE_SIZE))
            .collect();
        let (mut west, mut north) = *projected.first()?;
        let (mut east, mut south) = (west, north);
        for &(x, y) in &projected {
            west = west.min(x);
            east = east.max(x);
            north = north.min(y);
            south = south.max(y);
        }
        let covered = if self.list.reveals_child() {
            f64::from(LIST_WIDTH + 2 * frame::MARGIN)
        } else {
            0.0
        };
        let room_x = (width - covered - 2.0 * FIT_MARGIN).max(80.0);
        let room_y = (height - 2.0 * FIT_MARGIN).max(80.0);
        let span = |extent: f64, room: f64| {
            if extent > 0.0 {
                (room / extent).log2()
            } else {
                MAX_FIT_ZOOM
            }
        };
        let zoom = span(east - west, room_x)
            .min(span(south - north, room_y))
            .clamp(MIN_FIT_ZOOM, MAX_FIT_ZOOM);
        // The map centres under the list too, so aim left of the photos by
        // half of what the list covers to centre them in what is left.
        let shift = covered / 2.0 / 2f64.powf(zoom);
        let (latitude, longitude) = unproject(
            (west + east) / 2.0 - shift,
            (north + south) / 2.0,
            TILE_SIZE,
        );
        Some((latitude, longitude, zoom))
    }

    fn fill_list(&self, list: &gtk::ListBox, facets: Vec<Facet>, countries: bool) {
        while let Some(row) = list.first_child() {
            list.remove(&row);
        }
        for facet in facets {
            let title = if facet.value.is_empty() {
                tr("Unknown")
            } else {
                facet.value.clone()
            };
            let subtitle = if countries {
                util::items(facet.count)
            } else {
                format!(
                    "{} · {}",
                    facet.detail.clone().unwrap_or_default(),
                    util::items(facet.count)
                )
            };
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&title))
                .subtitle(glib::markup_escape_text(&subtitle))
                .activatable(true)
                .build();
            if countries {
                if let Some(code) = facet.detail.as_deref() {
                    row.add_prefix(&gtk::Label::new(Some(&flag(code))));
                }
            }
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let weak = self.this.clone();
            row.connect_activated(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open_place(&title);
                }
            });
            list.append(&row);
        }
    }

    fn open_place(&self, name: &str) {
        let query = format!("place:\"{}\"", name.replace('"', ""));
        let page = TimelinePage::new(
            Rc::clone(&self.ctx),
            TimelineOptions {
                title: name.to_owned(),
                view: View::library().with_query(Query::parse(&query)),
                kind: TimelineKind::Filtered,
                searchable: false,
                empty_icon: "mn-map-symbolic",
                empty_title: tr("No Photos Here"),
                empty_description: String::new(),
            },
        );
        self.nav.push(&page.navigation_page());
    }

    /// Groups points that would overlap at the current zoom level.
    fn cluster(&self) {
        let (Some(map), Some(layer)) = (&self.map, &self.layer) else {
            return;
        };
        let zoom = map.viewport().map_or(2.0, |viewport| viewport.zoom_level());
        let world = 256.0 * 2f64.powf(zoom.floor());
        let clusters = group(&self.points.borrow(), world, CLUSTER_PIXELS);
        layer.remove_all();
        self.markers.borrow_mut().clear();
        let mut wanted = Vec::new();
        for cluster in clusters {
            let (marker, picture) = self.marker(&cluster);
            layer.add_marker(&marker);
            if let Some(uuid) = self.uuids.borrow().get(&cluster.cover) {
                wanted.push((cluster.cover, *uuid));
            }
            self.markers
                .borrow_mut()
                .push((marker, picture, cluster.cover));
        }
        self.ctx.loader.want(&wanted);
        self.refresh_covers();
    }

    fn marker(&self, cluster: &Cluster) -> (shumate::Marker, Thumb) {
        let picture = Thumb::new(MARKER_SIZE, 10.0);
        picture.add_css_class("map-marker");
        let overlay = gtk::Overlay::builder().child(&picture).build();
        if cluster.count > 1 {
            let badge = gtk::Label::builder()
                .label(util::number(cluster.count))
                .halign(gtk::Align::End)
                .valign(gtk::Align::Start)
                .css_classes(["map-count", "numeric"])
                .build();
            overlay.add_overlay(&badge);
        }
        let button = gtk::Button::builder()
            .child(&overlay)
            .css_classes(["flat", "map-marker-button"])
            .tooltip_text(util::items(cluster.count))
            .build();
        let marker = shumate::Marker::builder().child(&button).build();
        marker.set_location(cluster.latitude, cluster.longitude);
        let weak = self.this.clone();
        let (latitude, longitude, cover) = (cluster.latitude, cluster.longitude, cluster.cover);
        button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.marker_clicked(latitude, longitude, cover);
            }
        });
        (marker, picture)
    }

    fn marker_clicked(&self, latitude: f64, longitude: f64, cover: AssetId) {
        let Some(map) = &self.map else { return };
        let zoom = map.viewport().map_or(0.0, |viewport| viewport.zoom_level());
        if zoom < 13.0 {
            map.go_to_full_with_duration(latitude, longitude, (zoom + 3.0).min(16.0), 400);
            return;
        }
        let ctx = Rc::clone(&self.ctx);
        let weak = self.this.clone();
        util::spawn(async move {
            let place = ctx
                .call(move |library| Ok(library.read(|db| db.asset(cover))?.place))
                .await;
            if let (Some(this), Ok(Some(place))) = (weak.upgrade(), place) {
                let name = if place.city.is_empty() {
                    place.country
                } else {
                    place.city
                };
                this.open_place(&name);
            }
        });
    }

    fn refresh_covers(&self) {
        let uuids = self.uuids.borrow();
        for (_, picture, cover) in self.markers.borrow().iter() {
            if picture.has_texture() {
                continue;
            }
            if let Some(texture) = uuids.get(cover).and_then(|uuid| self.ctx.loader.get(*uuid)) {
                picture.set_texture(Some(&texture));
            }
        }
    }
}

/// Groups points that lie within `radius` pixels of each other on a map
/// `world` pixels wide, so that the markers of two groups never overlap.
fn group(points: &[MapPoint], world: f64, radius: f64) -> Vec<Cluster> {
    struct Group {
        x: f64,
        y: f64,
        cluster: Cluster,
    }
    let mut groups: Vec<Group> = Vec::new();
    for point in points {
        let (x, y) = project(point.latitude, point.longitude, world);
        let nearest = groups
            .iter_mut()
            .map(|group| ((group.x - x).hypot(group.y - y), group))
            .filter(|(distance, _)| *distance < radius)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, group)| group);
        match nearest {
            Some(group) => {
                group.cluster.count += 1;
                #[allow(clippy::cast_precision_loss)]
                let n = group.cluster.count as f64;
                group.x += (x - group.x) / n;
                group.y += (y - group.y) / n;
                group.cluster.latitude += (point.latitude - group.cluster.latitude) / n;
                group.cluster.longitude += (point.longitude - group.cluster.longitude) / n;
            }
            None => groups.push(Group {
                x,
                y,
                cluster: Cluster {
                    latitude: point.latitude,
                    longitude: point.longitude,
                    count: 1,
                    cover: point.id,
                },
            }),
        }
    }
    groups.into_iter().map(|group| group.cluster).collect()
}

/// Web Mercator pixel coordinates.
fn project(latitude: f64, longitude: f64, world: f64) -> (f64, f64) {
    let x = (longitude + 180.0) / 360.0 * world;
    let sin = (latitude.clamp(-85.0, 85.0) * PI / 180.0).sin();
    let y = (0.5 - ((1.0 + sin) / (1.0 - sin)).ln() / (4.0 * PI)) * world;
    (x, y)
}

/// The latitude and longitude of Web Mercator pixel coordinates.
fn unproject(x: f64, y: f64, world: f64) -> (f64, f64) {
    let longitude = x / world * 360.0 - 180.0;
    let latitude = (PI * (1.0 - 2.0 * y / world)).sinh().atan() * 180.0 / PI;
    (latitude, longitude)
}

/// A country code as a flag emoji.
fn flag(code: &str) -> String {
    code.to_ascii_uppercase()
        .chars()
        .filter(char::is_ascii_uppercase)
        .filter_map(|c| char::from_u32(0x1F1E6 + (c as u32 - 'A' as u32)))
        .collect()
}

impl Section for PlacesPage {
    fn widget(&self) -> gtk::Widget {
        self.nav.clone().upcast()
    }

    fn shown(&self) {
        if self.stale.get() {
            self.reload();
        }
    }

    fn event(&self, event: &Event, visible: bool) {
        if matches!(event, Event::ContentChanged) {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_and_projection() {
        assert_eq!(flag("fr"), "🇫🇷");
        let (x, y) = project(0.0, 0.0, 256.0);
        assert!((x - 128.0).abs() < 1e-9 && (y - 128.0).abs() < 1e-9);
    }

    fn point(id: i64, latitude: f64, longitude: f64) -> MapPoint {
        MapPoint {
            id: AssetId(id),
            latitude,
            longitude,
        }
    }

    #[test]
    fn near_points_share_a_marker_and_far_ones_do_not() {
        let points = [
            point(1, 32.00, 51.00),
            point(2, 32.01, 51.01),
            point(3, 40.00, 60.00),
        ];
        let clusters = group(&points, TILE_SIZE * 2f64.powi(6), CLUSTER_PIXELS);
        let mut counts: Vec<u64> = clusters.iter().map(|cluster| cluster.count).collect();
        counts.sort_unstable();
        assert_eq!(counts, [1, 2]);
        let merged = clusters.iter().find(|cluster| cluster.count == 2).unwrap();
        assert!((merged.latitude - 32.005).abs() < 1e-9);
    }

    #[test]
    fn unprojecting_undoes_projecting() {
        for (latitude, longitude) in [(32.69, 51.70), (-33.9, 151.2), (64.1, -21.9)] {
            let (x, y) = project(latitude, longitude, TILE_SIZE);
            let (back_latitude, back_longitude) = unproject(x, y, TILE_SIZE);
            assert!((back_latitude - latitude).abs() < 1e-9);
            assert!((back_longitude - longitude).abs() < 1e-9);
        }
    }
}
