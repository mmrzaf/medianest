//! Sources, moments and trips in a running library.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use medianest_catalog::{LocalRange, Moment, View};
use medianest_core::query::Query;
use medianest_core::{AssetId, AssetSource, MomentKind};
use medianest_media::MediaToolkit;
use medianest_service::{ImportOptions, JobId, JobState, Library, Memory, OpenOptions, Settings};
use medianest_vault::{Control, ImportMode, LinkedPolicy};

const TEHRAN: (f64, f64) = (35.6892, 51.3890);
const ROME: (f64, f64) = (41.9028, 12.4964);
const PARIS: (f64, f64) = (48.8584, 2.2945);

fn options(dir: &Path) -> OpenOptions {
    OpenOptions {
        settings: Settings {
            watch_folders: false,
            backup_every_hours: 0,
            verify_every_days: 0,
            background_hashing: false,
            ..Settings::default()
        },
        toolkit: Some(MediaToolkit::in_process()),
        cache_root: Some(dir.join("cache")),
        models_root: Some(dir.join("models")),
    }
}

struct Session {
    dir: tempfile::TempDir,
    library: Library,
}

impl Session {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let library =
            Library::create_with(&dir.path().join("Library"), options(dir.path())).expect("create");
        Self { dir, library }
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        fs::create_dir_all(&path).expect("folder");
        path
    }

    /// Links `folder` and waits for it to be indexed.
    fn link(&self, folder: &Path) {
        let (_, job) = self.library.add_folder(folder).expect("add folder");
        let finished = self.library.wait_for_job(job).expect("scan");
        assert_eq!(finished.state, JobState::Completed, "{finished:?}");
    }

    fn wait(&self, job: JobId) {
        let finished = self.library.wait_for_job(job).expect("job");
        assert_eq!(finished.state, JobState::Completed, "{finished:?}");
    }

    /// Rebuilds everything and waits for every moments job to finish.
    fn rebuild(&self) {
        self.wait(self.library.rebuild_moments().expect("rebuild"));
        self.settle();
    }

    /// Updates the days that changed, as the library does after edits.
    fn update(&self) {
        if let Some(job) = self.library.schedule_understanding() {
            self.wait(job);
        }
        self.settle();
    }

    fn settle(&self) {
        wait_until("moments jobs", || {
            !self
                .library
                .jobs()
                .iter()
                .any(|job| job.kind == "moments" && !job.state.is_finished())
        });
    }

    fn ids(&self, query: &str) -> Vec<AssetId> {
        self.library
            .read(|db| db.view_ids(&View::library().with_query(Query::parse(query))))
            .expect("search")
    }

    /// The asset with a file name.
    fn asset(&self, name: &str) -> medianest_catalog::Asset {
        let found = self
            .library
            .read(|db| db.source_facts())
            .expect("assets")
            .into_iter()
            .find(|facts| facts.name == name);
        assert!(found.is_some(), "no asset named {name}");
        let id = found.unwrap().id;
        self.library.read(|db| db.asset(id)).expect("asset")
    }

    fn moments(&self) -> Vec<Moment> {
        self.library.read(|db| db.moments()).expect("moments")
    }

    fn moment_of(&self, name: &str) -> Option<Moment> {
        let asset = self.asset(name);
        self.library
            .read(|db| db.moment_of(asset.id))
            .expect("moment of")
    }
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One EXIF value.
enum Value {
    Ascii(String),
    Long(u32),
    Rational(Vec<(u32, u32)>),
}

impl Value {
    fn encode(&self) -> (u16, u32, Vec<u8>) {
        match self {
            Self::Ascii(text) => {
                let mut bytes = text.as_bytes().to_vec();
                bytes.push(0);
                (2, bytes.len() as u32, bytes)
            }
            Self::Long(value) => (4, 1, value.to_le_bytes().to_vec()),
            Self::Rational(values) => (
                5,
                values.len() as u32,
                values
                    .iter()
                    .flat_map(|(n, d)| n.to_le_bytes().into_iter().chain(d.to_le_bytes()))
                    .collect(),
            ),
        }
    }
}

