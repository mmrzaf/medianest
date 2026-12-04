//! Moments and trips, computed from capture times and places alone.
//!
//! Everything here is pure: it takes the photos and videos that take part,
//! sorted by local capture time, and returns drafts for the catalog to store.
//!
//! - A **moment** is a run of items between two breaks. A pause is a break
//!   when it is long next to the pauses around it (see [`time_breaks`]) and
//!   at least [`MOMENT_MIN_GAP`] long, or when it is longer than
//!   [`MOMENT_MAX_GAP`]. A jump of more than [`MOMENT_JUMP_KM`] between
//!   consecutive geotagged items is a break too.
//! - **Home** is the centre of the grid cell, about [`HOME_GRID_DEGREES`]
//!   wide, whose surroundings saw photos on the most distinct days, if
//!   that is at least [`HOME_MIN_DAYS`].
//! - A **trip** is a maximal run of consecutive moments at least
//!   [`TRIP_MIN_KM`] from home, covering [`TRIP_MIN_DAYS`] days and
//!   [`TRIP_MIN_ITEMS`] items. Moments without a known distance may sit
//!   inside a trip but do not start or end one.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use medianest_catalog::{MomentDraft, MomentItem, PlaceName, TripDraft};
use medianest_core::{AssetId, Day, MediaKind, MomentKind};
use medianest_media::geocode::distance_km;
use serde::{Deserialize, Serialize};

const HOUR_MS: i64 = 3_600_000;

/// A pause shorter than this never ends a moment, in milliseconds: it is a
/// meal or a walk.
pub const MOMENT_MIN_GAP: i64 = 3 * HOUR_MS;
/// A pause longer than this always ends a moment, in milliseconds. It keeps
/// sparse collections, where every pause is long, from becoming one moment.
pub const MOMENT_MAX_GAP: i64 = 12 * HOUR_MS;
/// How many pauses on each side a pause is compared with.
pub const GAP_WINDOW: usize = 10;
/// How many times longer than the typical (geometric mean) nearby pause a
/// pause must be to end a moment.
pub const GAP_RATIO: f64 = 17.0;
/// Consecutive geotagged items farther apart than this start a new moment.
pub const MOMENT_JUMP_KM: f64 = 25.0;
/// Size of the grid cells home is looked for in, in degrees.
pub const HOME_GRID_DEGREES: f64 = 0.05;
/// Home needs photos on at least this many different days.
pub const HOME_MIN_DAYS: usize = 10;
/// Moments of a trip are at least this far from home.
pub const TRIP_MIN_KM: f64 = 100.0;
/// A trip covers at least this many different days.
pub const TRIP_MIN_DAYS: usize = 2;
/// A trip holds at least this many items.
pub const TRIP_MIN_ITEMS: usize = 10;
/// A moment at least this far from home, outside a trip, is a day out.
pub const DAYOUT_MIN_KM: f64 = 15.0;
/// Moments smaller than this are left out of Home and On This Day; their
/// photos stay in the Gallery.
pub const MOMENTS_PAGE_MIN_ITEMS: u64 = 4;

/// Where most photos are taken.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Home {
    pub latitude: f64,
    pub longitude: f64,
    /// Different days with photos taken there.
    pub days: usize,
}

impl Home {
    #[must_use]
    pub const fn point(&self) -> (f64, f64) {
        (self.latitude, self.longitude)
    }
}

/// Moments and trips ready for [`medianest_catalog::Writer::replace_moments`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub moments: Vec<MomentDraft>,
    pub trips: Vec<TripDraft>,
}

fn day_of(local_ms: i64) -> i32 {
    Day::from_local_ms(local_ms).0
}

#[allow(clippy::cast_possible_truncation)]
fn cell(latitude: f64, longitude: f64) -> (i64, i64) {
    (
        (latitude / HOME_GRID_DEGREES).floor() as i64,
        (longitude / HOME_GRID_DEGREES).floor() as i64,
    )
}

