//! Titles and date spans of moments and trips, in plain English.

use chrono::{Datelike, NaiveDateTime};
use medianest_service::catalog::{Moment, MomentName, Trip};
use medianest_service::core::{Day, MomentKind, naive_from_local_ms};

fn wall(local_ms: i64) -> Option<NaiveDateTime> {
    naive_from_local_ms(local_ms)
}

/// Calendar days from the first to the last, both counted.
fn days(start_local: i64, end_local: i64) -> i64 {
    i64::from(Day::from_local_ms(end_local).0 - Day::from_local_ms(start_local).0) + 1
}

fn trip_text(place: Option<&str>, start_local: i64, end_local: i64) -> String {
    let place = place.unwrap_or("Trip");
    match days(start_local, end_local) {
        1 => format!("{place} · 1 day"),
        n => format!("{place} · {n} days"),
    }
}

/// "Rome · 3 days", or "Trip · 3 days" without a place.
#[must_use]
pub fn trip_title(trip: &Trip) -> String {
    trip_text(trip.place.name(), trip.start_local, trip.end_local)
}

/// "Rome · 1 day" for part of a trip; for any other moment where it
/// happened ("Tivoli"), else what its pictures show ("Beach"), else the day
/// ("14 Aug"). `tags` are the moment's tags, the most distinctive first.
#[must_use]
pub fn moment_title(moment: &Moment, tags: &[String]) -> String {
    match moment.kind {
        MomentKind::Trip => trip_text(moment.place.name(), moment.start_local, moment.end_local),
        MomentKind::DayOut | MomentKind::Everyday => match moment.name(tags) {
            MomentName::Place(name) | MomentName::Tag(name) => name,
            MomentName::Day => wall(moment.start_local)
                .map_or_else(String::new, |time| time.format("%-d %b").to_string()),
        },
    }
}

/// "14 Aug 2024", "14–16 Aug 2024", "30 Aug – 2 Sep 2024" or
/// "30 Dec 2023 – 2 Jan 2024".
#[must_use]
pub fn span(start_local: i64, end_local: i64) -> String {
    let (Some(start), Some(end)) = (wall(start_local), wall(end_local)) else {
        return String::new();
    };
    let (start, end) = (start.date(), end.date());
    if start == end {
        start.format("%-d %b %Y").to_string()
    } else if (start.year(), start.month()) == (end.year(), end.month()) {
        format!("{}–{}", start.format("%-d"), end.format("%-d %b %Y"))
    } else if start.year() == end.year() {
        format!("{} – {}", start.format("%-d %b"), end.format("%-d %b %Y"))
    } else {
        format!(
            "{} – {}",
            start.format("%-d %b %Y"),
            end.format("%-d %b %Y")
        )
    }
}

/// "14–16 Aug 2024 · 213 items"; within one day, with the hours it took
/// ("14 Aug 2024 · 14:05–16:40 · 12 items"), which tells moments of one day
/// apart.
#[must_use]
pub fn subtitle(start_local: i64, end_local: i64, items: u64) -> String {
    let count = match items {
        1 => "1 item".to_owned(),
        n => format!("{n} items"),
    };
    let mut when = span(start_local, end_local);
    if Day::from_local_ms(start_local) == Day::from_local_ms(end_local) {
        let clock =
            |local_ms| wall(local_ms).map_or_else(String::new, |t| t.format("%H:%M").to_string());
        let (from, to) = (clock(start_local), clock(end_local));
        if from != to {
            when = format!("{when} · {from}–{to}");
        }
    }
    format!("{when} · {count}")
}

/// Lowercase name of a kind for listings.
#[must_use]
pub const fn kind_name(kind: MomentKind) -> &'static str {
    match kind {
        MomentKind::Everyday => "everyday",
        MomentKind::DayOut => "day out",
        MomentKind::Trip => "trip",
    }
}

/// "3,412 km", "12 km", "0.4 km" or "—".
#[must_use]
pub fn distance(km: Option<f64>) -> String {
    match km {
        None => "—".to_owned(),
        Some(km) if km < 10.0 => format!("{km:.1} km"),
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Some(km) => format!(
            "{} km",
            medianest_service::group_digits(km.round().max(0.0) as u64)
        ),
    }
}

