//! Moments and trips: what the catalog stores about them and how a time
//! range of them is replaced.
//!
//! Moments and trips are computed elsewhere from [`MomentItem`]s and handed
//! back as drafts. [`Writer::replace_moments`] stores the drafts for a range
//! of local time in one transaction, keeping the ids of moments and trips
//! that still hold mostly the same assets.

use std::collections::HashMap;

use medianest_core::{
    AssetId, AssetSource, DateSource, Format, MediaKind, MomentId, MomentKind, TripId, now_ms,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::convert::{code, u64_of};
use crate::db::Db;
use crate::writer::Writer;
use crate::{CatalogError, Result};

/// The place of a moment or a trip. `city` is empty when its items share no
/// town; then `region` or `country` names it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceName {
    pub city: Option<String>,
    pub region: Option<String>,
    pub country: Option<String>,
    /// ISO 3166-1 alpha-2 country code.
    pub country_code: Option<String>,
}

impl PlaceName {
    /// The most specific name known: the city, else the region, else the country.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        [&self.city, &self.region, &self.country]
            .into_iter()
            .find_map(|value| value.as_deref().filter(|text| !text.is_empty()))
    }
}

/// A run of photos and videos taken close together in time and place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    pub id: MomentId,
    /// Local capture time of the first item.
    pub start_local: i64,
    /// Local capture time of the last item.
    pub end_local: i64,
    pub kind: MomentKind,
    pub trip: Option<TripId>,
    pub cover: Option<AssetId>,
    pub item_count: u64,
    pub place: PlaceName,
    /// Median distance of its items from home, when both are known.
    pub distance_km: Option<f64>,
    /// A title chosen by the user.
    pub user_title: Option<String>,
    pub updated_ms: i64,
}

/// What a moment is called, before wording and translation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MomentName {
    /// Where it happened, such as "Sintra".
    Place(String),
    /// What its pictures mostly show, such as "Beach".
    Tag(String),
    /// Nothing better is known than the day it started.
    Day,
}

/// Tags of the suggested list that tell the light or the weather, not what
/// a moment was about. They describe a moment but never name it.
const CONDITION_TAGS: [&str; 3] = ["night", "sky", "sunset"];

impl Moment {
    /// The name of a moment that is not part of a trip: its place if it has
    /// one, else the most distinctive of its `tags` (see
    /// [`crate::Db::moment_tags`]) that says what it was about, else its day.
    #[must_use]
    pub fn name(&self, tags: &[String]) -> MomentName {
        if let Some(place) = self.place.name() {
            return MomentName::Place(place.to_owned());
        }
        let subject = tags
            .iter()
            .find(|tag| !CONDITION_TAGS.contains(&tag.to_lowercase().as_str()));
        match subject {
            Some(tag) => {
                let mut letters = tag.chars();
                let first = letters.next().into_iter().flat_map(char::to_uppercase);
                MomentName::Tag(first.chain(letters).collect())
            }
            None => MomentName::Day,
        }
    }
}

/// Consecutive moments spent far from home.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trip {
    pub id: TripId,
    pub start_local: i64,
    pub end_local: i64,
    pub cover: Option<AssetId>,
    pub item_count: u64,
    pub place: PlaceName,
    pub distance_km: Option<f64>,
    pub user_title: Option<String>,
    pub updated_ms: i64,
}

/// What moments are computed from: one photo or video that takes part.
#[derive(Clone, Debug, PartialEq)]
pub struct MomentItem {
    pub id: AssetId,
    pub taken_local: i64,
    /// Latitude and longitude.
    pub location: Option<(f64, f64)>,
    pub place: PlaceName,
    pub favorite: bool,
    pub rating: u8,
    pub kind: MediaKind,
}

/// A computed moment, ready to be stored.
#[derive(Clone, Debug, PartialEq)]
pub struct MomentDraft {
    pub start_local: i64,
    pub end_local: i64,
    pub kind: MomentKind,
    /// Index of its trip in the trips handed over with it.
    pub trip: Option<usize>,
    pub cover: Option<AssetId>,
    pub place: PlaceName,
    pub distance_km: Option<f64>,
    pub members: Vec<AssetId>,
}

