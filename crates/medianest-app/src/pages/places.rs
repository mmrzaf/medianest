//! Places: photos on a map, and the countries and cities they were taken
//! in.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::widget::{Space, column, container, responsive, row, scrollable, stack, text};
use iced::{Alignment, Element, Length, Padding, Size, Task};
use medianest_service::Library;
use medianest_service::catalog::{Area, Facet, Scope, Sort, View};
use medianest_service::core::query::Query;

use super::{Action, Command, Context, Destination, PhotoSet, timeline};
use crate::format;
use crate::icons;
use crate::map::{self, Camera, Map, Marker};
use crate::shot::Shot;
use crate::theme::{self, size, space};
use crate::widgets;

const LIST_WIDTH: f32 = 300.0;
/// Narrower than this, the list would leave the map no room.
const NARROW: f32 = 760.0;
/// Room left around the photos when the map frames them, beyond whatever
/// floats over the map.
const FRAME_MARGIN: f32 = 56.0;
/// Height of the footer over the bottom of the map.
const FOOTER_HEIGHT: f32 = 48.0;
/// Framing never comes closer than this.
const FRAME_MAX_ZOOM: f64 = 13.0;
/// Closer than this, a marker opens its photos instead of zooming in.
const OPEN_FROM_ZOOM: f64 = 15.0;
/// Markers whose thumbnails are fetched, nearest the centre first.
const COVERS_WANTED: usize = 120;

/// Every located photo, newest first, and the names of where they are.
#[derive(Clone, Debug)]
pub struct Loaded {
    points: Vec<(f64, f64)>,
    shots: Vec<Shot>,
    /// Latitude and longitude, to name an area.
    degrees: Vec<(f64, f64)>,
    countries: Vec<Facet>,
    cities: Vec<Facet>,
}

/// The photos in each group on the map, by their place in the list.
type Clusters = std::rc::Rc<Vec<Vec<usize>>>;

#[derive(Debug, Default)]
pub struct Places {
    loaded: Option<Result<Loaded, String>>,
    /// Where the reader moved the map; framed around the photos until then.
    camera: Option<Camera>,
    /// The groups at one zoom level, kept until the level changes.
    clusters: RefCell<Option<(i64, Clusters)>>,
    list_hidden: Option<bool>,
    generation: u64,
}

#[derive(Clone, Debug)]
pub enum Message {
    Loaded(u64, Result<Loaded, String>),
    Camera(Camera),
    /// A marker was pressed, with the camera it was seen through.
    Marker(Camera, Vec<usize>),
    Place(String),
    ToggleList(bool),
    Preferences,
    Back,
}