#[cfg(test)]
mod tests {
    use medianest_service::catalog::PlaceName;
    use medianest_service::core::{MomentId, TripId, local_ms_from_naive};

    use super::*;

    fn at(text: &str) -> i64 {
        local_ms_from_naive(NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").expect("date"))
    }

    fn moment(kind: MomentKind, start: &str, end: &str, place: Option<&str>) -> Moment {
        Moment {
            id: MomentId(1),
            start_local: at(start),
            end_local: at(end),
            kind,
            trip: None,
            cover: None,
            item_count: 4,
            place: PlaceName {
                city: place.map(str::to_owned),
                ..PlaceName::default()
            },
            distance_km: None,
            user_title: None,
            updated_ms: 0,
        }
    }

    #[test]
    fn titles_follow_the_kind() {
        let everyday = moment(
            MomentKind::Everyday,
            "2024-08-17 18:30",
            "2024-08-17 20:00",
            None,
        );
        assert_eq!(moment_title(&everyday, &[]), "17 Aug");
        let day_out = moment(
            MomentKind::DayOut,
            "2024-08-18 10:00",
            "2024-08-18 16:00",
            Some("Tivoli"),
        );
        assert_eq!(moment_title(&day_out, &[]), "Tivoli");
        let nowhere = moment(
            MomentKind::DayOut,
            "2024-08-18 10:00",
            "2024-08-18 16:00",
            None,
        );
        assert_eq!(moment_title(&nowhere, &[]), "18 Aug");
        assert_eq!(moment_title(&nowhere, &["beach".to_owned()]), "Beach");
        let trip = Trip {
            id: TripId(1),
            start_local: at("2024-08-14 09:00"),
            end_local: at("2024-08-16 21:00"),
            cover: None,
            item_count: 213,
            place: PlaceName::default(),
            distance_km: Some(3_412.4),
            user_title: None,
            updated_ms: 0,
        };
        assert_eq!(trip_title(&trip), "Trip · 3 days");
        let in_trip = moment(
            MomentKind::Trip,
            "2024-08-15 10:00",
            "2024-08-15 12:00",
            Some("Rome"),
        );
        assert_eq!(moment_title(&in_trip, &[]), "Rome · 1 day");
        let rome = Trip {
            place: PlaceName {
                city: Some("Rome".into()),
                ..PlaceName::default()
            },
            ..trip
        };
        assert_eq!(trip_title(&rome), "Rome · 3 days");
        assert_eq!(
            subtitle(rome.start_local, rome.end_local, rome.item_count),
            "14–16 Aug 2024 · 213 items"
        );
    }

    #[test]
    fn spans_name_each_part_once() {
        assert_eq!(
            span(at("2024-08-14 09:00"), at("2024-08-14 21:00")),
            "14 Aug 2024"
        );
        assert_eq!(
            subtitle(at("2024-08-14 14:05"), at("2024-08-14 16:40"), 12),
            "14 Aug 2024 · 14:05–16:40 · 12 items"
        );
        assert_eq!(
            span(at("2024-08-30 09:00"), at("2024-09-02 21:00")),
            "30 Aug – 2 Sep 2024"
        );
        assert_eq!(
            span(at("2023-12-30 09:00"), at("2024-01-02 21:00")),
            "30 Dec 2023 – 2 Jan 2024"
        );
        assert_eq!(
            subtitle(at("2024-08-14 09:00"), at("2024-08-14 09:00"), 1),
            "14 Aug 2024 · 1 item"
        );
    }

    #[test]
    fn distances_are_rounded() {
        assert_eq!(distance(None), "—");
        assert_eq!(distance(Some(0.42)), "0.4 km");
        assert_eq!(distance(Some(41.6)), "42 km");
        assert_eq!(
            distance(Some(3_412.4)),
            format!("{} km", medianest_service::group_digits(3_412))
        );
    }
}