/// Finds home from `(local time, latitude, longitude)` of geotagged items.
#[must_use]
pub fn find_home(points: impl IntoIterator<Item = (i64, f64, f64)>) -> Option<Home> {
    let mut days: HashMap<(i64, i64), HashSet<i32>> = HashMap::new();
    for (local_ms, latitude, longitude) in points {
        if !(latitude.is_finite() && longitude.is_finite()) {
            continue;
        }
        days.entry(cell(latitude, longitude))
            .or_default()
            .insert(day_of(local_ms));
    }
    // A town spans several cells, so each cell counts the days of the cells
    // around it too. Most days wins; equal counts go to the southernmost,
    // then westernmost cell, so the answer never depends on hashing order.
    let ((row, column), count) = days
        .keys()
        .map(|&(row, column)| {
            let around: HashSet<i32> = (row - 1..=row + 1)
                .flat_map(|r| (column - 1..=column + 1).map(move |c| (r, c)))
                .filter_map(|key| days.get(&key))
                .flatten()
                .copied()
                .collect();
            ((row, column), around.len())
        })
        .max_by(|(a_key, a), (b_key, b)| a.cmp(b).then(b_key.cmp(a_key)))?;
    if count < HOME_MIN_DAYS {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    Some(Home {
        latitude: (row as f64 + 0.5) * HOME_GRID_DEGREES,
        longitude: (column as f64 + 0.5) * HOME_GRID_DEGREES,
        days: count,
    })
}

/// Which pauses end a moment: entry `i` is whether the pause before item
/// `i + 1` does.
///
/// A pause ends one when it is at least [`GAP_RATIO`] times the geometric
/// mean of the [`GAP_WINDOW`] pauses on each side of it, itself included
/// (Platt, Czerwinski and Field, "PhotoTOC", 2002), so a quiet day and a
/// busy party are judged by their own rhythm. The window shrinks at the ends
/// of the collection. Pauses are judged in milliseconds, at least a second
/// long, so bursts do not drag the mean to zero.
#[must_use]
pub fn time_breaks(items: &[MomentItem]) -> Vec<bool> {
    let logs: Vec<f64> = items
        .windows(2)
        .map(|pair| ((pair[1].taken_local - pair[0].taken_local).max(1_000) as f64).ln())
        .collect();
    let mut prefix = Vec::with_capacity(logs.len() + 1);
    prefix.push(0.0);
    for log in &logs {
        prefix.push(prefix.last().copied().unwrap_or(0.0) + log);
    }
    let threshold = GAP_RATIO.ln();
    (0..logs.len())
        .map(|index| {
            let gap = items[index + 1].taken_local - items[index].taken_local;
            if gap > MOMENT_MAX_GAP {
                return true;
            }
            if gap < MOMENT_MIN_GAP {
                return false;
            }
            let from = index.saturating_sub(GAP_WINDOW);
            let to = (index + GAP_WINDOW + 1).min(logs.len());
            let mean = (prefix[to] - prefix[from]) / (to - from) as f64;
            logs[index] >= mean + threshold
        })
        .collect()
}

/// Splits `window` of items, sorted by capture time, into moments. The
/// items around the window only take part in judging its pauses.
#[must_use]
pub fn split(items: &[MomentItem], window: Range<usize>) -> Vec<Range<usize>> {
    let breaks = time_breaks(items);
    let mut moments = Vec::new();
    let mut start = window.start;
    let mut last_place: Option<(f64, f64)> = None;
    for index in window.clone() {
        let item = &items[index];
        if index > start {
            let jumped = item
                .location
                .zip(last_place)
                .is_some_and(|(here, before)| distance_km(before, here) > MOMENT_JUMP_KM);
            if breaks[index - 1] || jumped {
                moments.push(start..index);
                start = index;
                last_place = None;
            }
        }
        if item.location.is_some() {
            last_place = item.location;
        }
    }
    if start < window.end {
        moments.push(start..window.end);
    }
    moments
}

/// The item that best shows a group: a favorite, then the highest rated,
/// then a photo rather than a video, then the one nearest the middle of the
/// group's time.
#[must_use]
pub fn choose_cover(items: &[MomentItem]) -> Option<AssetId> {
    let first = items.first()?.taken_local;
    let last = items.last()?.taken_local;
    let middle = first + (last - first) / 2;
    items
        .iter()
        .min_by_key(|item| {
            (
                !item.favorite,
                std::cmp::Reverse(item.rating),
                item.kind != MediaKind::Photo,
                (item.taken_local - middle).unsigned_abs(),
                item.id,
            )
        })
        .map(|item| item.id)
}

fn most_common<'a>(
    items: &'a [MomentItem],
    field: impl Fn(&'a PlaceName) -> Option<&'a str>,
) -> Option<(&'a str, &'a PlaceName)> {
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for (position, item) in items.iter().enumerate() {
        if let Some(value) = field(&item.place).filter(|value| !value.is_empty()) {
            counts.entry(value).or_insert((0, position)).0 += 1;
        }
    }
    // Most items wins; a tie goes to the value seen first.
    let (value, (_, position)) = counts
        .into_iter()
        .max_by(|(_, (a, a_first)), (_, (b, b_first))| a.cmp(b).then(b_first.cmp(a_first)))?;
    Some((value, &items[position].place))
}

/// The most common city of the items, else their most common region, else
/// their most common country.
#[must_use]
pub fn place_of(items: &[MomentItem]) -> PlaceName {
    if let Some((city, first)) = most_common(items, |place| place.city.as_deref()) {
        return PlaceName {
            city: Some(city.to_owned()),
            ..first.clone()
        };
    }
    if let Some((region, first)) = most_common(items, |place| place.region.as_deref()) {
        return PlaceName {
            city: None,
            region: Some(region.to_owned()),
            ..first.clone()
        };
    }
    if let Some((country, first)) = most_common(items, |place| place.country.as_deref()) {
        return PlaceName {
            city: None,
            region: None,
            country: Some(country.to_owned()),
            country_code: first.country_code.clone(),
        };
    }
    PlaceName::default()
}

/// The median distance of the geotagged items from home.
#[must_use]
pub fn median_distance(items: &[MomentItem], home: Option<(f64, f64)>) -> Option<f64> {
    let home = home?;
    let mut distances: Vec<f64> = items
        .iter()
        .filter_map(|item| item.location)
        .map(|place| distance_km(home, place))
        .collect();
    if distances.is_empty() {
        return None;
    }
    distances.sort_unstable_by(f64::total_cmp);
    let middle = distances.len() / 2;
    Some(if distances.len() % 2 == 0 {
        (distances[middle - 1] + distances[middle]) / 2.0
    } else {
        distances[middle]
    })
}

/// Runs of moments that make trips, as ranges of moment indexes.
fn find_trips(
    items: &[MomentItem],
    moments: &[Range<usize>],
    distances: &[Option<f64>],
) -> Vec<Range<usize>> {
    let far = |index: usize| distances[index].is_some_and(|km| km >= TRIP_MIN_KM);
    let near = |index: usize| distances[index].is_some_and(|km| km < TRIP_MIN_KM);
    let mut trips = Vec::new();
    let mut index = 0;
    while index < moments.len() {
        if near(index) {
            index += 1;
            continue;
        }
        let run_start = index;
        while index < moments.len() && !near(index) {
            index += 1;
        }
        // Moments without a distance do not start or end a trip.
        let Some(first) = (run_start..index).find(|&m| far(m)) else {
            continue;
        };
        let Some(last) = (run_start..index).rev().find(|&m| far(m)) else {
            continue;
        };
        let covered = moments[first].start..moments[last].end;
        let days: HashSet<i32> = items[covered.clone()]
            .iter()
            .map(|item| day_of(item.taken_local))
            .collect();
        if days.len() >= TRIP_MIN_DAYS && covered.len() >= TRIP_MIN_ITEMS {
            trips.push(first..last + 1);
        }
    }
    trips
}

/// Computes moments and trips for items sorted by capture time, with home at
/// `home` if one is known.
#[must_use]
pub fn plan(items: &[MomentItem], home: Option<(f64, f64)>) -> Plan {
    plan_window(items, 0..items.len(), home)
}

/// Like [`plan`] for the moments of `window`, a part of `items`; the rest
/// only gives context to judge pauses at the window's edges.
#[must_use]
pub fn plan_window(items: &[MomentItem], window: Range<usize>, home: Option<(f64, f64)>) -> Plan {
    let ranges = split(items, window);
    let distances: Vec<Option<f64>> = ranges
        .iter()
        .map(|range| median_distance(&items[range.clone()], home))
        .collect();
    let trip_runs = find_trips(items, &ranges, &distances);
    let mut trip_of = vec![None; ranges.len()];
    let mut trips = Vec::with_capacity(trip_runs.len());
    for (trip, run) in trip_runs.iter().enumerate() {
        let covered = &items[ranges[run.start].start..ranges[run.end - 1].end];
        for slot in &mut trip_of[run.clone()] {
            *slot = Some(trip);
        }
        trips.push(TripDraft {
            start_local: covered.first().map_or(0, |item| item.taken_local),
            end_local: covered.last().map_or(0, |item| item.taken_local),
            cover: choose_cover(covered),
            item_count: covered.len() as u64,
            place: place_of(covered),
            distance_km: median_distance(covered, home),
        });
    }
    let moments = ranges
        .iter()
        .zip(&distances)
        .zip(&trip_of)
        .map(|((range, distance), trip)| {
            let members = &items[range.clone()];
            let kind = if trip.is_some() {
                MomentKind::Trip
            } else if distance.is_some_and(|km| km >= DAYOUT_MIN_KM) {
                MomentKind::DayOut
            } else {
                MomentKind::Everyday
            };
            MomentDraft {
                start_local: members.first().map_or(0, |item| item.taken_local),
                end_local: members.last().map_or(0, |item| item.taken_local),
                kind,
                trip: *trip,
                cover: choose_cover(members),
                place: place_of(members),
                distance_km: *distance,
                members: members.iter().map(|item| item.id).collect(),
            }
        })
        .collect();
    Plan { moments, trips }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: (f64, f64) = (35.70, 51.40); // Tehran
    const KARAJ: (f64, f64) = (35.83, 50.97); // about 40 km away
    const ROME: (f64, f64) = (41.90, 12.50);
    const PARIS: (f64, f64) = (48.86, 2.35);

    /// A timeline written as `(id, "YYYY-MM-DD HH:MM", place)`.
    struct Timeline(Vec<MomentItem>);

    fn at(text: &str) -> i64 {
        medianest_core::local_ms_from_naive(
            chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").expect("date"),
        )
    }

    fn city(name: &str) -> PlaceName {
        PlaceName {
            city: Some(name.into()),
            country: Some(format!("{name}land")),
            ..PlaceName::default()
        }
    }

    impl Timeline {
        fn new() -> Self {
            Self(Vec::new())
        }

        fn add(&mut self, time: &str, location: Option<(f64, f64)>, place: &str) -> AssetId {
            let id = AssetId(i64::try_from(self.0.len()).expect("id") + 1);
            self.0.push(MomentItem {
                id,
                taken_local: at(time),
                location,
                place: if place.is_empty() {
                    PlaceName::default()
                } else {
                    city(place)
                },
                favorite: false,
                rating: 0,
                kind: MediaKind::Photo,
            });
            id
        }

        /// `count` photos, one every `minutes`, starting at `time`.
        fn burst(
            &mut self,
            time: &str,
            count: usize,
            minutes: i64,
            location: Option<(f64, f64)>,
            place: &str,
        ) {
            let start = at(time);
            for step in 0..count {
                let when = start + i64::try_from(step).expect("step") * minutes * 60_000;
                let text = medianest_core::naive_from_local_ms(when)
                    .expect("time")
                    .format("%Y-%m-%d %H:%M")
                    .to_string();
                self.add(&text, location, place);
            }
        }

        /// Photos at home on `days` different days.
        fn home_life(&mut self, first_day: &str, days: i64) {
            let start = at(&format!("{first_day} 00:00"));
            for day in 0..days {
                let when = start + day * 86_400_000 + 18 * HOUR_MS;
                let text = medianest_core::naive_from_local_ms(when)
                    .expect("time")
                    .format("%Y-%m-%d %H:%M")
                    .to_string();
                self.add(&text, Some(HOME), "Tehran");
            }
        }

        fn sorted(mut self) -> Vec<MomentItem> {
            self.0.sort_by_key(|item| (item.taken_local, item.id));
            self.0
        }
    }

    fn sizes(plan: &Plan) -> Vec<usize> {
        plan.moments.iter().map(|m| m.members.len()).collect()
    }

    fn kinds(plan: &Plan) -> Vec<MomentKind> {
        plan.moments.iter().map(|m| m.kind).collect()
    }

    #[test]
    fn a_single_photo_is_a_moment() {
        let mut timeline = Timeline::new();
        let only = timeline.add("2024-05-01 12:00", None, "");
        let plan = plan(&timeline.sorted(), None);
        assert_eq!(plan.moments.len(), 1);
        let moment = &plan.moments[0];
        assert_eq!(moment.members, vec![only]);
        assert_eq!(moment.cover, Some(only));
        assert_eq!(moment.start_local, moment.end_local);
        assert_eq!(moment.kind, MomentKind::Everyday);
        assert!(plan.trips.is_empty());
        assert!(super::plan(&[], None).moments.is_empty());
    }

    #[test]
    fn a_pause_is_long_next_to_the_pauses_around_it() {
        // A dense event, a pause of five hours, and another event.
        let mut timeline = Timeline::new();
        timeline.burst("2024-05-01 09:00", 30, 2, None, "");
        timeline.burst("2024-05-01 15:00", 12, 3, None, "");
        assert_eq!(sizes(&plan(&timeline.sorted(), None)), vec![30, 12]);
    }

    #[test]
    fn pauses_under_three_hours_never_split() {
        let mut timeline = Timeline::new();
        timeline.burst("2024-05-01 09:00", 30, 1, None, "");
        timeline.burst("2024-05-01 11:50", 5, 1, None, ""); // two and a half hours
        assert_eq!(sizes(&plan(&timeline.sorted(), None)), vec![35]);
    }

    #[test]
    fn a_slow_day_is_judged_by_its_own_rhythm() {
        // A photo every four hours is no reason to split the day.
        let mut timeline = Timeline::new();
        for hour in [7, 11, 15, 19, 23] {
            timeline.add(&format!("2024-05-01 {hour:02}:00"), None, "");
        }
        assert_eq!(sizes(&plan(&timeline.sorted(), None)), vec![5]);
    }

    #[test]
    fn two_events_on_one_day_are_two_moments() {
        let mut timeline = Timeline::new();
        timeline.burst("2024-05-01 08:00", 10, 5, None, "");
        timeline.burst("2024-05-01 19:00", 10, 5, None, "");
        assert_eq!(sizes(&plan(&timeline.sorted(), None)), vec![10, 10]);
    }

    #[test]
    fn pauses_beyond_twelve_hours_always_split() {
        // One photo a day: every pause is long, yet each photo stands alone.
        let mut timeline = Timeline::new();
        for day in 1..=5 {
            timeline.add(&format!("2024-05-{day:02} 10:00"), None, "");
        }
        assert_eq!(sizes(&plan(&timeline.sorted(), None)), vec![1; 5]);
    }

    #[test]
    fn a_window_is_judged_with_the_items_around_it() {
        let mut timeline = Timeline::new();
        timeline.burst("2024-05-01 09:00", 30, 2, None, "");
        timeline.burst("2024-05-01 15:00", 12, 3, None, "");
        let items = timeline.sorted();
        let whole = plan(&items, None);
        // Only the second event, with the first as context.
        let window = plan_window(&items, 30..42, None);
        assert_eq!(sizes(&window), vec![12]);
        assert_eq!(window.moments[0], whole.moments[1]);
    }

    #[test]
    fn a_moment_crossing_midnight_stays_one_moment() {
        let mut timeline = Timeline::new();
        timeline.burst("2024-12-31 22:00", 9, 20, None, "");
        let plan = plan(&timeline.sorted(), None);
        assert_eq!(sizes(&plan), vec![9]);
        assert_ne!(
            day_of(plan.moments[0].start_local),
            day_of(plan.moments[0].end_local)
        );
    }

    #[test]
    fn jumps_between_geotagged_items_start_a_new_moment() {
        let mut timeline = Timeline::new();
        timeline.add("2024-05-01 09:00", Some(HOME), "Tehran");
        // Items without a location in between are ignored for the distance.
        timeline.add("2024-05-01 09:30", None, "");
        timeline.add("2024-05-01 10:00", Some(KARAJ), "Karaj");
        timeline.add("2024-05-01 10:10", Some((35.84, 50.98)), "Karaj");
        let plan = plan(&timeline.sorted(), None);
        assert_eq!(sizes(&plan), vec![2, 2]);
        assert_eq!(plan.moments[1].place.name(), Some("Karaj"));
    }

    #[test]
    fn small_moves_stay_in_one_moment() {
        let mut timeline = Timeline::new();
        timeline.add("2024-05-01 09:00", Some(HOME), "Tehran");
        timeline.add("2024-05-01 09:20", Some((35.75, 51.45)), "Tehran");
        timeline.add("2024-05-01 09:40", Some((35.80, 51.50)), "Tehran");
        assert_eq!(sizes(&plan(&timeline.sorted(), None)), vec![3]);
    }

    #[test]
    fn home_is_where_photos_are_taken_on_the_most_days() {
        let mut timeline = Timeline::new();
        timeline.home_life("2024-01-01", 12);
        // Many photos on one day elsewhere do not outweigh many days.
        timeline.burst("2024-03-01 10:00", 200, 1, Some(PARIS), "Paris");
        let items = timeline.sorted();
        let home = find_home(
            items
                .iter()
                .filter_map(|i| i.location.map(|(a, b)| (i.taken_local, a, b))),
        )
        .expect("home");
        assert_eq!(home.days, 12);
        assert!(distance_km(home.point(), HOME) < 5.0, "{home:?}");
    }

    #[test]
    fn a_town_split_by_the_grid_still_has_its_days_counted() {
        // The same town, either side of a cell edge, five days each.
        let mut timeline = Timeline::new();
        let edge = (35.70, 51.40);
        let west = (edge.0, edge.1 - HOME_GRID_DEGREES * 0.4);
        let east = (edge.0, edge.1 + HOME_GRID_DEGREES * 0.4);
        for day in 1..=10 {
            let side = if day % 2 == 0 { west } else { east };
            timeline.add(&format!("2024-01-{day:02} 18:00"), Some(side), "Town");
        }
        let items = timeline.sorted();
        let home = find_home(
            items
                .iter()
                .filter_map(|i| i.location.map(|(a, b)| (i.taken_local, a, b))),
        )
        .expect("home");
        assert_eq!(home.days, 10);
    }

    #[test]
    fn too_few_days_anywhere_means_no_home() {
        let mut timeline = Timeline::new();
        timeline.home_life("2024-01-01", HOME_MIN_DAYS as i64 - 1);
        let items = timeline.sorted();
        assert_eq!(
            find_home(
                items
                    .iter()
                    .filter_map(|i| i.location.map(|(a, b)| (i.taken_local, a, b)))
            ),
            None
        );
        assert_eq!(find_home(Vec::new()), None);
    }

    #[test]
    fn a_library_without_gps_is_all_everyday() {
        let mut timeline = Timeline::new();
        for day in 1..=20 {
            timeline.burst(&format!("2024-04-{day:02} 10:00"), 15, 10, None, "");
        }
        let items = timeline.sorted();
        assert_eq!(
            find_home(
                items
                    .iter()
                    .filter_map(|i| i.location.map(|(a, b)| (i.taken_local, a, b)))
            ),
            None
        );
        let plan = plan(&items, None);
        assert_eq!(plan.moments.len(), 20);
        assert!(plan.trips.is_empty());
        assert!(plan.moments.iter().all(|m| m.kind == MomentKind::Everyday));
        assert!(plan.moments.iter().all(|m| m.distance_km.is_none()));
        assert!(plan.moments.iter().all(|m| m.place == PlaceName::default()));
    }

    #[test]
    fn several_days_far_from_home_are_a_trip() {
        let mut timeline = Timeline::new();
        timeline.home_life("2024-07-01", 12);
        for day in 14..=16 {
            timeline.burst(&format!("2024-08-{day} 10:00"), 8, 15, Some(ROME), "Rome");
        }
        let plan = plan(&timeline.sorted(), Some(HOME));
        assert_eq!(plan.trips.len(), 1);
        let trip = &plan.trips[0];
        assert_eq!(trip.item_count, 24);
        assert_eq!(trip.place.name(), Some("Rome"));
        assert!(trip.distance_km.is_some_and(|km| km > 3_000.0));
        assert_eq!(trip.start_local, at("2024-08-14 10:00"));
        assert_eq!(trip.end_local, at("2024-08-16 11:45"));
        let in_trip: Vec<&MomentDraft> =
            plan.moments.iter().filter(|m| m.trip == Some(0)).collect();
        assert_eq!(in_trip.len(), 3);
        assert!(in_trip.iter().all(|m| m.kind == MomentKind::Trip));
        let at_home = plan.moments.iter().filter(|m| m.trip.is_none()).count();
        assert_eq!(at_home, 12);
        assert!(
            plan.moments
                .iter()
                .filter(|m| m.trip.is_none())
                .all(|m| m.kind == MomentKind::Everyday)
        );
    }

    #[test]
    fn moments_without_gps_inside_a_trip_belong_to_it() {
        let mut timeline = Timeline::new();
        timeline.home_life("2024-07-01", 12);
        timeline.burst("2024-08-14 10:00", 6, 10, Some(ROME), "Rome");
        // In flight mode for a day.
        timeline.burst("2024-08-15 10:00", 6, 10, None, "");
        timeline.burst("2024-08-16 10:00", 6, 10, Some(ROME), "Rome");
        // Back home, the phone still in flight mode: not part of the trip.
        timeline.burst("2024-08-17 20:00", 3, 10, None, "");
        let plan = plan(&timeline.sorted(), Some(HOME));
        assert_eq!(plan.trips.len(), 1);
        assert_eq!(plan.trips[0].item_count, 18);
        let trip_moments: Vec<usize> = plan
            .moments
            .iter()
            .filter(|m| m.trip.is_some())
            .map(|m| m.members.len())
            .collect();
        assert_eq!(trip_moments, vec![6, 6, 6]);
        let last = plan.moments.last().expect("last");
        assert_eq!((last.trip, last.kind), (None, MomentKind::Everyday));
    }

    #[test]
    fn short_or_small_trips_are_day_outs() {
        // One day far away, many photos.
        let mut timeline = Timeline::new();
        timeline.home_life("2024-07-01", 12);
        timeline.burst("2024-08-14 08:00", 30, 10, Some(ROME), "Rome");
        let one_day = plan(&timeline.sorted(), Some(HOME));
        assert!(one_day.trips.is_empty());
        assert_eq!(
            one_day.moments.last().map(|m| m.kind),
            Some(MomentKind::DayOut)
        );

        // Two days far away, nine photos.
        let mut timeline = Timeline::new();
        timeline.home_life("2024-07-01", 12);
        timeline.burst("2024-08-14 10:00", 5, 10, Some(ROME), "Rome");
        timeline.burst("2024-08-15 10:00", 4, 10, Some(ROME), "Rome");
        let few = plan(&timeline.sorted(), Some(HOME));
        assert!(few.trips.is_empty());
        let far: Vec<MomentKind> = few.moments.iter().rev().take(2).map(|m| m.kind).collect();
        assert_eq!(far, vec![MomentKind::DayOut, MomentKind::DayOut]);
    }

    #[test]
    fn day_outs_are_some_way_from_home() {
        let mut timeline = Timeline::new();
        timeline.add("2024-05-01 09:00", Some(HOME), "Tehran");
        timeline.add("2024-05-02 09:00", Some(KARAJ), "Karaj");
        timeline.add("2024-05-03 09:00", None, "");
        let plan = plan(&timeline.sorted(), Some(HOME));
        assert_eq!(
            kinds(&plan),
            vec![
                MomentKind::Everyday,
                MomentKind::DayOut,
                MomentKind::Everyday
            ]
        );
        assert!(
            plan.moments[1]
                .distance_km
                .is_some_and(|km| (30.0..50.0).contains(&km))
        );
        assert_eq!(plan.moments[2].distance_km, None);
    }

    #[test]
    fn without_home_nothing_is_far() {
        let mut timeline = Timeline::new();
        for day in 14..=16 {
            timeline.burst(&format!("2024-08-{day} 10:00"), 8, 15, Some(ROME), "Rome");
        }
        let plan = plan(&timeline.sorted(), None);
        assert!(plan.trips.is_empty());
        assert!(plan.moments.iter().all(|m| m.kind == MomentKind::Everyday));
    }

    #[test]
    fn distance_is_the_median_of_geotagged_items() {
        let mut timeline = Timeline::new();
        timeline.add("2024-05-01 09:00", Some(HOME), "");
        timeline.add("2024-05-01 09:10", None, "");
        timeline.add("2024-05-01 09:20", Some((35.71, 51.40)), "");
        timeline.add("2024-05-01 09:30", Some((35.72, 51.40)), "");
        let items = timeline.sorted();
        let median = median_distance(&items, Some(HOME)).expect("median");
        assert!((median - distance_km(HOME, (35.71, 51.40))).abs() < 1e-9);
        let even = median_distance(&items[..3], Some(HOME)).expect("even");
        assert!((even - distance_km(HOME, (35.71, 51.40)) / 2.0).abs() < 1e-9);
        assert_eq!(median_distance(&items[1..2], Some(HOME)), None);
        assert_eq!(median_distance(&items, None), None);
    }

    #[test]
    fn videos_take_part_and_covers_prefer_photos() {
        let mut timeline = Timeline::new();
        timeline.add("2024-05-01 09:00", None, "");
        let video = timeline.add("2024-05-01 09:30", None, "");
        timeline.add("2024-05-01 10:00", None, "");
        let mut items = timeline.sorted();
        items[1].kind = MediaKind::Video;
        let plan = plan(&items, None);
        assert_eq!(plan.moments[0].members.len(), 3);
        assert!(plan.moments[0].members.contains(&video));
        assert_ne!(plan.moments[0].cover, Some(video));
    }

    #[test]
    fn covers_prefer_favorites_then_ratings_then_the_middle() {
        let mut timeline = Timeline::new();
        let first = timeline.add("2024-05-01 09:00", None, "");
        let middle = timeline.add("2024-05-01 10:00", None, "");
        let last = timeline.add("2024-05-01 11:00", None, "");
        let mut items = timeline.sorted();
        assert_eq!(choose_cover(&items), Some(middle));
        items[2].rating = 3;
        assert_eq!(choose_cover(&items), Some(last));
        items[0].rating = 4;
        assert_eq!(choose_cover(&items), Some(first));
        items[1].favorite = true;
        assert_eq!(choose_cover(&items), Some(middle));
        items[1].kind = MediaKind::Video;
        assert_eq!(
            choose_cover(&items),
            Some(middle),
            "a favorite video still wins"
        );
        assert_eq!(choose_cover(&[]), None);
    }

    #[test]
    fn places_fall_back_from_city_to_region_to_country() {
        let mut timeline = Timeline::new();
        timeline.add("2024-05-01 09:00", None, "Rome");
        timeline.add("2024-05-01 09:10", None, "Ostia");
        timeline.add("2024-05-01 09:20", None, "Rome");
        timeline.add("2024-05-01 09:30", None, "");
        let mut items = timeline.sorted();
        assert_eq!(place_of(&items).name(), Some("Rome"));
        assert_eq!(place_of(&items).country.as_deref(), Some("Romeland"));
        for item in &mut items {
            item.place.city = None;
        }
        items[0].place.region = Some("Lazio".into());
        assert_eq!(place_of(&items).name(), Some("Lazio"));
        assert_eq!(place_of(&items).city, None);
        items[0].place.region = None;
        let place = place_of(&items);
        assert_eq!(place.name(), Some("Romeland"));
        assert_eq!(place_of(&items[3..]), PlaceName::default());
    }

    #[test]
    fn equal_counts_pick_the_first_seen_place() {
        let mut timeline = Timeline::new();
        timeline.add("2024-05-01 09:00", None, "Ostia");
        timeline.add("2024-05-01 09:10", None, "Rome");
        assert_eq!(place_of(&timeline.sorted()).name(), Some("Ostia"));
    }
}