impl Places {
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

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Loaded(generation, result) => {
                if generation == self.generation {
                    self.loaded = Some(result);
                    self.clusters.replace(None);
                }
                Action::None
            }
            Message::Camera(camera) => {
                self.camera = Some(camera);
                Action::None
            }
            Message::Marker(camera, members) => self.marker(camera, &members),
            Message::Place(name) => Action::Go(Destination::Photos(PhotoSet {
                kind: timeline::Kind::Fixed,
                title: name.clone(),
                view: View::library().with_query(Query::parse(&format!(
                    "place:\"{}\"",
                    name.replace('"', "")
                ))),
            })),
            Message::ToggleList(hidden) => {
                self.list_hidden = Some(hidden);
                Action::None
            }
            Message::Preferences => Action::Command(Command::Preferences),
            Message::Back => Action::Back,
        }
    }

    /// Zooms in on a group of photos, or opens them once close enough or
    /// when they are all at one spot.
    fn marker(&mut self, camera: Camera, members: &[usize]) -> Action<Message> {
        let Some(Ok(loaded)) = &self.loaded else {
            return Action::None;
        };
        let points: Vec<(f64, f64)> = members.iter().map(|&index| loaded.points[index]).collect();
        let spread = points.iter().any(|point| {
            (point.0 - points[0].0).abs() > 1e-7 || (point.1 - points[0].1).abs() > 1e-7
        });
        if spread && camera.zoom < OPEN_FROM_ZOOM {
            #[allow(clippy::cast_precision_loss)]
            let count = points.len() as f64;
            let (x, y) = points
                .iter()
                .fold((0.0, 0.0), |(x, y), point| (x + point.0, y + point.1));
            self.camera = Some(
                Camera {
                    x: x / count,
                    y: y / count,
                    zoom: (camera.zoom.floor() + 2.0).min(map::MAX_ZOOM),
                }
                .settled(),
            );
            return Action::None;
        }
        let degrees: Vec<(f64, f64)> = members.iter().map(|&index| loaded.degrees[index]).collect();
        let margin = 1e-5;
        let south = degrees.iter().map(|d| d.0).fold(f64::INFINITY, f64::min) - margin;
        let north = degrees
            .iter()
            .map(|d| d.0)
            .fold(f64::NEG_INFINITY, f64::max)
            + margin;
        let west = degrees.iter().map(|d| d.1).fold(f64::INFINITY, f64::min) - margin;
        let east = degrees
            .iter()
            .map(|d| d.1)
            .fold(f64::NEG_INFINITY, f64::max)
            + margin;
        let title = format::count(members.len() as u64, "Photo Here", "Photos Here");
        Action::Go(Destination::Photos(PhotoSet {
            kind: timeline::Kind::Fixed,
            title,
            view: View {
                scope: Scope::Area(Area::from_degrees(south, west, north, east)),
                query: Query::default(),
                sort: Sort::NewestFirst,
            },
        }))
    }

    /// The groups of photos at `zoom`, worked out once per zoom level.
    fn clusters(&self, loaded: &Loaded, zoom: f64) -> std::rc::Rc<Vec<Vec<usize>>> {
        #[allow(clippy::cast_possible_truncation)]
        let level = zoom.floor() as i64;
        let mut cache = self.clusters.borrow_mut();
        if let Some((cached, clusters)) = cache.as_ref()
            && *cached == level
        {
            return std::rc::Rc::clone(clusters);
        }
        let clusters = std::rc::Rc::new(map::cluster(&loaded.points, zoom));
        *cache = Some((level, std::rc::Rc::clone(&clusters)));
        clusters
    }

    pub fn view<'a>(&'a self, context: Context<'a>) -> Element<'a, Message> {
        let list_hidden = self.list_hidden.unwrap_or(context.window.width < NARROW);
        let has_list = matches!(&self.loaded, Some(Ok(loaded)) if !loaded.countries.is_empty());
        let end: Element<'a, Message> = if has_list {
            widgets::toggle_button(
                icons::MENU,
                if list_hidden {
                    "Show List"
                } else {
                    "Hide List"
                },
                !list_hidden,
                Message::ToggleList(!list_hidden),
            )
        } else {
            Space::new().into()
        };
        let header = widgets::back_header("Places".to_owned(), None, Message::Back, end);
        let body: Element<'a, Message> = match &self.loaded {
            None => Space::new().width(Length::Fill).height(Length::Fill).into(),
            Some(Err(error)) => widgets::empty(
                icons::WARNING,
                "Could Not Load Places",
                error.as_str(),
                Vec::new(),
            ),
            Some(Ok(loaded)) if loaded.points.is_empty() => widgets::empty(
                icons::MAP,
                "No Places Yet",
                "Photos with a location appear here. Most phones record where a photo was taken.",
                Vec::new(),
            ),
            Some(Ok(loaded)) => {
                let online = context.config.online_maps;
                let list = !list_hidden && has_list;
                let map =
                    responsive(move |size| self.map_view(context, loaded, size, online, list));
                let mut layers = stack![map];
                if list {
                    layers = layers.push(
                        container(list_view(loaded))
                            .padding(Padding {
                                top: space::M,
                                right: 0.0,
                                bottom: 56.0,
                                left: space::M,
                            })
                            .height(Length::Fill),
                    );
                }
                layers = layers.push(
                    container(footer(online))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .align_bottom(Length::Fill)
                        .align_right(Length::Fill)
                        .padding(space::S),
                );
                layers.into()
            }
        };
        column![header, body].into()
    }

    fn map_view<'a>(
        &'a self,
        context: Context<'a>,
        loaded: &'a Loaded,
        size: Size,
        online: bool,
        list: bool,
    ) -> Element<'a, Message> {
        let camera = self.camera.unwrap_or_else(|| {
            let room = Padding {
                top: FRAME_MARGIN,
                right: FRAME_MARGIN,
                bottom: FRAME_MARGIN + FOOTER_HEIGHT,
                left: FRAME_MARGIN + if list { LIST_WIDTH + space::M } else { 0.0 },
            };
            Camera::framing(&loaded.points, size, room, FRAME_MAX_ZOOM)
                .unwrap_or_default()
                .settled()
        });
        if online {
            context.tiles.want(camera.tiles(size));
        }
        let clusters = self.clusters(loaded, camera.zoom);
        let markers: Vec<Marker> = clusters
            .iter()
            .map(|members| {
                #[allow(clippy::cast_precision_loss)]
                let count = members.len() as f64;
                let (sum_x, sum_y) = members.iter().fold((0.0, 0.0), |(x, y), &index| {
                    (x + loaded.points[index].0, y + loaded.points[index].1)
                });
                let cover = loaded.shots[members[0]];
                Marker {
                    x: sum_x / count,
                    y: sum_y / count,
                    count: members.len() as u64,
                    picture: cover.picture(context.thumbnails),
                }
            })
            .collect();
        // Thumbnails for the markers nearest the middle of the map.
        let mut by_distance: Vec<(f64, usize)> = markers
            .iter()
            .enumerate()
            .map(|(index, marker)| {
                let dx = (marker.x - camera.x + 0.5).rem_euclid(1.0) - 0.5;
                (dx.powi(2) + (marker.y - camera.y).powi(2), index)
            })
            .collect();
        by_distance.sort_by(|a, b| a.0.total_cmp(&b.0));
        context.thumbnails.want(
            map::MARKER * crate::thumbnails::WIDEST,
            by_distance
                .iter()
                .take(COVERS_WANTED)
                .map(|(_, index)| loaded.shots[clusters[*index][0]].key()),
        );
        Map::new(
            camera,
            online.then_some(context.tiles),
            markers,
            Message::Camera,
            move |index| Message::Marker(camera, clusters[index].clone()),
        )
        .into()
    }
}

