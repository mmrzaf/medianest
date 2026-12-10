//! How numbers, sizes, dates and lengths read in the interface.
//!
//! Capture times are local wall-clock milliseconds: the time on the camera's
//! clock, written as if it were UTC. They are formatted without any time
//! zone shift, so a photo taken at 10:15 reads 10:15 wherever it is viewed.

use chrono::{DateTime, Datelike, Local, NaiveDateTime};
use medianest_service::core::now_ms;

const DAY_MS: i64 = 86_400_000;

/// A whole number with thin grouping: 12 345.
#[must_use]
pub fn number(value: u64) -> String {
    medianest_service::group_digits(value)
}

/// `count` followed by the singular or plural noun: "1 photo", "3 photos".
#[must_use]
pub fn count(value: u64, one: &str, many: &str) -> String {
    format!("{} {}", number(value), if value == 1 { one } else { many })
}

/// A size in bytes for people: "4.2 MB".
#[must_use]
pub fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if value < 1000 {
        return count(value, "byte", "bytes");
    }
    #[allow(clippy::cast_precision_loss)]
    let mut size = value as f64 / 1000.0;
    let mut unit = 0;
    while size >= 1000.0 && unit < UNITS.len() - 1 {
        size /= 1000.0;
        unit += 1;
    }
    let digits = if size < 10.0 { 1 } else { 0 };
    format!("{size:.digits$} {}", UNITS[unit])
}

fn wall(local_ms: i64) -> Option<NaiveDateTime> {
    DateTime::from_timestamp_millis(local_ms).map(|date| date.naive_utc())
}

fn pattern(local_ms: i64, pattern: &str) -> String {
    wall(local_ms)
        .map(|date| date.format(pattern).to_string())
        .unwrap_or_default()
}

/// This computer's wall-clock time now, in the same form as capture times.
#[must_use]
pub fn now_local_ms() -> i64 {
    let now = Local::now();
    now.naive_local().and_utc().timestamp_millis()
}

fn same_year(a: i64, b: i64) -> bool {
    matches!((wall(a), wall(b)), (Some(a), Some(b)) if a.year() == b.year())
}

/// The titles of a day, longest first, to take the first that fits:
/// "Today", "Yesterday", "Saturday" or "Sat", "Saturday 14 July" down to
/// "14 Jul", and "14 July 2019" or "14 Jul 2019".
#[must_use]
pub fn day_titles(local_ms: i64) -> Vec<String> {
    day_titles_at(local_ms, now_local_ms())
}

fn day_titles_at(local_ms: i64, now: i64) -> Vec<String> {
    let patterns: &[&str] = match now.div_euclid(DAY_MS) - local_ms.div_euclid(DAY_MS) {
        0 => return vec!["Today".to_owned()],
        1 => return vec!["Yesterday".to_owned()],
        2..=6 => &["%A", "%a"],
        _ if same_year(local_ms, now) => &["%A %-e %B", "%a %-e %b", "%-e %b"],
        _ => &["%-e %B %Y", "%-e %b %Y"],
    };
    patterns.iter().map(|p| pattern(local_ms, p)).collect()
}

/// "July 2023".
#[must_use]
pub fn month_title(local_ms: i64) -> String {
    pattern(local_ms, "%B %Y")
}

/// "Saturday 14 July 2023 at 10:15".
#[must_use]
pub fn date_time(local_ms: i64) -> String {
    pattern(local_ms, "%A %-e %B %Y at %H:%M")
}

/// "10:15".
#[must_use]
pub fn time(local_ms: i64) -> String {
    pattern(local_ms, "%H:%M")
}

/// "14 Jul 2023".
#[must_use]
pub fn short_date(local_ms: i64) -> String {
    pattern(local_ms, "%-e %b %Y")
}

/// "14 July 2023".
#[must_use]
pub fn long_date(local_ms: i64) -> String {
    pattern(local_ms, "%-e %B %Y")
}

/// Playback length: "0:42" or "1:02:03".
#[must_use]
pub fn duration(ms: u64) -> String {
    let seconds = ms.div_ceil(1000);
    let (hours, minutes, seconds) = (seconds / 3600, (seconds / 60) % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// "just now", "5 minutes ago", "3 days ago", or a date.
#[must_use]
pub fn ago(utc_ms: i64) -> String {
    let elapsed = u64::try_from((now_ms() - utc_ms).max(0) / 1000).unwrap_or(0);
    match elapsed {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} ago", count(elapsed / 60, "minute", "minutes")),
        3600..86_400 => format!("{} ago", count(elapsed / 3600, "hour", "hours")),
        86_400..2_592_000 => format!("{} ago", count(elapsed / 86_400, "day", "days")),
        _ => {
            let offset = Local::now().offset().local_minus_utc();
            short_date(utc_ms + i64::from(offset) * 1000)
        }
    }
}

/// "3 photos and 2 videos", "1 photo", "No items".
#[must_use]
pub fn photos_and_videos(photos: u64, videos: u64) -> String {
    match (photos, videos) {
        (0, 0) => "No items".to_owned(),
        (photos, 0) => count(photos, "photo", "photos"),
        (0, videos) => count(videos, "video", "videos"),
        (photos, videos) => format!(
            "{} and {}",
            count(photos, "photo", "photos"),
            count(videos, "video", "videos")
        ),
    }
}

/// "1 item", "3 items".
#[must_use]
pub fn items(value: u64) -> String {
    count(value, "item", "items")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration(0), "0:00");
        assert_eq!(duration(42_000), "0:42");
        assert_eq!(duration(41_200), "0:42");
        assert_eq!(duration(3_723_000), "1:02:03");
    }

    #[test]
    fn wall_clock_formatting_ignores_the_time_zone() {
        // 2023-07-14 10:15 as wall-clock milliseconds.
        let ms = 1_689_329_700_000;
        assert_eq!(pattern(ms, "%Y-%m-%d %H:%M"), "2023-07-14 10:15");
        assert_eq!(pattern(ms - 13 * DAY_MS, "%-e %B"), "1 July");
        assert_eq!(date_time(ms), "Friday 14 July 2023 at 10:15");
    }

    #[test]
    fn day_titles_shorten_to_fit() {
        // 2023-07-14 10:15 as wall-clock milliseconds.
        let ms = 1_689_329_700_000;
        assert_eq!(day_titles_at(ms, ms), ["Today"]);
        assert_eq!(day_titles_at(ms, ms + 3 * DAY_MS), ["Friday", "Fri"]);
        assert_eq!(
            day_titles_at(ms, ms + 30 * DAY_MS),
            ["Friday 14 July", "Fri 14 Jul", "14 Jul"]
        );
        assert_eq!(
            day_titles_at(ms, ms + 400 * DAY_MS),
            ["14 July 2023", "14 Jul 2023"]
        );
    }

    #[test]
    fn sizes_and_counts_read_naturally() {
        assert_eq!(bytes(900), "900 bytes");
        assert_eq!(bytes(4_200_000), "4.2 MB");
        assert_eq!(bytes(25_000_000_000), "25 GB");
        assert_eq!(count(1, "photo", "photos"), "1 photo");
        assert_eq!(photos_and_videos(3, 1), "3 photos and 1 video");
    }
}
