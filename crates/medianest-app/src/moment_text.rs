//! Titles and subtitles of moments and trips, made from their structured
//! fields when shown, and the names of sources.

use gtk::glib;
use medianest_service::catalog::{Moment, MomentName, Trip};
use medianest_service::core::{AssetSource, Day, MomentKind};

use crate::i18n::{tr, trf, trn};

/// Local wall-clock milliseconds as a GLib date, without time zone shifts.
fn wall(local_ms: i64) -> Option<glib::DateTime> {
    glib::DateTime::from_unix_utc(local_ms.div_euclid(1000)).ok()
}

fn format(local_ms: i64, pattern: &str) -> String {
    wall(local_ms)
        .and_then(|date| date.format(pattern).ok())
        .map(|text| text.trim().to_owned())
        .unwrap_or_default()
}

/// Calendar days from the first to the last, both counted.
fn days(start_local: i64, end_local: i64) -> u64 {
    let span = Day::from_local_ms(end_local).0 - Day::from_local_ms(start_local).0;
    u64::try_from(span).unwrap_or(0) + 1
}

fn trip_text(place: Option<&str>, start_local: i64, end_local: i64) -> String {
    let place = place.map_or_else(|| tr("Trip"), str::to_owned);
    let days = trn("{} day", "{} days", days(start_local, end_local));
    trf("{} · {}", &[&place, &days])
}

/// "Rome · 3 days", or "Trip · 3 days" without a place.
pub fn trip_title(trip: &Trip) -> String {
    trip_text(trip.place.name(), trip.start_local, trip.end_local)
}

/// "Rome · 1 day" for part of a trip; for any other moment where it
/// happened ("Tivoli"), else what its pictures show ("Beach"), else the day
/// ("14 Aug"). `tags` are the moment's tags, the most distinctive first.
pub fn moment_title(moment: &Moment, tags: &[String]) -> String {
    match moment.kind {
        MomentKind::Trip => trip_text(moment.place.name(), moment.start_local, moment.end_local),
        MomentKind::DayOut | MomentKind::Everyday => match moment.name(tags) {
            MomentName::Place(name) | MomentName::Tag(name) => name,
            MomentName::Day => format(moment.start_local, &tr("%-e %b")),
        },
    }
}

/// "14 Aug 2024", "14–16 Aug 2024", "30 Aug – 2 Sep 2024" or
/// "30 Dec 2023 – 2 Jan 2024".
pub fn span(start_local: i64, end_local: i64) -> String {
    let (Some(start), Some(end)) = (wall(start_local), wall(end_local)) else {
        return String::new();
    };
    let same_day = (start.year(), start.day_of_year()) == (end.year(), end.day_of_year());
    if same_day {
        format(start_local, &tr("%-e %b %Y"))
    } else if (start.year(), start.month()) == (end.year(), end.month()) {
        trf(
            "{}–{}",
            &[
                &format(start_local, "%-e"),
                &format(end_local, &tr("%-e %b %Y")),
            ],
        )
    } else if start.year() == end.year() {
        trf(
            "{} – {}",
            &[
                &format(start_local, &tr("%-e %b")),
                &format(end_local, &tr("%-e %b %Y")),
            ],
        )
    } else {
        trf(
            "{} – {}",
            &[
                &format(start_local, &tr("%-e %b %Y")),
                &format(end_local, &tr("%-e %b %Y")),
            ],
        )
    }
}

/// "14–16 Aug 2024 · 213 items"; within one day, with the hours it took
/// ("14 Aug 2024 · 14:05–16:40 · 12 items"), which tells moments of one day
/// apart.
pub fn subtitle(start_local: i64, end_local: i64, items: u64) -> String {
    let mut when = span(start_local, end_local);
    if Day::from_local_ms(start_local) == Day::from_local_ms(end_local) {
        let (from, to) = (
            format(start_local, &tr("%H:%M")),
            format(end_local, &tr("%H:%M")),
        );
        if from != to {
            when = trf("{} · {}–{}", &[&when, &from, &to]);
        }
    }
    trf("{} · {}", &[&when, &crate::util::items(items)])
}

/// The short second line of a small card, its year being the heading above
/// it: "13 Nov · 19:31", or "13 Nov" for a single picture, or "9–10 Oct".
pub fn caption(start_local: i64, end_local: i64) -> String {
    let date = format(start_local, &tr("%-e %b"));
    if Day::from_local_ms(start_local) != Day::from_local_ms(end_local) {
        let end = format(end_local, &tr("%-e %b"));
        return if format(start_local, "%b") == format(end_local, "%b") {
            trf("{}–{}", &[&format(start_local, "%-e"), &end])
        } else {
            trf("{} – {}", &[&date, &end])
        };
    }
    if start_local == end_local {
        return date;
    }
    trf("{} · {}", &[&date, &format(start_local, &tr("%H:%M"))])
}