/// The countries and cities, on a card over the map.
fn list_view(loaded: &Loaded) -> Element<'_, Message> {
    let row_of = |facet: &Facet, detail: String| {
        let name = if facet.value.is_empty() {
            "Unknown".to_owned()
        } else {
            facet.value.clone()
        };
        widgets::list_row(
            None,
            name.clone(),
            Some(detail),
            None,
            Some(Message::Place(name)),
        )
    };
    let countries = loaded
        .countries
        .iter()
        .map(|facet| row_of(facet, format::items(facet.count)))
        .collect();
    let cities = loaded
        .cities
        .iter()
        .filter(|facet| !facet.value.is_empty())
        .map(|facet| {
            let detail = match &facet.detail {
                Some(country) => format!("{country} · {}", format::items(facet.count)),
                None => format::items(facet.count),
            };
            row_of(facet, detail)
        })
        .collect();
    container(
        scrollable(
            column![
                widgets::group(Some("Countries"), None, countries),
                widgets::group(Some("Cities"), None, cities),
            ]
            .spacing(space::L)
            .padding(space::M),
        )
        .style(theme::scrollbars),
    )
    .width(LIST_WIDTH)
    .max_height(f32::INFINITY)
    .style(theme::floating)
    .into()
}

/// Whose map it is, or why there is none.
fn footer<'a>(online: bool) -> Element<'a, Message> {
    let content: Element<'a, Message> = if online {
        text("© OpenStreetMap contributors")
            .size(size::CAPTION)
            .into()
    } else {
        row![
            widgets::muted("Maps are off."),
            widgets::text_button(
                None,
                "Preferences…",
                Some(Message::Preferences),
                widgets::Kind::Flat
            )
        ]
        .spacing(space::XS)
        .align_y(Alignment::Center)
        .into()
    };
    container(content)
        .padding(Padding::from([4, 10]))
        .style(theme::floating)
        .into()
}

fn load(library: &Library) -> medianest_service::Result<Loaded> {
    library.read(|db| {
        let located = View::library().with_query(Query::parse("has:location"));
        let places: HashMap<_, (f64, f64)> = db
            .map_points(&located)?
            .into_iter()
            .map(|point| (point.id, (point.latitude, point.longitude)))
            .collect();
        let mut loaded = Loaded {
            points: Vec::with_capacity(places.len()),
            shots: Vec::with_capacity(places.len()),
            degrees: Vec::with_capacity(places.len()),
            countries: db.countries()?,
            cities: db.places("", 200)?,
        };
        // Newest first, so the newest photo of a group is its cover.
        for item in db.timeline(&located)? {
            if let Some(&(latitude, longitude)) = places.get(&item.id) {
                loaded.points.push(map::project(latitude, longitude));
                loaded.degrees.push((latitude, longitude));
                loaded.shots.push(Shot::from_item(&item));
            }
        }
        Ok(loaded)
    })
}