fn ifd_len(entries: &[(u16, Value)]) -> u32 {
    let data: u32 = entries
        .iter()
        .map(|(_, value)| value.encode().2.len() as u32)
        .filter(|len| *len > 4)
        .sum();
    2 + 12 * entries.len() as u32 + 4 + data
}

/// An image file directory placed at `at` bytes into the TIFF structure,
/// followed by the values that do not fit in its entries.
fn ifd(entries: &[(u16, Value)], at: u32) -> Vec<u8> {
    let mut head = Vec::new();
    let mut data = Vec::new();
    let mut data_at = at + 2 + 12 * entries.len() as u32 + 4;
    head.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (tag, value) in entries {
        let (kind, count, mut bytes) = value.encode();
        head.extend_from_slice(&tag.to_le_bytes());
        head.extend_from_slice(&kind.to_le_bytes());
        head.extend_from_slice(&count.to_le_bytes());
        if bytes.len() <= 4 {
            bytes.resize(4, 0);
            head.extend_from_slice(&bytes);
        } else {
            head.extend_from_slice(&data_at.to_le_bytes());
            data_at += bytes.len() as u32;
            data.extend_from_slice(&bytes);
        }
    }
    head.extend_from_slice(&0u32.to_le_bytes());
    head.extend_from_slice(&data);
    head
}

fn degrees(value: f64) -> Value {
    Value::Rational(vec![
        ((value.abs() * 1_000_000.0).round() as u32, 1_000_000),
        (0, 1),
        (0, 1),
    ])
}

/// A JPEG taken by a phone at `taken` ("YYYY-MM-DD HH:MM"), at `place` if given.
fn camera_photo(path: &Path, seed: u32, taken: &str, place: Option<(f64, f64)>) {
    let date = chrono::NaiveDateTime::parse_from_str(taken, "%Y-%m-%d %H:%M")
        .expect("date")
        .format("%Y:%m:%d %H:%M:%S")
        .to_string();
    let exif_entries = vec![(0x9003, Value::Ascii(date))];
    let gps_entries = place.map(|(latitude, longitude)| {
        vec![
            (
                1,
                Value::Ascii(if latitude < 0.0 { "S" } else { "N" }.into()),
            ),
            (2, degrees(latitude)),
            (
                3,
                Value::Ascii(if longitude < 0.0 { "W" } else { "E" }.into()),
            ),
            (4, degrees(longitude)),
        ]
    });
    let ifd0_entries = |exif_at: u32, gps_at: u32| {
        let mut entries = vec![
            (0x010F, Value::Ascii("Apple".into())),
            (0x0110, Value::Ascii("iPhone 14".into())),
            (0x8769, Value::Long(exif_at)),
        ];
        if gps_entries.is_some() {
            entries.push((0x8825, Value::Long(gps_at)));
        }
        entries
    };
    let ifd0_at = 8;
    let exif_at = ifd0_at + ifd_len(&ifd0_entries(0, 0));
    let gps_at = exif_at + ifd_len(&exif_entries);
    let mut tiff = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
    tiff.extend(ifd(&ifd0_entries(exif_at, gps_at), ifd0_at));
    tiff.extend(ifd(&exif_entries, exif_at));
    if let Some(gps) = &gps_entries {
        tiff.extend(ifd(gps, gps_at));
    }
    plain_jpeg(path, seed, Some(&tiff));
}

/// A JPEG with no metadata, or with the given EXIF TIFF structure.
fn plain_jpeg(path: &Path, seed: u32, exif: Option<&[u8]>) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("dir");
    }
    let image = image::RgbImage::from_fn(48, 32, |x, y| {
        let value = seed
            .wrapping_mul(2_654_435_761)
            .wrapping_add(x * 7 + y * 13);
        image::Rgb([value as u8, (value >> 8) as u8, (value >> 16) as u8])
    });
    let mut encoded = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut encoded)
        .encode_image(&image)
        .expect("encode");
    let mut bytes = encoded[..2].to_vec();
    if let Some(tiff) = exif {
        let length = u16::try_from(2 + 6 + tiff.len()).expect("length");
        bytes.extend_from_slice(&[0xFF, 0xE1]);
        bytes.extend_from_slice(&length.to_be_bytes());
        bytes.extend_from_slice(b"Exif\0\0");
        bytes.extend_from_slice(tiff);
    }
    bytes.extend_from_slice(&encoded[2..]);
    fs::write(path, bytes).expect("write");
}