/// A computed trip, ready to be stored. Its assets are those of the moments
/// that point at it.
#[derive(Clone, Debug, PartialEq)]
pub struct TripDraft {
    pub start_local: i64,
    pub end_local: i64,
    pub cover: Option<AssetId>,
    pub item_count: u64,
    pub place: PlaceName,
    pub distance_km: Option<f64>,
}

/// A half-open range of local capture times, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalRange {
    pub start: i64,
    pub end: i64,
}

impl LocalRange {
    /// All of time.
    pub const ALL: Self = Self {
        start: i64::MIN,
        end: i64::MAX,
    };

    #[must_use]
    pub const fn contains(&self, local_ms: i64) -> bool {
        local_ms >= self.start && local_ms < self.end
    }
}

/// How a range of moments changed when it was replaced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct MomentChanges {
    pub moments_kept: usize,
    pub moments_added: usize,
    pub moments_removed: usize,
    pub trips_kept: usize,
    pub trips_added: usize,
    pub trips_removed: usize,
    /// Assets whose moment changed.
    pub assets_moved: usize,
}

impl MomentChanges {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.moments_added == 0
            && self.moments_removed == 0
            && self.trips_added == 0
            && self.trips_removed == 0
            && self.assets_moved == 0
    }
}

/// What the source of an asset is judged from, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFactsRow {
    pub id: AssetId,
    pub name: String,
    pub format: Format,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub screenshot: bool,
    /// Where the date read from the file came from, before any manual change.
    pub probed_source: DateSource,
    pub source: AssetSource,
}

/// Number of moments, trips and day outs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MomentCounts {
    pub moments: u64,
    pub trips: u64,
    pub day_outs: u64,
}

/// `month * 100 + day` of a local time.
#[must_use]
pub fn month_day(local_ms: i64) -> i64 {
    use chrono::Datelike;
    medianest_core::naive_from_local_ms(local_ms)
        .map_or(0, |time| i64::from(time.month() * 100 + time.day()))
}

/// SQL condition, on assets aliased `a`, for those that take part in moments:
/// a trustworthy date, a camera or unknown source, visible, and not the video
/// half of a Live Photo.
#[must_use]
pub fn moment_eligible_sql() -> String {
    let sources: Vec<String> = AssetSource::ALL
        .iter()
        .filter(|source| source.takes_part_in_moments())
        .map(|source| source.code().to_string())
        .collect();
    format!(
        "a.taken_local IS NOT NULL AND a.taken_confidence >= {} AND a.source IN ({}) \
         AND a.trashed_ms IS NULL AND a.hidden = 0 AND a.live_component = 0",
        medianest_core::Confidence::Medium.code(),
        sources.join(", ")
    )
}

const MOMENT_COLUMNS: &str = "m.id, m.start_local, m.end_local, m.kind, m.trip_id, m.cover_id, \
    m.item_count, m.place_city, m.place_region, m.place_country, m.place_cc, m.distance_km, \
    m.user_title, m.updated_ms";

const TRIP_COLUMNS: &str = "t.id, t.start_local, t.end_local, t.cover_id, t.item_count, \
    t.place_city, t.place_region, t.place_country, t.place_cc, t.distance_km, t.user_title, \
    t.updated_ms";

fn place_from_row(row: &Row<'_>, first: usize) -> rusqlite::Result<PlaceName> {
    Ok(PlaceName {
        city: row.get(first)?,
        region: row.get(first + 1)?,
        country: row.get(first + 2)?,
        country_code: row.get(first + 3)?,
    })
}

fn moment_from_row(row: &Row<'_>) -> rusqlite::Result<Moment> {
    Ok(Moment {
        id: MomentId(row.get(0)?),
        start_local: row.get(1)?,
        end_local: row.get(2)?,
        kind: code(3, MomentKind::from_code(row.get(3)?))?,
        trip: row.get::<_, Option<i64>>(4)?.map(TripId),
        cover: row.get::<_, Option<i64>>(5)?.map(AssetId),
        item_count: u64_of(row.get(6)?),
        place: place_from_row(row, 7)?,
        distance_km: row.get(11)?,
        user_title: row.get(12)?,
        updated_ms: row.get(13)?,
    })
}

