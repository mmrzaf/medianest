//! Getting to know a library: whose photos are whose, where home is, which
//! photos belong together as moments and trips, and what is in them.
//!
//! A full rebuild judges the source of every asset, finds home, recomputes
//! every moment and trip, then looks at pictures the recognition model has
//! not seen and finds their tags. Afterwards, changes to capture times,
//! visibility and the trash are recorded by the catalog, and only the days
//! around them are recomputed, once things have been quiet for a moment;
//! new thumbnails are looked at the same way.

use std::borrow::Cow;

use chrono::{Datelike, NaiveDate};
use medianest_catalog::{LocalRange, Moment, MomentChanges, Trip};
use medianest_core::{AssetId, AssetSource, Day, Place};
use medianest_media::source::{SourceFacts, classify};
use serde::Serialize;

use crate::events::Event;
use crate::jobs::{JobContext, JobId, Lane};
use crate::moments::{self, Home, MOMENTS_PAGE_MIN_ITEMS};
use crate::{Error, Library, Result};

/// Changes when the rules or the grouping change, so libraries are rebuilt.
pub const MOMENTS_VERSION: u32 = 1;

/// Stable machine name of the job.
pub(crate) const JOB_KIND: &str = "moments";

const VERSION_KEY: &str = "moments_version";
const HOME_KEY: &str = "home";
/// Sources are judged and stored in batches of this many assets.
const SOURCE_BATCH: usize = 2_000;

/// Where home is, as found in the library and as chosen by the user.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HomeStatus {
    /// Found from where photos were taken, when the library was last rebuilt.
    pub found: Option<Home>,
    /// Chosen in the settings; it wins over the one found.
    pub chosen: Option<(f64, f64)>,
    /// The nearest town to the home in use.
    pub place: Option<Place>,
}

impl HomeStatus {
    /// The home moments are measured from.
    #[must_use]
    pub fn point(&self) -> Option<(f64, f64)> {
        self.chosen.or(self.found.map(|home| home.point()))
    }
}

/// Something that happened on today's date in an earlier year.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Memory {
    Trip(Trip),
    Moment(Moment),
}

impl Memory {
    #[must_use]
    pub const fn start_local(&self) -> i64 {
        match self {
            Self::Trip(trip) => trip.start_local,
            Self::Moment(moment) => moment.start_local,
        }
    }

    #[must_use]
    pub const fn item_count(&self) -> u64 {
        match self {
            Self::Trip(trip) => trip.item_count,
            Self::Moment(moment) => moment.item_count,
        }
    }

    #[must_use]
    pub const fn cover(&self) -> Option<AssetId> {
        match self {
            Self::Trip(trip) => trip.cover,
            Self::Moment(moment) => moment.cover,
        }
    }
}

/// A memory for today, and how long ago it was.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OnThisDay {
    pub years_ago: i32,
    pub memory: Memory,
}

/// The name the file had before the library added a short hash to avoid a
/// clash: `IMG_1~a1b2c3d4.jpg` → `IMG_1.jpg`.
fn original_name(name: &str) -> Cow<'_, str> {
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem, Some(extension)),
        None => (name, None),
    };
    let Some((before, hash)) = stem.rsplit_once('~') else {
        return Cow::Borrowed(name);
    };
    if before.is_empty() || hash.len() != 8 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Cow::Borrowed(name);
    }
    Cow::Owned(match extension {
        Some(extension) => format!("{before}.{extension}"),
        None => before.to_owned(),
    })
}

/// Ranges of local time to recompute for changes at `times`: the days of the
/// changes with one more day on each side, merged where they meet.
#[must_use]
pub fn affected_ranges(times: &[i64]) -> Vec<LocalRange> {
    let mut days: Vec<i32> = times
        .iter()
        .map(|time| Day::from_local_ms(*time).0)
        .collect();
    days.sort_unstable();
    days.dedup();
    let mut ranges: Vec<LocalRange> = Vec::new();
    for day in days {
        let range = LocalRange {
            start: Day(day.saturating_sub(1)).start_local_ms(),
            end: Day(day.saturating_add(2)).start_local_ms(),
        };
        match ranges.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => ranges.push(range),
        }
    }
    ranges
}