/// Twelve evenings at home in January 2024, then three days in Rome in
/// August, the middle one without GPS, and photos from elsewhere.
fn holiday(session: &Session) -> PathBuf {
    let pictures = session.folder("Pictures");
    for day in 1..=12u32 {
        camera_photo(
            &pictures.join(format!("home/IMG_{day:04}.jpg")),
            day,
            &format!("2024-01-{day:02} 19:00"),
            Some(TEHRAN),
        );
    }
    let mut seed = 100;
    for (day, place) in [(14, Some(ROME)), (15, None), (16, Some(ROME))] {
        for photo in 0..5u32 {
            seed += 1;
            camera_photo(
                &pictures.join(format!("rome/IMG_{day}{photo}.jpg")),
                seed,
                &format!("2024-08-{day} 1{photo}:00"),
                place,
            );
        }
    }
    plain_jpeg(&pictures.join("chats/IMG-20240815-WA0001.jpg"), 900, None);
    image::RgbImage::from_pixel(40, 30, image::Rgb([200, 200, 200]))
        .save(pictures.join("Screenshot_20240815-120000.png"))
        .expect("screenshot");
    plain_jpeg(&pictures.join("images (3).jpg"), 901, None);
    pictures
}

#[test]
fn photos_are_sorted_by_source_and_grouped_into_moments_and_trips() {
    let session = Session::new();
    let pictures = holiday(&session);
    session.link(&pictures);
    session.rebuild();

    // Sources.
    assert_eq!(session.asset("IMG_0001.jpg").source, AssetSource::Camera);
    assert_eq!(
        session.asset("IMG-20240815-WA0001.jpg").source,
        AssetSource::Chats
    );
    assert_eq!(
        session.asset("Screenshot_20240815-120000.png").source,
        AssetSource::Screenshot
    );
    assert_eq!(
        session.asset("images (3).jpg").source,
        AssetSource::Download
    );
    let counts = session
        .library
        .read(|db| db.source_counts())
        .expect("counts");
    assert!(counts.contains(&(AssetSource::Camera, 27)), "{counts:?}");

    // Home.
    let home = session.library.home().expect("home");
    let found = home.found.expect("a home is found");
    assert_eq!(found.days, 12);
    assert!(
        medianest_media::geocode::distance_km(found.point(), TEHRAN) < 5.0,
        "{found:?}"
    );
    assert_eq!(home.chosen, None);
    assert_eq!(
        home.place.map(|place| place.city).as_deref(),
        Some("Tehran")
    );

    // Moments and the trip.
    let trips = session.library.read(|db| db.trips()).expect("trips");
    assert_eq!(trips.len(), 1, "{trips:#?}");
    let trip = &trips[0];
    assert_eq!(trip.item_count, 15);
    assert_eq!(trip.place.name(), Some("Rome"));
    assert!(trip.distance_km.is_some_and(|km| km > 3_000.0));
    let parts = session
        .library
        .read(|db| db.trip_moments(trip.id))
        .expect("parts");
    assert_eq!(parts.len(), 3, "the day in flight mode belongs to the trip");
    assert!(parts.iter().all(|moment| moment.kind == MomentKind::Trip));
    let moments = session.moments();
    assert_eq!(moments.len(), 15);
    assert_eq!(
        moments
            .iter()
            .filter(|moment| moment.kind == MomentKind::Everyday)
            .count(),
        12
    );
    for name in [
        "IMG-20240815-WA0001.jpg",
        "Screenshot_20240815-120000.png",
        "images (3).jpg",
    ] {
        assert_eq!(session.asset(name).moment, None, "{name} takes no part");
    }
    let detail = session
        .library
        .asset_detail(session.asset("IMG_150.jpg").id)
        .expect("detail");
    assert_eq!(detail.moment.and_then(|moment| moment.trip), Some(trip.id));

    // Searches.
    assert_eq!(session.ids("is:trip from:camera").len(), 15);
    assert_eq!(session.ids("is:trip has:location").len(), 10);
    assert_eq!(session.ids(&format!("trip:{}", trip.id)).len(), 15);
    assert_eq!(session.ids(&format!("moment:{}", parts[1].id)).len(), 5);
    assert_eq!(session.ids("from:chats").len(), 1);
    assert_eq!(session.ids("-from:camera").len(), 3);
    assert!(session.ids("is:dayout").is_empty());
    let count = session
        .library
        .read(|db| {
            db.count(&View::library().with_query(Query::parse("is:trip -from:chats place:rome")))
        })
        .expect("count");
    assert_eq!(count, 10);

    // On this day, two years later.
    let today = chrono::NaiveDate::from_ymd_opt(2026, 8, 14).expect("date");
    let memory = session
        .library
        .on_this_day(today)
        .expect("on this day")
        .expect("a memory");
    assert_eq!(memory.years_ago, 2);
    assert!(matches!(&memory.memory, Memory::Trip(found) if found.id == trip.id));
    let other_day = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).expect("date");
    assert!(
        session
            .library
            .on_this_day(other_day)
            .expect("on")
            .is_none(),
        "single photos are too small to remember"
    );

    // Rebuilding again keeps every id.
    let before = session.moments();
    session.rebuild();
    let after = session.moments();
    assert_eq!(
        before.iter().map(|m| m.id).collect::<Vec<_>>(),
        after.iter().map(|m| m.id).collect::<Vec<_>>()
    );
    assert_eq!(
        session.library.read(|db| db.trips()).expect("trips")[0].id,
        trip.id
    );
}