/// "2 years ago".
pub fn years_ago(years: i32) -> String {
    trn(
        "{} year ago",
        "{} years ago",
        u64::try_from(years.max(1)).unwrap_or(1),
    )
}

/// The name of a source, for the info panel.
pub fn source_name(source: AssetSource) -> String {
    match source {
        AssetSource::Unknown => tr("Unknown"),
        AssetSource::Camera => tr("Camera"),
        AssetSource::Chats => tr("Chats"),
        AssetSource::Screenshot => tr("Screenshot"),
        AssetSource::Download => tr("Download"),
        AssetSource::Scan => tr("Scan"),
    }
}

#[cfg(test)]
mod tests {
    use medianest_service::catalog::PlaceName;
    use medianest_service::core::{MomentId, TripId};

    use super::*;

    /// 2024-08-14 00:00 as wall-clock milliseconds.
    const AUGUST_14: i64 = 1_723_593_600_000;
    const HOUR: i64 = 3_600_000;

    fn moment(kind: MomentKind, start: i64, place: Option<&str>) -> Moment {
        Moment {
            id: MomentId(1),
            start_local: start,
            end_local: start + HOUR,
            kind,
            trip: None,
            cover: None,
            item_count: 3,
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
        let nowhere = moment(MomentKind::Everyday, AUGUST_14 + 18 * HOUR, None);
        assert_eq!(moment_title(&nowhere, &[]), "14 Aug");
        let home = moment(MomentKind::Everyday, AUGUST_14 + 2 * HOUR, Some("Karaj"));
        assert_eq!(moment_title(&home, &[]), "Karaj");
        let day_out = moment(MomentKind::DayOut, AUGUST_14 + 10 * HOUR, Some("Tivoli"));
        assert_eq!(moment_title(&day_out, &[]), "Tivoli");
        let somewhere = moment(MomentKind::DayOut, AUGUST_14 + 10 * HOUR, None);
        assert_eq!(moment_title(&somewhere, &[]), "14 Aug");
        assert_eq!(
            moment_title(&nowhere, &["beach".to_owned(), "sea".to_owned()]),
            "Beach"
        );
        assert_eq!(
            moment_title(&nowhere, &["night".to_owned(), "beach".to_owned()]),
            "Beach",
            "the light does not name a moment"
        );
        assert_eq!(moment_title(&nowhere, &["Sky".to_owned()]), "14 Aug");
        assert_eq!(
            moment_title(&home, &["beach".to_owned()]),
            "Karaj",
            "a place wins over a tag"
        );
        let trip = Trip {
            id: TripId(1),
            start_local: AUGUST_14 + 9 * HOUR,
            end_local: AUGUST_14 + 2 * 24 * HOUR + 21 * HOUR,
            cover: None,
            item_count: 213,
            place: PlaceName::default(),
            distance_km: None,
            user_title: None,
            updated_ms: 0,
        };
        assert_eq!(trip_title(&trip), "Trip · 3 days");
        assert_eq!(
            subtitle(trip.start_local, trip.end_local, trip.item_count),
            "14–16 Aug 2024 · 213 items"
        );
    }

    #[test]
    fn spans_and_years() {
        assert_eq!(span(AUGUST_14, AUGUST_14 + HOUR), "14 Aug 2024");
        assert_eq!(
            span(AUGUST_14 + 16 * 24 * HOUR, AUGUST_14 + 19 * 24 * HOUR),
            "30 Aug – 2 Sep 2024"
        );
        assert_eq!(
            subtitle(AUGUST_14 + 14 * HOUR, AUGUST_14 + 16 * HOUR, 12),
            "14 Aug 2024 · 14:00–16:00 · 12 items"
        );
        assert_eq!(
            subtitle(AUGUST_14 + 14 * HOUR, AUGUST_14 + 14 * HOUR, 1),
            "14 Aug 2024 · 1 item"
        );
        assert_eq!(
            caption(AUGUST_14 + 14 * HOUR, AUGUST_14 + 16 * HOUR),
            "14 Aug · 14:00"
        );
        assert_eq!(caption(AUGUST_14, AUGUST_14), "14 Aug");
        assert_eq!(caption(AUGUST_14, AUGUST_14 + 30 * HOUR), "14–15 Aug");
        assert_eq!(
            caption(AUGUST_14 + 16 * 24 * HOUR, AUGUST_14 + 19 * 24 * HOUR),
            "30 Aug – 2 Sep"
        );
        assert_eq!(years_ago(1), "1 year ago");
        assert_eq!(years_ago(3), "3 years ago");
        assert_eq!(source_name(AssetSource::Chats), "Chats");
    }
}