fn trip_from_row(row: &Row<'_>) -> rusqlite::Result<Trip> {
    Ok(Trip {
        id: TripId(row.get(0)?),
        start_local: row.get(1)?,
        end_local: row.get(2)?,
        cover: row.get::<_, Option<i64>>(3)?.map(AssetId),
        item_count: u64_of(row.get(4)?),
        place: place_from_row(row, 5)?,
        distance_km: row.get(9)?,
        user_title: row.get(10)?,
        updated_ms: row.get(11)?,
    })
}

fn collect<T>(
    connection: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    map: fn(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut statement = connection.prepare_cached(sql)?;
    let rows = statement.query_map(params, map)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Db {
    /// Every moment, newest first.
    pub fn moments(&self) -> Result<Vec<Moment>> {
        collect(
            &self.conn,
            &format!(
                "SELECT {MOMENT_COLUMNS} FROM moments m ORDER BY m.start_local DESC, m.id DESC"
            ),
            [],
            moment_from_row,
        )
    }

    /// Every trip, newest first.
    pub fn trips(&self) -> Result<Vec<Trip>> {
        collect(
            &self.conn,
            &format!("SELECT {TRIP_COLUMNS} FROM trips t ORDER BY t.start_local DESC, t.id DESC"),
            [],
            trip_from_row,
        )
    }

    pub fn moment(&self, id: MomentId) -> Result<Moment> {
        self.conn
            .query_row(
                &format!("SELECT {MOMENT_COLUMNS} FROM moments m WHERE m.id = ?"),
                [id.get()],
                moment_from_row,
            )
            .optional()?
            .ok_or(CatalogError::NotFound("moment"))
    }

    pub fn trip(&self, id: TripId) -> Result<Trip> {
        self.conn
            .query_row(
                &format!("SELECT {TRIP_COLUMNS} FROM trips t WHERE t.id = ?"),
                [id.get()],
                trip_from_row,
            )
            .optional()?
            .ok_or(CatalogError::NotFound("trip"))
    }

    /// The moments of a trip, oldest first.
    pub fn trip_moments(&self, trip: TripId) -> Result<Vec<Moment>> {
        collect(
            &self.conn,
            &format!(
                "SELECT {MOMENT_COLUMNS} FROM moments m WHERE m.trip_id = ? ORDER BY m.start_local"
            ),
            [trip.get()],
            moment_from_row,
        )
    }

    /// The moment an asset belongs to, if any.
    pub fn moment_of(&self, asset: AssetId) -> Result<Option<Moment>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {MOMENT_COLUMNS} FROM assets a JOIN moments m ON m.id = a.moment_id \
                     WHERE a.id = ?"
                ),
                [asset.get()],
                moment_from_row,
            )
            .optional()?)
    }

    /// Moments that started on a month and day (`month * 100 + day`) before
    /// `before_local`, with at least `min_items` items, newest first.
    pub fn moments_on(
        &self,
        month_day: i64,
        before_local: i64,
        min_items: u64,
    ) -> Result<Vec<Moment>> {
        collect(
            &self.conn,
            &format!(
                "SELECT {MOMENT_COLUMNS} FROM moments m WHERE m.month_day = ? AND m.start_local < ? \
                 AND m.item_count >= ? ORDER BY m.start_local DESC"
            ),
            params![month_day, before_local, crate::convert::i64_of(min_items)],
            moment_from_row,
        )
    }

    /// Trips that started on a month and day before `before_local`, with at
    /// least `min_items` items, newest first.
    pub fn trips_on(&self, month_day: i64, before_local: i64, min_items: u64) -> Result<Vec<Trip>> {
        collect(
            &self.conn,
            &format!(
                "SELECT {TRIP_COLUMNS} FROM trips t WHERE t.month_day = ? AND t.start_local < ? \
                 AND t.item_count >= ? ORDER BY t.start_local DESC"
            ),
            params![month_day, before_local, crate::convert::i64_of(min_items)],
            trip_from_row,
        )
    }

    pub fn moment_counts(&self) -> Result<MomentCounts> {
        Ok(self.conn.query_row(
            "SELECT (SELECT count(*) FROM moments), (SELECT count(*) FROM trips), \
             (SELECT count(*) FROM moments WHERE kind = ?)",
            [MomentKind::DayOut.code()],
            |row| {
                Ok(MomentCounts {
                    moments: u64_of(row.get(0)?),
                    trips: u64_of(row.get(1)?),
                    day_outs: u64_of(row.get(2)?),
                })
            },
        )?)
    }

    /// Number of assets per source, among those not trashed.
    pub fn source_counts(&self) -> Result<Vec<(AssetSource, u64)>> {
        let mut statement = self.conn.prepare(
            "SELECT source, count(*) FROM assets WHERE trashed_ms IS NULL AND live_component = 0 \
             GROUP BY source ORDER BY source",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                code(0, AssetSource::from_code(row.get(0)?))?,
                u64_of(row.get(1)?),
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The assets that take part in moments within `range`, in capture order.
    pub fn moment_items(&self, range: LocalRange) -> Result<Vec<MomentItem>> {
        let sql = format!(
            "SELECT a.id, a.taken_local, a.latitude, a.longitude, a.place_city, a.place_region, \
             a.place_country, a.place_cc, a.favorite, a.rating, a.kind FROM assets a \
             WHERE {} AND a.taken_local >= ? AND a.taken_local < ? ORDER BY a.taken_local, a.id",
            moment_eligible_sql()
        );
        collect(&self.conn, &sql, params![range.start, range.end], |row| {
            let latitude: Option<f64> = row.get(2)?;
            let longitude: Option<f64> = row.get(3)?;
            Ok(MomentItem {
                id: AssetId(row.get(0)?),
                taken_local: row.get(1)?,
                location: latitude.zip(longitude),
                place: place_from_row(row, 4)?,
                favorite: row.get::<_, i64>(8)? != 0,
                rating: u8::try_from(row.get::<_, i64>(9)?).unwrap_or(0),
                kind: code(10, MediaKind::from_code(row.get(10)?))?,
            })
        })
    }

    /// Capture times and coordinates of every geotagged asset that takes part
    /// in moments, for finding home.
    pub fn moment_locations(&self) -> Result<Vec<(i64, f64, f64)>> {
        let sql = format!(
            "SELECT a.taken_local, a.latitude, a.longitude FROM assets a \
             WHERE {} AND a.latitude IS NOT NULL AND a.longitude IS NOT NULL",
            moment_eligible_sql()
        );
        collect(&self.conn, &sql, [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
    }

    /// Capture times recorded as changed since moments were last brought up
    /// to date, and the newest record's id.
    pub fn moments_pending(&self) -> Result<(i64, Vec<i64>)> {
        let newest: i64 = self.conn.query_row(
            "SELECT coalesce(max(id), 0) FROM moments_pending",
            [],
            |row| row.get(0),
        )?;
        let times = collect(
            &self.conn,
            "SELECT DISTINCT local_ms FROM moments_pending WHERE id <= ? ORDER BY local_ms",
            [newest],
            |row| row.get(0),
        )?;
        Ok((newest, times))
    }

    /// `range` grown to take in the `count` items that take part in moments
    /// before it and the `count` after it (fewer at the ends of the library).
    pub fn widen_by_items(&self, range: LocalRange, count: usize) -> Result<LocalRange> {
        let skip = i64::try_from(count.saturating_sub(1)).unwrap_or(i64::MAX);
        let eligible = moment_eligible_sql();
        let edge = |before: bool| -> Result<Option<i64>> {
            let (compare, order, bound) = if before {
                ("<", "DESC", range.start)
            } else {
                (">=", "ASC", range.end)
            };
            let sql = format!(
                "SELECT a.taken_local FROM assets a WHERE {eligible} AND a.taken_local {compare} ?1 \
                 ORDER BY a.taken_local {order} LIMIT 1 OFFSET ?2"
            );
            Ok(self
                .conn
                .query_row(&sql, params![bound, skip], |row| row.get(0))
                .optional()?)
        };
        if count == 0 {
            return Ok(range);
        }
        let first_sql =
            format!("SELECT min(a.taken_local), max(a.taken_local) FROM assets a WHERE {eligible}");
        let (first, last): (Option<i64>, Option<i64>) =
            self.conn
                .query_row(&first_sql, [], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(LocalRange {
            start: edge(true)?
                .or(first)
                .map_or(range.start, |t| t.min(range.start)),
            end: edge(false)?
                .or(last)
                .map_or(range.end, |t| t.saturating_add(1).max(range.end)),
        })
    }

    /// `range` grown until it holds every moment and trip that touches it.
    pub fn moment_range_around(&self, range: LocalRange) -> Result<LocalRange> {
        let mut range = range;
        loop {
            let (start, end): (Option<i64>, Option<i64>) = self.conn.query_row(
                "SELECT min(s), max(e) FROM ( \
                   SELECT start_local AS s, end_local AS e FROM moments WHERE end_local >= ?1 AND start_local < ?2 \
                   UNION ALL \
                   SELECT start_local, end_local FROM trips WHERE end_local >= ?1 AND start_local < ?2)",
                params![range.start, range.end],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let grown = LocalRange {
                start: start.map_or(range.start, |start| start.min(range.start)),
                end: end.map_or(range.end, |end| end.saturating_add(1).max(range.end)),
            };
            if grown == range {
                return Ok(range);
            }
            range = grown;
        }
    }

    /// What every asset's source is judged from.
    pub fn source_facts(&self) -> Result<Vec<SourceFactsRow>> {
        collect(
            &self.conn,
            "SELECT id, name, format, camera_make, camera_model, screenshot, probed_source, source \
             FROM assets ORDER BY id",
            [],
            |row| {
                let format: String = row.get(2)?;
                Ok(SourceFactsRow {
                    id: AssetId(row.get(0)?),
                    name: row.get(1)?,
                    format: code(2, Format::from_code(&format))?,
                    camera_make: row.get(3)?,
                    camera_model: row.get(4)?,
                    screenshot: row.get::<_, i64>(5)? != 0,
                    probed_source: DateSource::from_code(row.get(6)?)
                        .unwrap_or(DateSource::Unknown),
                    source: AssetSource::from_code(row.get(7)?).unwrap_or_default(),
                })
            },
        )
    }
}

/// Gives each new group the id of the old group it shares the most members
/// with. Each old id is used at most once; ties go to the smaller id.
///
/// `old` holds `(id, members)`; the result has one entry per `new` group.
#[must_use]
pub fn match_ids(old: &[(i64, Vec<AssetId>)], new: &[Vec<AssetId>]) -> Vec<Option<i64>> {
    let mut owner: HashMap<AssetId, usize> = HashMap::new();
    for (index, (_, members)) in old.iter().enumerate() {
        for member in members {
            owner.insert(*member, index);
        }
    }
    // (shared members, old id, new index)
    let mut candidates: Vec<(usize, i64, usize)> = Vec::new();
    let mut shared: HashMap<usize, usize> = HashMap::new();
    for (new_index, members) in new.iter().enumerate() {
        shared.clear();
        for member in members {
            if let Some(old_index) = owner.get(member) {
                *shared.entry(*old_index).or_default() += 1;
            }
        }
        for (old_index, count) in &shared {
            candidates.push((*count, old[*old_index].0, new_index));
        }
    }
    candidates.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut result = vec![None; new.len()];
    let mut used = std::collections::HashSet::new();
    for (_, old_id, new_index) in candidates {
        if result[new_index].is_none() && !used.contains(&old_id) {
            result[new_index] = Some(old_id);
            used.insert(old_id);
        }
    }
    result
}

fn ids_in(transaction: &Transaction<'_>, sql: &str, range: LocalRange) -> Result<Vec<i64>> {
    collect(transaction, sql, params![range.start, range.end], |row| {
        row.get(0)
    })
}

/// Members of the stored groups `ids`, from `(group, asset)` rows.
fn members_by_group(
    transaction: &Transaction<'_>,
    sql: &str,
    range: LocalRange,
    ids: &[i64],
) -> Result<Vec<(i64, Vec<AssetId>)>> {
    let rows: Vec<(i64, i64)> =
        collect(transaction, sql, params![range.start, range.end], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
    let mut groups: HashMap<i64, Vec<AssetId>> = ids.iter().map(|id| (*id, Vec::new())).collect();
    for (group, asset) in rows {
        groups.entry(group).or_default().push(AssetId(asset));
    }
    let mut groups: Vec<(i64, Vec<AssetId>)> = groups.into_iter().collect();
    groups.sort_unstable_by_key(|(id, _)| *id);
    Ok(groups)
}

impl Writer {
    /// Replaces the moments and trips of `range` with freshly computed ones,
    /// in one transaction. `range` must hold every moment and trip that
    /// touches it (see [`Db::moment_range_around`]), and the drafts must lie
    /// within it.
    ///
    /// A new moment keeps the id of the old moment it shares the most assets
    /// with, and so does a new trip; old ones left without a match are
    /// deleted. Only assets whose moment changes are written.
    pub fn replace_moments(
        &mut self,
        range: LocalRange,
        trips: &[TripDraft],
        moments: &[MomentDraft],
    ) -> Result<MomentChanges> {
        if moments
            .iter()
            .any(|moment| moment.trip.is_some_and(|trip| trip >= trips.len()))
        {
            return Err(CatalogError::Invalid(
                "a moment points at a missing trip".into(),
            ));
        }
        let now = now_ms();
        let transaction = self.tx()?;
        let mut changes = MomentChanges::default();

        let old_moment_ids = ids_in(
            &transaction,
            "SELECT id FROM moments WHERE end_local >= ?1 AND start_local < ?2",
            range,
        )?;
        let old_trip_ids = ids_in(
            &transaction,
            "SELECT id FROM trips WHERE end_local >= ?1 AND start_local < ?2",
            range,
        )?;
        let old_moments = members_by_group(
            &transaction,
            "SELECT m.id, a.id FROM moments m JOIN assets a ON a.moment_id = m.id \
             WHERE m.end_local >= ?1 AND m.start_local < ?2",
            range,
            &old_moment_ids,
        )?;
        let old_trips = members_by_group(
            &transaction,
            "SELECT m.trip_id, a.id FROM trips t JOIN moments m ON m.trip_id = t.id \
             JOIN assets a ON a.moment_id = m.id WHERE t.end_local >= ?1 AND t.start_local < ?2",
            range,
            &old_trip_ids,
        )?;

        // Trips first: moments refer to them.
        let mut trip_members: Vec<Vec<AssetId>> = vec![Vec::new(); trips.len()];
        for moment in moments {
            if let Some(trip) = moment.trip {
                trip_members[trip].extend_from_slice(&moment.members);
            }
        }
        let matched_trips = match_ids(&old_trips, &trip_members);
        let mut trip_ids = Vec::with_capacity(trips.len());
        for (draft, matched) in trips.iter().zip(&matched_trips) {
            let id = match matched {
                Some(id) => {
                    update_trip(&transaction, *id, draft, now)?;
                    changes.trips_kept += 1;
                    *id
                }
                None => {
                    changes.trips_added += 1;
                    insert_trip(&transaction, draft, now)?
                }
            };
            trip_ids.push(id);
        }

        let new_members: Vec<Vec<AssetId>> = moments
            .iter()
            .map(|moment| moment.members.clone())
            .collect();
        let matched_moments = match_ids(&old_moments, &new_members);
        let mut moment_ids = Vec::with_capacity(moments.len());
        for (draft, matched) in moments.iter().zip(&matched_moments) {
            let trip = draft.trip.map(|index| trip_ids[index]);
            let id = match matched {
                Some(id) => {
                    update_moment(&transaction, *id, draft, trip, now)?;
                    changes.moments_kept += 1;
                    *id
                }
                None => {
                    changes.moments_added += 1;
                    insert_moment(&transaction, draft, trip, now)?
                }
            };
            moment_ids.push(id);
        }

        // Assets: from where they were to where they are now.
        let mut before: HashMap<AssetId, i64> = HashMap::new();
        for (id, members) in &old_moments {
            for member in members {
                before.insert(*member, *id);
            }
        }
        {
            let mut statement =
                transaction.prepare_cached("UPDATE assets SET moment_id = ? WHERE id = ?")?;
            for (draft, id) in moments.iter().zip(&moment_ids) {
                for member in &draft.members {
                    if before.remove(member) != Some(*id) {
                        statement.execute(params![id, member.get()])?;
                        changes.assets_moved += 1;
                    }
                }
            }
            for member in before.keys() {
                statement.execute(params![Option::<i64>::None, member.get()])?;
                changes.assets_moved += 1;
            }
        }

        let kept_moments: std::collections::HashSet<i64> = moment_ids.iter().copied().collect();
        for id in old_moment_ids
            .iter()
            .filter(|id| !kept_moments.contains(id))
        {
            transaction.execute("DELETE FROM moments WHERE id = ?", [id])?;
            changes.moments_removed += 1;
        }
        let kept_trips: std::collections::HashSet<i64> = trip_ids.iter().copied().collect();
        for id in old_trip_ids.iter().filter(|id| !kept_trips.contains(id)) {
            transaction.execute("DELETE FROM trips WHERE id = ?", [id])?;
            changes.trips_removed += 1;
        }
        transaction.commit()?;
        Ok(changes)
    }

    /// Forgets recorded changes up to and including `newest`.
    pub fn clear_moments_pending(&mut self, newest: i64) -> Result<()> {
        self.conn()
            .execute("DELETE FROM moments_pending WHERE id <= ?", [newest])?;
        Ok(())
    }

    /// Stores the judged source of assets.
    pub fn set_sources(&mut self, sources: &[(AssetId, AssetSource)]) -> Result<()> {
        let transaction = self.tx()?;
        {
            let mut statement =
                transaction.prepare_cached("UPDATE assets SET source = ? WHERE id = ?")?;
            for (id, source) in sources {
                statement.execute(params![source.code(), id.get()])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }
}

fn place_params(place: &PlaceName) -> [Option<&str>; 4] {
    [
        place.city.as_deref(),
        place.region.as_deref(),
        place.country.as_deref(),
        place.country_code.as_deref(),
    ]
}

fn insert_trip(transaction: &Transaction<'_>, draft: &TripDraft, now: i64) -> Result<i64> {
    let [city, region, country, cc] = place_params(&draft.place);
    transaction
        .prepare_cached(
            "INSERT INTO trips (start_local, end_local, month_day, cover_id, item_count, place_city, \
             place_region, place_country, place_cc, distance_km, updated_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )?
        .execute(params![
            draft.start_local,
            draft.end_local,
            month_day(draft.start_local),
            draft.cover.map(AssetId::get),
            crate::convert::i64_of(draft.item_count),
            city,
            region,
            country,
            cc,
            draft.distance_km,
            now
        ])?;
    Ok(transaction.last_insert_rowid())
}

fn update_trip(transaction: &Transaction<'_>, id: i64, draft: &TripDraft, now: i64) -> Result<()> {
    let [city, region, country, cc] = place_params(&draft.place);
    transaction
        .prepare_cached(
            "UPDATE trips SET start_local = ?2, end_local = ?3, month_day = ?4, cover_id = ?5, \
             item_count = ?6, place_city = ?7, place_region = ?8, place_country = ?9, place_cc = ?10, \
             distance_km = ?11, updated_ms = ?12 WHERE id = ?1 AND NOT (start_local IS ?2 \
             AND end_local IS ?3 AND cover_id IS ?5 AND item_count IS ?6 AND place_city IS ?7 \
             AND place_region IS ?8 AND place_country IS ?9 AND place_cc IS ?10 AND distance_km IS ?11)",
        )?
        .execute(params![
            id,
            draft.start_local,
            draft.end_local,
            month_day(draft.start_local),
            draft.cover.map(AssetId::get),
            crate::convert::i64_of(draft.item_count),
            city,
            region,
            country,
            cc,
            draft.distance_km,
            now
        ])?;
    Ok(())
}

fn insert_moment(
    transaction: &Transaction<'_>,
    draft: &MomentDraft,
    trip: Option<i64>,
    now: i64,
) -> Result<i64> {
    let [city, region, country, cc] = place_params(&draft.place);
    transaction
        .prepare_cached(
            "INSERT INTO moments (start_local, end_local, month_day, kind, trip_id, cover_id, item_count, \
             place_city, place_region, place_country, place_cc, distance_km, updated_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )?
        .execute(params![
            draft.start_local,
            draft.end_local,
            month_day(draft.start_local),
            draft.kind.code(),
            trip,
            draft.cover.map(AssetId::get),
            crate::convert::i64_of(draft.members.len() as u64),
            city,
            region,
            country,
            cc,
            draft.distance_km,
            now
        ])?;
    Ok(transaction.last_insert_rowid())
}

fn update_moment(
    transaction: &Transaction<'_>,
    id: i64,
    draft: &MomentDraft,
    trip: Option<i64>,
    now: i64,
) -> Result<()> {
    let [city, region, country, cc] = place_params(&draft.place);
    transaction
        .prepare_cached(
            "UPDATE moments SET start_local = ?2, end_local = ?3, month_day = ?4, kind = ?5, trip_id = ?6, \
             cover_id = ?7, item_count = ?8, place_city = ?9, place_region = ?10, place_country = ?11, \
             place_cc = ?12, distance_km = ?13, updated_ms = ?14 WHERE id = ?1 AND NOT (start_local IS ?2 \
             AND end_local IS ?3 AND kind IS ?5 AND trip_id IS ?6 AND cover_id IS ?7 AND item_count IS ?8 \
             AND place_city IS ?9 AND place_region IS ?10 AND place_country IS ?11 AND place_cc IS ?12 \
             AND distance_km IS ?13)",
        )?
        .execute(params![
            id,
            draft.start_local,
            draft.end_local,
            month_day(draft.start_local),
            draft.kind.code(),
            trip,
            draft.cover.map(AssetId::get),
            crate::convert::i64_of(draft.members.len() as u64),
            city,
            region,
            country,
            cc,
            draft.distance_km,
            now
        ])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[i64]) -> Vec<AssetId> {
        values.iter().copied().map(AssetId).collect()
    }

    #[test]
    fn new_groups_keep_the_id_they_share_most_with() {
        let old = vec![(10, ids(&[1, 2, 3])), (11, ids(&[4, 5])), (12, ids(&[6]))];
        let new = vec![ids(&[1, 2]), ids(&[3, 4, 5]), ids(&[7])];
        assert_eq!(match_ids(&old, &new), vec![Some(10), Some(11), None]);
    }

    #[test]
    fn each_old_id_is_used_once_and_ties_go_to_the_smaller_id() {
        // Both new groups share two assets with old 10; the larger overlap wins first.
        let old = vec![(10, ids(&[1, 2, 3, 4, 5])), (11, ids(&[6, 7]))];
        let new = vec![ids(&[1, 2]), ids(&[3, 4, 5, 6, 7])];
        assert_eq!(match_ids(&old, &new), vec![None, Some(10)]);
        // A tie between two old groups goes to the smaller id.
        let old = vec![(21, ids(&[1, 2])), (20, ids(&[3, 4]))];
        let new = vec![ids(&[1, 2, 3, 4])];
        assert_eq!(match_ids(&old, &new), vec![Some(20)]);
        // A tie between two new groups for one old group goes to the first.
        let old = vec![(30, ids(&[1, 2]))];
        let new = vec![ids(&[1]), ids(&[2])];
        assert_eq!(match_ids(&old, &new), vec![Some(30), None]);
    }

    #[test]
    fn place_names_fall_back_to_wider_areas() {
        let mut place = PlaceName::default();
        assert_eq!(place.name(), None);
        place.country = Some("France".into());
        assert_eq!(place.name(), Some("France"));
        place.region = Some("Brittany".into());
        assert_eq!(place.name(), Some("Brittany"));
        place.city = Some(String::new());
        assert_eq!(place.name(), Some("Brittany"));
        place.city = Some("Rennes".into());
        assert_eq!(place.name(), Some("Rennes"));
    }

    #[test]
    fn month_days_are_month_times_a_hundred_plus_day() {
        // 2023-07-14 10:15
        assert_eq!(month_day(1_689_329_700_000), 714);
        // 1969-12-31 23:59
        assert_eq!(month_day(-60_000), 1231);
    }
}