#[test]
fn a_library_without_gps_has_no_home_and_only_everyday_moments() {
    let session = Session::new();
    let pictures = session.folder("Pictures");
    for day in 1..=12u32 {
        for photo in 0..3u32 {
            camera_photo(
                &pictures.join(format!("IMG_{day:02}{photo}.jpg")),
                day * 10 + photo,
                &format!("2024-03-{day:02} 1{photo}:30"),
                None,
            );
        }
    }
    session.link(&pictures);
    session.rebuild();
    let home = session.library.home().expect("home");
    assert_eq!(home.found, None);
    assert_eq!(home.place, None);
    let moments = session.moments();
    assert_eq!(moments.len(), 12);
    assert!(
        moments
            .iter()
            .all(|moment| moment.kind == MomentKind::Everyday)
    );
    assert!(moments.iter().all(|moment| moment.item_count == 3));
    assert!(
        session
            .library
            .read(|db| db.trips())
            .expect("trips")
            .is_empty()
    );
}

/// Three photos on each of three far-apart days.
fn three_days(session: &Session) {
    let pictures = session.folder("Pictures");
    for (index, day) in ["2024-03-01", "2024-05-01", "2024-07-01"]
        .iter()
        .enumerate()
    {
        for (photo, time) in ["10:00", "10:30", "11:00"].iter().enumerate() {
            let seed = u32::try_from(index * 10 + photo).expect("seed");
            camera_photo(
                &pictures.join(format!("D{index}_{photo}.jpg")),
                seed,
                &format!("{day} {time}"),
                None,
            );
        }
    }
    session.link(&pictures);
    session.rebuild();
}

#[test]
fn redating_a_photo_moves_it_and_leaves_other_moments_alone() {
    let session = Session::new();
    three_days(&session);
    let march = session.moment_of("D0_0.jpg").expect("march");
    let may = session.moment_of("D1_0.jpg").expect("may");
    let july = session.moment_of("D2_0.jpg").expect("july");
    std::thread::sleep(Duration::from_millis(5));

    let moved = session.asset("D0_2.jpg");
    session
        .library
        .set_taken(
            &[moved.id],
            medianest_core::CaptureTime::floating(
                chrono::NaiveDateTime::parse_from_str("2024-07-01 10:15", "%Y-%m-%d %H:%M")
                    .expect("date"),
                medianest_core::DateSource::Manual,
                medianest_core::Confidence::High,
            ),
        )
        .expect("re-date");
    session.update();

    let march_after = session.moment_of("D0_0.jpg").expect("march");
    let july_after = session.moment_of("D2_0.jpg").expect("july");
    assert_eq!(march_after.id, march.id);
    assert_eq!(march_after.item_count, 2);
    assert_eq!(july_after.id, july.id);
    assert_eq!(july_after.item_count, 4);
    assert_eq!(session.moment_of("D0_2.jpg").map(|m| m.id), Some(july.id));
    let may_after = session.moment_of("D1_0.jpg").expect("may");
    assert_eq!(
        may_after, may,
        "a moment far from the change is not touched"
    );
    let pending = session
        .library
        .read(|db| db.moments_pending())
        .expect("pending");
    assert!(pending.1.is_empty());
}