fn merge(mut ranges: Vec<LocalRange>) -> Vec<LocalRange> {
    ranges.sort_unstable_by_key(|range| range.start);
    let mut merged: Vec<LocalRange> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

fn add(total: &mut MomentChanges, more: MomentChanges) {
    total.moments_kept += more.moments_kept;
    total.moments_added += more.moments_added;
    total.moments_removed += more.moments_removed;
    total.trips_kept += more.trips_kept;
    total.trips_added += more.trips_added;
    total.trips_removed += more.trips_removed;
    total.assets_moved += more.assets_moved;
}

impl Library {
    /// The home found when moments were last rebuilt, if any. `None` when
    /// none was ever looked for.
    fn stored_home(&self) -> Result<Option<Option<Home>>> {
        Ok(self
            .read(|db| db.meta(HOME_KEY))?
            .and_then(|json| serde_json::from_str(&json).ok()))
    }

    /// Whether moments were built by this version of MediaNest.
    pub fn moments_up_to_date(&self) -> Result<bool> {
        let version = self
            .read(|db| db.meta(VERSION_KEY))?
            .and_then(|value| value.parse::<u32>().ok());
        Ok(version.is_some_and(|version| version >= MOMENTS_VERSION))
    }

    /// Rebuilds sources, home, moments and trips from scratch in the
    /// background. Fails when understanding the library is turned off.
    pub fn rebuild_moments(&self) -> Result<JobId> {
        if !self.settings().understand_library {
            return Err(Error::Invalid(
                "grouping into moments is turned off in the preferences".into(),
            ));
        }
        Ok(self.submit(
            JOB_KIND,
            "Getting to know your library",
            Lane::Background,
            |library, context| library.rebuild_everything(context),
        ))
    }

    /// Starts whatever moments and tags need: a full rebuild when moments
    /// were never built or were built by an older version, otherwise an
    /// update of the days that changed and a look at new pictures. Nothing
    /// starts while such a job is waiting or running; what changes meanwhile
    /// is taken care of afterwards. Returns the job, if one was started.
    pub fn schedule_understanding(&self) -> Option<JobId> {
        if !self.settings().understand_library || self.understanding_job().is_some() {
            return None;
        }
        if !self.moments_up_to_date().unwrap_or(false) {
            return self.rebuild_moments().ok();
        }
        let pending = self
            .read(|db| db.moments_pending())
            .is_ok_and(|(_, times)| !times.is_empty());
        let waiting = self.pictures_waiting();
        if !pending && !waiting {
            return None;
        }
        let title = if waiting {
            "Looking at photos"
        } else {
            "Updating moments"
        };
        Some(
            self.submit(JOB_KIND, title, Lane::Background, |library, context| {
                library.update_changed_days(context)
            }),
        )
    }

    /// The moments and tags job that is waiting or running, if any.
    #[must_use]
    pub fn understanding_job(&self) -> Option<JobId> {
        self.jobs()
            .into_iter()
            .find(|job| job.kind == JOB_KIND && !job.state.is_finished())
            .map(|job| job.id)
    }

    /// Stops every moments job, when understanding is turned off.
    pub(crate) fn stop_understanding(&self) {
        for job in self.jobs() {
            if job.kind == JOB_KIND && !job.state.is_finished() {
                self.cancel_job(job.id);
            }
        }
    }

    /// Chooses home, or with `None` goes back to the home found in the
    /// library. Moments are rebuilt; the rebuild job is returned.
    pub fn set_home(&self, home: Option<(f64, f64)>) -> Result<Option<JobId>> {
        if let Some((latitude, longitude)) = home {
            if medianest_core::GeoPoint::new(latitude, longitude, None).is_none() {
                return Err(Error::Invalid(format!(
                    "{latitude}, {longitude} is not a place on Earth"
                )));
            }
        }
        let mut settings = self.settings();
        if settings.home == home {
            return Ok(None);
        }
        settings.home = home;
        Ok(self.apply_settings(settings))
    }

    /// Where home is.
    pub fn home(&self) -> Result<HomeStatus> {
        let mut status = HomeStatus {
            found: self.stored_home()?.flatten(),
            chosen: self.settings().home,
            place: None,
        };
        status.place = status
            .point()
            .and_then(|(latitude, longitude)| {
                medianest_core::GeoPoint::new(latitude, longitude, None)
            })
            .and_then(medianest_media::geocode::reverse);
        Ok(status)
    }

    /// A trip or moment from an earlier year that started on `today`'s month
    /// and day, with at least [`MOMENTS_PAGE_MIN_ITEMS`] items: a trip if
    /// there is one, otherwise the largest moment.
    pub fn on_this_day(&self, today: NaiveDate) -> Result<Option<OnThisDay>> {
        let month_day = i64::from(today.month() * 100 + today.day());
        let year_start = NaiveDate::from_ymd_opt(today.year(), 1, 1)
            .map_or(i64::MIN, |date| Day::from_date(date).start_local_ms());
        let (trips, moments) = self.read(|db| {
            Ok((
                db.trips_on(month_day, year_start, MOMENTS_PAGE_MIN_ITEMS)?,
                db.moments_on(month_day, year_start, MOMENTS_PAGE_MIN_ITEMS)?,
            ))
        })?;
        let largest_trip = trips
            .into_iter()
            .max_by_key(|trip| (trip.item_count, trip.start_local));
        let memory = match largest_trip {
            Some(trip) => Some(Memory::Trip(trip)),
            None => moments
                .into_iter()
                .max_by_key(|moment| (moment.item_count, moment.start_local))
                .map(Memory::Moment),
        };
        Ok(memory.map(|memory| {
            let year = medianest_core::naive_from_local_ms(memory.start_local())
                .map_or(today.year(), |time| time.year());
            OnThisDay {
                years_ago: today.year() - year,
                memory,
            }
        }))
    }

    /// Judges the source of every asset and stores those that changed.
    /// Returns how many assets there are and how many changed.
    fn classify_sources(&self, context: &JobContext) -> Result<(usize, usize)> {
        let facts = self.read(|db| db.source_facts())?;
        context.set_total(facts.len() as u64 * 2);
        let mut changed = 0;
        for batch in facts.chunks(SOURCE_BATCH) {
            context.checkpoint()?;
            let updates: Vec<(AssetId, AssetSource)> = batch
                .iter()
                .filter_map(|row| {
                    let name = original_name(&row.name);
                    let judged = classify(&SourceFacts {
                        name: &name,
                        format: row.format,
                        camera_make: row.camera_make.as_deref(),
                        camera_model: row.camera_model.as_deref(),
                        screenshot: row.screenshot,
                        date_source: row.probed_source,
                    });
                    (judged != row.source).then_some((row.id, judged))
                })
                .collect();
            if !updates.is_empty() {
                self.write(|writer| writer.set_sources(&updates))?;
                changed += updates.len();
            }
            context.advance_by(batch.len() as u64);
        }
        Ok((facts.len(), changed))
    }

    /// Finds home from the library and stores it. Returns it.
    fn find_and_store_home(&self) -> Result<Option<Home>> {
        let locations = self.read(|db| db.moment_locations())?;
        let found = moments::find_home(locations);
        let json = serde_json::to_string(&found).unwrap_or_else(|_| "null".into());
        self.write(|writer| writer.set_meta(HOME_KEY, &json))?;
        Ok(found)
    }

    fn rebuild_everything(&self, context: &JobContext) -> Result<String> {
        context.checkpoint()?;
        context.set_current("Sorting photos by source");
        let (assets, changed_sources) = self.classify_sources(context)?;
        if changed_sources > 0 {
            self.emit(Event::ContentChanged);
        }

        context.checkpoint()?;
        context.set_current("Finding home");
        // Changes recorded after this point are left for the next update.
        let (newest, _) = self.read(|db| db.moments_pending())?;
        let found = self.find_and_store_home()?;
        let home = self.settings().home.or(found.map(|home| home.point()));

        context.checkpoint()?;
        context.set_current("Grouping into moments");
        let items = self.read(|db| db.moment_items(LocalRange::ALL))?;
        context.set_total((assets + items.len()) as u64);
        context.checkpoint()?;
        let plan = moments::plan(&items, home);
        context.checkpoint()?;
        let changes = self
            .write(|writer| writer.replace_moments(LocalRange::ALL, &plan.trips, &plan.moments))?;
        self.write(|writer| {
            writer.clear_moments_pending(newest)?;
            writer.set_meta(VERSION_KEY, &MOMENTS_VERSION.to_string())
        })?;
        context.advance_by(items.len() as u64);
        self.emit(Event::MomentsChanged);
        tracing::info!(?changes, changed_sources, "moments rebuilt");
        let looked = self.look_at_pictures(context)?;
        self.recognize(None)?;
        Ok(summary(plan.moments.len(), plan.trips.len(), looked))
    }

    /// Brings the moments around recorded changes up to date, then looks at
    /// new pictures and finds their tags.
    fn update_changed_days(&self, context: &JobContext) -> Result<String> {
        context.checkpoint()?;
        let (newest, times) = self.read(|db| db.moments_pending())?;
        let moments_changed = if times.is_empty() {
            false
        } else {
            match self.update_moments(context, newest, &times)? {
                Some(changed) => changed,
                // Home moved: everything was rebuilt.
                None => return self.finish_summary(0),
            }
        };
        let looked = self.look_at_pictures(context)?;
        if moments_changed || looked > 0 {
            self.recognize(None)?;
        }
        self.finish_summary(looked)
    }

    /// The moments of the days around `times`. Returns whether any changed,
    /// or `None` when home moved and everything was rebuilt instead.
    fn update_moments(
        &self,
        context: &JobContext,
        newest: i64,
        times: &[i64],
    ) -> Result<Option<bool>> {
        // Home moving changes every distance: rebuild everything instead.
        let found = moments::find_home(self.read(|db| db.moment_locations())?);
        let chosen = self.settings().home;
        let stored = self.stored_home()?;
        let before = stored.map(|stored| chosen.or(stored.map(|home| home.point())));
        let now = chosen.or(found.map(|home| home.point()));
        if before != Some(now) {
            self.rebuild_everything(context)?;
            return Ok(None);
        }
        if stored != Some(found) {
            let json = serde_json::to_string(&found).unwrap_or_else(|_| "null".into());
            self.write(|writer| writer.set_meta(HOME_KEY, &json))?;
        }

        // Whether a pause ends a moment depends on the pauses near it, so a
        // change reaches as far as the pauses its neighbours are judged by.
        let mut ranges = Vec::new();
        for range in affected_ranges(times) {
            ranges.push(self.read(|db| db.widen_by_items(range, moments::GAP_WINDOW))?);
        }
        let mut ranges = merge(ranges);
        loop {
            let mut grown = Vec::with_capacity(ranges.len());
            for range in &ranges {
                grown.push(self.read(|db| db.moment_range_around(*range))?);
            }
            let grown = merge(grown);
            if grown == ranges {
                break;
            }
            ranges = grown;
        }
        context.set_total(ranges.len() as u64);
        let mut total = MomentChanges::default();
        for range in ranges {
            context.checkpoint()?;
            // The items on each side only give context for judging pauses.
            let around = self.read(|db| db.widen_by_items(range, moments::GAP_WINDOW))?;
            let items = self.read(|db| db.moment_items(around))?;
            let inside = |item: &medianest_catalog::MomentItem| {
                (range.start..range.end).contains(&item.taken_local)
            };
            let first = items.iter().position(inside).unwrap_or(items.len());
            let end = items
                .iter()
                .rposition(inside)
                .map_or(first, |last| last + 1);
            let plan = moments::plan_window(&items, first..end, now);
            let changes =
                self.write(|writer| writer.replace_moments(range, &plan.trips, &plan.moments))?;
            add(&mut total, changes);
            context.advance();
        }
        self.write(|writer| writer.clear_moments_pending(newest))?;
        if !total.is_empty() {
            self.emit(Event::MomentsChanged);
        }
        Ok(Some(!total.is_empty()))
    }

    fn finish_summary(&self, looked: usize) -> Result<String> {
        let counts = self.read(|db| db.moment_counts())?;
        Ok(summary(
            usize::try_from(counts.moments).unwrap_or(usize::MAX),
            usize::try_from(counts.trips).unwrap_or(usize::MAX),
            looked,
        ))
    }
}

fn summary(moments: usize, trips: usize, looked: usize) -> String {
    let mut parts = vec![match moments {
        1 => "1 moment".to_owned(),
        n => format!("{n} moments"),
    }];
    match trips {
        0 => {}
        1 => parts.push("1 trip".to_owned()),
        n => parts.push(format!("{n} trips")),
    }
    match looked {
        0 => {}
        1 => parts.push("looked at 1 photo".to_owned()),
        n => parts.push(format!("looked at {n} photos")),
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        medianest_core::local_ms_from_naive(
            chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").expect("date"),
        )
    }

    #[test]
    fn library_suffixes_are_removed_from_names() {
        assert_eq!(original_name("IMG_1~a1b2c3d4.jpg"), "IMG_1.jpg");
        assert_eq!(
            original_name("IMG-20230701-WA0001~0f0f0f0f.jpeg"),
            "IMG-20230701-WA0001.jpeg"
        );
        assert_eq!(original_name("notes~a1b2c3d4"), "notes");
        for unchanged in [
            "IMG_1.jpg",
            "a~b.jpg",
            "x~a1b2c3d4e.jpg",
            "~a1b2c3d4.jpg",
            "s~zzzzzzzz.png",
        ] {
            assert_eq!(original_name(unchanged), unchanged);
        }
    }

    #[test]
    fn changed_days_grow_by_a_day_on_each_side_and_merge() {
        let ranges = affected_ranges(&[
            at("2024-05-10 12:00"),
            at("2024-05-10 13:00"),
            at("2024-05-12 09:00"),
            at("2024-08-01 00:30"),
        ]);
        assert_eq!(
            ranges,
            vec![
                LocalRange {
                    start: at("2024-05-09 00:00"),
                    end: at("2024-05-14 00:00"),
                },
                LocalRange {
                    start: at("2024-07-31 00:00"),
                    end: at("2024-08-03 00:00"),
                },
            ]
        );
        assert!(affected_ranges(&[]).is_empty());
        assert_eq!(
            merge(vec![
                LocalRange { start: 5, end: 9 },
                LocalRange { start: 1, end: 5 },
                LocalRange { start: 20, end: 30 },
            ]),
            vec![
                LocalRange { start: 1, end: 9 },
                LocalRange { start: 20, end: 30 }
            ]
        );
    }

    #[test]
    fn summaries_count_moments_and_trips() {
        assert_eq!(summary(1, 0, 0), "1 moment");
        assert_eq!(summary(12, 1, 0), "12 moments · 1 trip");
        assert_eq!(
            summary(40, 3, 250),
            "40 moments · 3 trips · looked at 250 photos"
        );
        assert_eq!(summary(2, 0, 1), "2 moments · looked at 1 photo");
    }
}