const PHOTOS: u32 = 80;

/// Which photos share a moment, as sorted names, in time order.
fn partition(session: &Session) -> Vec<Vec<String>> {
    let names: std::collections::HashMap<AssetId, String> = session
        .library
        .read(|db| db.source_facts())
        .expect("assets")
        .into_iter()
        .map(|facts| (facts.id, facts.name))
        .collect();
    let mut groups: Vec<(i64, Vec<String>)> = session
        .moments()
        .iter()
        .map(|moment| {
            let members = session
                .library
                .read(|db| {
                    db.view_ids(
                        &View::library()
                            .with_query(Query::parse(&format!("moment:{}", moment.id.0))),
                    )
                })
                .expect("members");
            let mut members: Vec<String> = members.iter().map(|id| names[id].clone()).collect();
            members.sort();
            (moment.start_local, members)
        })
        .collect();
    groups.sort();
    groups.into_iter().map(|(_, members)| members).collect()
}

#[test]
fn updating_after_edits_gives_the_moments_a_full_rebuild_would() {
    let session = Session::new();
    let pictures = session.folder("Pictures");
    // Bursts of photos with long pauses now and then, over weeks.
    let start =
        chrono::NaiveDateTime::parse_from_str("2024-03-01 08:00", "%Y-%m-%d %H:%M").expect("date");
    let mut clock = start;
    let mut state = 12_345_u32;
    for photo in 0..PHOTOS {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let draw = (state >> 16) % 100;
        // Mostly bursts, then pauses of hours, now and then of days.
        let minutes = match draw {
            0..50 => 1 + i64::from(draw % 17),
            50..85 => 180 + i64::from(draw) * 11,
            _ => 800 + i64::from(draw) * 20,
        };
        clock += chrono::Duration::minutes(minutes);
        camera_photo(
            &pictures.join(format!("P{photo:02}.jpg")),
            photo,
            &clock.format("%Y-%m-%d %H:%M").to_string(),
            None,
        );
    }
    session.link(&pictures);
    session.rebuild();

    // Move photos about, checking after each edit.
    for step in 0..24_u32 {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let name = format!("P{:02}.jpg", (state >> 16) % PHOTOS);
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let when = start + chrono::Duration::minutes(i64::from((state >> 16) % 60_000));
        let asset = session.asset(&name);
        session
            .library
            .set_taken(
                &[asset.id],
                medianest_core::CaptureTime::floating(
                    when,
                    medianest_core::DateSource::Manual,
                    medianest_core::Confidence::High,
                ),
            )
            .expect("re-date");
        session.update();
        let updated = partition(&session);
        session.rebuild();
        assert_eq!(updated, partition(&session), "after edit {step}");
    }
}

#[test]
fn removing_or_hiding_every_photo_of_a_moment_removes_it() {
    let session = Session::new();
    three_days(&session);
    let may = session.moment_of("D1_0.jpg").expect("may");
    let ids: Vec<AssetId> = (0..3)
        .map(|photo| session.asset(&format!("D1_{photo}.jpg")).id)
        .collect();
    session.library.set_hidden(&ids, true).expect("hide");
    session.update();
    assert!(session.library.read(|db| db.moment(may.id)).is_err());
    assert_eq!(session.moments().len(), 2);

    session.library.set_hidden(&ids, false).expect("unhide");
    session.update();
    assert_eq!(session.moments().len(), 3);
    let back = session.moment_of("D1_0.jpg").expect("back");
    assert_eq!(back.item_count, 3);

    let march: Vec<AssetId> = (0..3)
        .map(|photo| session.asset(&format!("D0_{photo}.jpg")).id)
        .collect();
    let march_moment = session.moment_of("D0_0.jpg").expect("march");
    let report = session
        .library
        .trash(&march, LinkedPolicy::RemoveFromLibrary)
        .expect("trash");
    assert_eq!(report.forgotten.len(), 3);
    session.update();
    assert!(
        session
            .library
            .read(|db| db.moment(march_moment.id))
            .is_err()
    );
    assert_eq!(session.moments().len(), 2);
}

#[test]
fn live_photo_videos_do_not_take_part() {
    if !MediaToolkit::in_process().video.available() {
        return;
    }
    let session = Session::new();
    let pictures = session.folder("Pictures");
    camera_photo(
        &pictures.join("IMG_0001.jpg"),
        1,
        "2021-12-24 18:00",
        Some(PARIS),
    );
    camera_photo(
        &pictures.join("IMG_0002.jpg"),
        2,
        "2021-12-24 18:05",
        Some(PARIS),
    );
    let clip =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../medianest-media/tests/fixtures/clip.mp4");
    fs::copy(clip, pictures.join("IMG_0001.mp4")).expect("clip");
    session.link(&pictures);
    session.rebuild();
    let moments = session.moments();
    assert_eq!(moments.len(), 1);
    assert_eq!(
        moments[0].item_count, 2,
        "the Live Photo's video is not counted"
    );
    let video = session
        .library
        .read(|db| {
            let items = db.moment_items(LocalRange::ALL)?;
            Ok(items
                .iter()
                .any(|item| item.kind == medianest_core::MediaKind::Video))
        })
        .expect("items");
    assert!(!video);
}

/// Rewrites a catalog the way MediaNest 1.0.0 wrote it: schema version 1,
/// with the same sources, assets, files and settings.
fn downgrade_to_version_one(catalog: &Path) {
    let old = catalog.with_extension("v2");
    fs::rename(catalog, &old).expect("move aside");
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{suffix}", catalog.display()));
    }
    let mut connection = rusqlite::Connection::open(catalog).expect("open");
    medianest_catalog::schema::migrate_to(&mut connection, 1).expect("version 1");
    connection
        .execute("ATTACH DATABASE ?1 AS old", [old.to_string_lossy()])
        .expect("attach");
    let tables: Vec<String> = connection
        .prepare(
            "SELECT name FROM main.sqlite_schema WHERE type = 'table' \
             AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'assets_fts%' \
             AND name IN (SELECT name FROM old.sqlite_schema WHERE type = 'table')",
        )
        .expect("tables")
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<rusqlite::Result<_>>()
        .expect("names");
    for table in tables {
        let columns: Vec<String> = connection
            .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .expect("columns")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("names");
        let list = columns.join(", ");
        connection
            .execute(
                &format!("INSERT INTO main.{table} ({list}) SELECT {list} FROM old.{table}"),
                [],
            )
            .expect("copy");
    }
    connection
        .execute(
            "DELETE FROM main.meta WHERE key IN ('moments_version', 'home')",
            [],
        )
        .expect("meta");
    connection
        .execute("DETACH DATABASE old", [])
        .expect("detach");
    drop(connection);
    fs::remove_file(old).expect("remove old");
}

#[test]
fn a_version_one_catalog_with_photos_is_understood_after_upgrading() {
    let session = Session::new();
    let pictures = holiday(&session);
    session.link(&pictures);
    let root = session.library.root().to_path_buf();
    session.library.close();
    let catalog = root.join(".medianest/catalog.sqlite3");
    downgrade_to_version_one(&catalog);
    {
        let connection = rusqlite::Connection::open(&catalog).expect("open");
        let version: i32 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, 1);
        let assets: i64 = connection
            .query_row("SELECT count(*) FROM assets", [], |row| row.get(0))
            .expect("assets");
        assert_eq!(assets, 30);
    }

    let library = Library::open_with(&root, options(session.dir.path())).expect("reopen");
    assert!(!library.moments_up_to_date().expect("version"));
    let unsorted = library.read(|db| db.source_counts()).expect("sources");
    assert_eq!(unsorted, vec![(AssetSource::Unknown, 30)]);
    let job = library.schedule_understanding().expect("a rebuild starts");
    let finished = library.wait_for_job(job).expect("job");
    assert_eq!(finished.state, JobState::Completed, "{finished:?}");
    assert_eq!(finished.title, "Getting to know your library");
    assert!(library.moments_up_to_date().expect("version"));
    let counts = library.read(|db| db.source_counts()).expect("sources");
    assert!(counts.contains(&(AssetSource::Camera, 27)), "{counts:?}");
    assert!(counts.contains(&(AssetSource::Chats, 1)), "{counts:?}");
    assert!(counts.contains(&(AssetSource::Screenshot, 1)), "{counts:?}");
    assert!(counts.contains(&(AssetSource::Download, 1)), "{counts:?}");
    let moments = library.read(|db| db.moment_counts()).expect("counts");
    assert_eq!((moments.moments, moments.trips), (15, 1));
    assert!(
        library.schedule_understanding().is_none(),
        "nothing left to do"
    );
    library.close();
}

#[test]
fn turning_understanding_off_stops_it_and_keeps_what_was_found() {
    let session = Session::new();
    three_days(&session);
    let mut settings = session.library.settings();
    settings.understand_library = false;
    session.library.set_settings(settings.clone());
    assert!(session.library.rebuild_moments().is_err());
    let asset = session.asset("D0_0.jpg");
    session.library.set_hidden(&[asset.id], true).expect("hide");
    assert!(session.library.schedule_understanding().is_none());
    assert_eq!(session.moments().len(), 3, "moments stay as they were");

    settings.understand_library = true;
    session.library.set_settings(settings);
    session.settle();
    assert_eq!(session.moment_of("D0_1.jpg").expect("march").item_count, 2);
}

#[test]
fn choosing_home_rebuilds_the_trips() {
    let session = Session::new();
    let pictures = holiday(&session);
    session.link(&pictures);
    session.rebuild();
    let job = session
        .library
        .set_home(Some(ROME))
        .expect("set home")
        .expect("a rebuild");
    session.wait(job);
    session.settle();
    let home = session.library.home().expect("home");
    assert_eq!(home.chosen, Some(ROME));
    assert!(home.found.is_some(), "the home found is remembered");
    // Seen from Rome, the twelve evenings in Tehran are the trip.
    let trips = session.library.read(|db| db.trips()).expect("trips");
    assert_eq!(trips.len(), 1);
    assert_eq!(trips[0].place.name(), Some("Tehran"));
    assert_eq!(trips[0].item_count, 12);
    let rome = session.moment_of("IMG_140.jpg").expect("rome");
    assert_eq!(rome.kind, MomentKind::Everyday);

    let job = session
        .library
        .set_home(None)
        .expect("auto home")
        .expect("a rebuild");
    session.wait(job);
    session.settle();
    let trips = session.library.read(|db| db.trips()).expect("trips");
    assert_eq!(trips.len(), 1);
    assert_eq!(trips[0].place.name(), Some("Rome"));
    assert!(session.library.set_home(Some((91.0, 0.0))).is_err());
}

#[test]
fn a_large_import_is_followed_by_one_update() {
    let session = Session::new();
    session.rebuild();
    let card = session.folder("Card/DCIM");
    for photo in 0..40u32 {
        camera_photo(
            &card.join(format!("IMG_{photo:04}.jpg")),
            photo,
            &format!("2024-06-{:02} 1{}:00", 1 + photo / 8, photo % 8),
            None,
        );
    }
    let plan = session
        .library
        .plan_import(&[card], &Control::new(), &|_, _| {})
        .expect("plan");
    let before: HashSet<JobId> = session.library.jobs().iter().map(|job| job.id).collect();
    let job = session.library.import(
        plan,
        ImportOptions {
            mode: ImportMode::Copy,
        },
    );
    session.wait(job);
    wait_until("moments to catch up", || {
        session
            .library
            .read(|db| db.moment_counts())
            .expect("counts")
            .moments
            == 5
    });
    // Give a second update the chance to appear, if one were coming.
    std::thread::sleep(Duration::from_secs(3));
    session.settle();
    let updates: Vec<_> = session
        .library
        .jobs()
        .into_iter()
        .filter(|job| job.kind == "moments" && !before.contains(&job.id))
        .collect();
    assert_eq!(updates.len(), 1, "{updates:#?}");
    assert_eq!(updates[0].title, "Updating moments");
    assert!(
        session
            .library
            .read(|db| db.moments_pending())
            .expect("pending")
            .1
            .is_empty()
    );
}
