#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::Path;

use medianest_catalog::{
    Area, Db, LocalRange, MomentDraft, NewFile, PlaceName, ReviewSubject, Scope, Sort, TripDraft,
    UserMetadata, View, Writer, flags,
};
use medianest_core::query::Query;
use medianest_core::{
    AssetId, AssetMetadata, AssetSource, CaptureTime, Confidence, DateSource, FileStamp,
    FileStatus, Format, GeoPoint, LibraryUuid, MediaKind, MomentKind, PathBytes, Place, ReviewKind,
    SourceId, local_ms_from_naive,
};

fn stamp(size: u64, inode: u64) -> FileStamp {
    FileStamp {
        size,
        mtime_ns: 1,
        ctime_ns: Some(1),
        btime_ns: Some(1),
        device: 1,
        inode,
    }
}

fn metadata(format: Format, taken: &str) -> AssetMetadata {
    let mut meta = AssetMetadata::minimal(format);
    meta.width = Some(4000);
    meta.height = Some(3000);
    if !taken.is_empty() {
        let naive = chrono::NaiveDateTime::parse_from_str(taken, "%Y-%m-%d %H:%M").expect("date");
        meta.taken = CaptureTime::floating(naive, DateSource::Exif, Confidence::Medium);
    }
    meta
}

struct Fixture {
    _dir: tempfile::TempDir,
    writer: Writer,
    linked: SourceId,
    next_inode: u64,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("catalog.sqlite3");
        let mut writer =
            Writer::create(&path, LibraryUuid::new(), &dir.path().join("Media")).expect("create");
        let linked = writer
            .add_source(Path::new("/home/me/Pictures"), "Pictures")
            .expect("source");
        Self {
            _dir: dir,
            writer,
            linked,
            next_inode: 1,
        }
    }

    fn add(&mut self, relpath: &str, meta: &AssetMetadata, hash: Option<[u8; 32]>) -> AssetId {
        self.next_inode += 1;
        let relpath = PathBytes::from_vec(relpath.as_bytes().to_vec());
        let name = relpath.file_name_lossy();
        self.writer
            .add_file(
                &NewFile {
                    source: self.linked,
                    relpath: &relpath,
                    stamp: stamp(100, self.next_inode),
                    status: if hash.is_some() {
                        FileStatus::Verified
                    } else {
                        FileStatus::Unverified
                    },
                    hash,
                },
                &name,
                meta,
            )
            .expect("add file")
            .asset
    }

    fn ids(&self, query: &str) -> Vec<AssetId> {
        self.writer
            .view_ids(&View::library().with_query(Query::parse(query)))
            .expect("view")
    }
}

#[test]
fn create_open_and_reject_foreign_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("catalog.sqlite3");
    let uuid = LibraryUuid::new();
    drop(Writer::create(&path, uuid, dir.path()).expect("create"));
    let writer = Writer::open(&path).expect("reopen");
    assert_eq!(writer.library_uuid().expect("uuid"), uuid);
    assert_eq!(writer.quick_check().expect("check"), "ok");
    assert!(Writer::create(&path, uuid, dir.path()).is_err());
    let reader = Db::open_read_only(&path).expect("reader");
    assert_eq!(reader.managed_source().expect("managed").name, "Library");

    let foreign = dir.path().join("other.sqlite3");
    let conn = rusqlite::Connection::open(&foreign).expect("open");
    conn.execute_batch("CREATE TABLE notes (x TEXT);")
        .expect("table");
    drop(conn);
    assert!(Writer::open(&foreign).is_err());
}

#[test]
fn timeline_orders_by_capture_time_and_puts_unknown_last() {
    let mut fx = Fixture::new();
    let old = fx.add(
        "a/old.jpg",
        &metadata(Format::Jpeg, "2019-05-01 10:00"),
        None,
    );
    let new = fx.add(
        "a/new.jpg",
        &metadata(Format::Jpeg, "2024-01-02 09:30"),
        None,
    );
    let unknown = fx.add("a/unknown.png", &metadata(Format::Png, ""), None);
    let items = fx.writer.timeline(&View::library()).expect("timeline");
    let order: Vec<AssetId> = items.iter().map(|item| item.id).collect();
    assert_eq!(order, vec![new, old, unknown]);
    assert!((items[0].aspect - 4.0 / 3.0).abs() < 1e-3);
    let oldest = fx
        .writer
        .view_ids(&View::library().sorted(Sort::OldestFirst))
        .expect("view");
    assert_eq!(oldest, vec![old, new, unknown]);
}

#[test]
fn a_position_in_a_view_is_found_without_loading_the_rest() {
    let mut fx = Fixture::new();
    let ids: Vec<AssetId> = (1..=5)
        .map(|day| {
            fx.add(
                &format!("a/{day}.jpg"),
                &metadata(Format::Jpeg, &format!("2024-01-0{day} 09:30")),
                None,
            )
        })
        .collect();
    let view = View::library().sorted(Sort::OldestFirst);
    for (position, id) in ids.iter().enumerate() {
        assert_eq!(
            fx.writer.view_id_at(&view, position as u64).expect("at"),
            Some(*id)
        );
    }
    assert_eq!(fx.writer.view_id_at(&view, 5).expect("past the end"), None);
}

#[test]
fn exact_copies_become_one_asset_with_two_files() {
    let mut fx = Fixture::new();
    let hash = [7u8; 32];
    let first = fx.add(
        "one/IMG_1.jpg",
        &metadata(Format::Jpeg, "2020-01-01 00:00"),
        Some(hash),
    );
    let second = fx.add(
        "two/IMG_1 copy.jpg",
        &metadata(Format::Jpeg, "2020-01-01 00:00"),
        Some(hash),
    );
    assert_eq!(first, second);
    assert_eq!(fx.writer.files_of(first).expect("files").len(), 2);
    assert_eq!(fx.writer.stats().expect("stats").assets, 1);
}

#[test]
fn hashing_later_merges_duplicates_and_keeps_user_edits() {
    let mut fx = Fixture::new();
    let a = fx.add("a.jpg", &metadata(Format::Jpeg, "2020-01-01 00:00"), None);
    let b = fx.add("b.jpg", &metadata(Format::Jpeg, "2020-01-01 00:00"), None);
    fx.writer.add_tag(&[a], "Family").expect("tag");
    fx.writer.set_favorite(&[b], true).expect("fav");
    let hash = [9u8; 32];
    let files_a = fx.writer.files_of(a).expect("files");
    let files_b = fx.writer.files_of(b).expect("files");
    assert_eq!(
        fx.writer
            .set_file_hash(files_a[0].file.id, &hash)
            .expect("hash a"),
        None
    );
    assert_eq!(
        fx.writer
            .set_file_hash(files_b[0].file.id, &hash)
            .expect("hash b"),
        Some(b)
    );
    let merged = fx.writer.asset(a).expect("asset");
    assert!(merged.favorite);
    assert_eq!(fx.writer.tags_of(a).expect("tags")[0].name, "Family");
    assert_eq!(fx.writer.files_of(a).expect("files").len(), 2);
    assert!(fx.writer.try_asset(b).expect("lookup").is_none());
    assert_eq!(merged.file_state, FileStatus::Verified);
}

#[test]
fn changed_content_on_a_hashed_file_is_flagged_for_review() {
    let mut fx = Fixture::new();
    let asset = fx.add(
        "a.jpg",
        &metadata(Format::Jpeg, "2020-01-01 00:00"),
        Some([1u8; 32]),
    );
    let file = fx.writer.files_of(asset).expect("files")[0].file.id;
    fx.writer.set_file_hash(file, &[2u8; 32]).expect("rehash");
    assert_eq!(
        fx.writer.asset(asset).expect("asset").file_state,
        FileStatus::Changed
    );
    let reviews = fx
        .writer
        .reviews(Some(ReviewKind::ChangedFile), 10)
        .expect("reviews");
    assert_eq!(reviews.len(), 1);
    let mut meta = metadata(Format::Jpeg, "2020-01-01 00:00");
    meta.width = Some(10);
    fx.writer
        .accept_changed(file, &[2u8; 32], &stamp(120, 99), &meta)
        .expect("accept");
    let accepted = fx.writer.asset(asset).expect("asset");
    assert_eq!(accepted.file_state, FileStatus::Verified);
    assert_eq!(accepted.width, Some(10));
    assert!(
        fx.writer
            .reviews(Some(ReviewKind::ChangedFile), 10)
            .expect("reviews")
            .is_empty()
    );
}

#[test]
fn missing_files_open_one_review_item_and_resolve_when_found() {
    let mut fx = Fixture::new();
    let asset = fx.add(
        "gone.jpg",
        &metadata(Format::Jpeg, "2020-01-01 00:00"),
        None,
    );
    let file = fx.writer.files_of(asset).expect("files")[0].file.id;
    fx.writer
        .set_file_status(file, FileStatus::Missing)
        .expect("missing");
    fx.writer
        .set_file_status(file, FileStatus::Missing)
        .expect("missing again");
    let counts = fx.writer.review_counts().expect("counts");
    assert_eq!(counts, vec![(ReviewKind::MissingFile, 1)]);
    assert_eq!(fx.ids("is:problem"), vec![asset]);
    let moved = PathBytes::from_vec(b"found/gone.jpg".to_vec());
    fx.writer
        .move_file(file, &moved, &stamp(100, 50))
        .expect("move");
    assert!(fx.writer.review_counts().expect("counts").is_empty());
    assert!(fx.ids("is:problem").is_empty());
}

#[test]
fn search_filters_compose() {
    let mut fx = Fixture::new();
    let mut beach = metadata(Format::Jpeg, "2023-07-14 12:00");
    beach.camera_make = Some("Google".into());
    beach.camera_model = Some("Pixel 7".into());
    beach.location = GeoPoint::new(41.38, 2.17, None);
    beach.place = Some(Place {
        city: "Barcelona".into(),
        region: Some("Catalonia".into()),
        country: "Spain".into(),
        country_code: "ES".into(),
    });
    let beach = fx.add("Trips/Spain 2023/beach_sunset.jpg", &beach, None);
    let mut video = metadata(Format::Mp4, "2021-12-24 18:00");
    video.kind = MediaKind::Video;
    let video = fx.add("Family/xmas.mp4", &video, None);
    let screenshot = {
        let mut meta = metadata(Format::Png, "2022-03-01 08:00");
        meta.is_screenshot = true;
        fx.add("Screenshots/Screenshot_1.png", &meta, None)
    };
    fx.writer.add_tag(&[beach, video], "holiday").expect("tag");
    fx.writer.set_favorite(&[video], true).expect("fav");
    fx.writer.set_rating(&[beach], 4).expect("rating");

    assert_eq!(fx.ids("sunset"), vec![beach]);
    assert_eq!(
        fx.ids("spain"),
        vec![beach],
        "folder and place words are searchable"
    );
    assert_eq!(fx.ids("tag:Holiday"), vec![beach, video]);
    assert_eq!(fx.ids("tag:holiday -is:video"), vec![beach]);
    assert_eq!(fx.ids("is:fav"), vec![video]);
    assert_eq!(fx.ids("rating>=3"), vec![beach]);
    assert_eq!(fx.ids("2023"), vec![beach]);
    assert_eq!(fx.ids("december 2021"), vec![video]);
    assert_eq!(fx.ids("month:july"), vec![beach]);
    assert_eq!(fx.ids("camera:pixel"), vec![beach]);
    assert_eq!(fx.ids("place:barcelona"), vec![beach]);
    assert_eq!(fx.ids("has:location"), vec![beach]);
    assert_eq!(fx.ids("-has:tags"), vec![screenshot]);
    assert_eq!(fx.ids("is:screenshot"), vec![screenshot]);
    assert_eq!(fx.ids("in:family"), vec![video]);
    assert_eq!(fx.ids("format:png"), vec![screenshot]);
    assert_eq!(fx.ids("-date:2023"), vec![screenshot, video]);
}

#[test]
fn an_area_holds_the_photos_taken_inside_it() {
    let mut fx = Fixture::new();
    let mut at = |name: &str, latitude: f64, longitude: f64| {
        let mut meta = metadata(Format::Jpeg, "2023-07-14 12:00");
        meta.location = GeoPoint::new(latitude, longitude, None);
        fx.add(name, &meta, None)
    };
    let harbor = at("harbor.jpg", 41.38, 2.17);
    let hills = at("hills.jpg", 41.42, 2.12);
    let island = at("island.jpg", -17.7, 178.0);
    let atoll = at("atoll.jpg", -17.6, -179.5);
    fx.add("undated.jpg", &metadata(Format::Jpeg, ""), None);
    let ids = |area: Area| {
        let view = View {
            scope: Scope::Area(area),
            query: Query::default(),
            sort: Sort::NewestFirst,
        };
        let mut ids = fx.writer.view_ids(&view).expect("view");
        ids.sort();
        ids
    };
    assert_eq!(
        ids(Area::from_degrees(41.3, 2.0, 41.5, 2.3)),
        vec![harbor, hills]
    );
    assert_eq!(ids(Area::from_degrees(41.4, 2.0, 41.5, 2.15)), vec![hills]);
    assert_eq!(
        ids(Area::from_degrees(-18.0, 177.0, -17.0, -179.0)),
        vec![island, atoll],
        "an area across the antimeridian wraps around"
    );
}

#[test]
fn hidden_and_trashed_assets_leave_the_library_view() {
    let mut fx = Fixture::new();
    let a = fx.add("a.jpg", &metadata(Format::Jpeg, "2020-01-01 00:00"), None);
    let b = fx.add("b.jpg", &metadata(Format::Jpeg, "2020-01-02 00:00"), None);
    fx.writer.set_hidden(&[a], true).expect("hide");
    fx.writer.set_trashed(&[b], true).expect("trash");
    assert!(fx.ids("").is_empty());
    assert_eq!(fx.ids("is:hidden"), vec![a]);
    let trash = View {
        scope: Scope::Trash,
        query: Query::default(),
        sort: Sort::NewestFirst,
    };
    let trashed = fx.writer.timeline(&trash).expect("trash");
    assert_eq!(trashed.len(), 1);
    assert!(trashed[0].has(flags::TRASHED));
    fx.writer.set_trashed(&[b], false).expect("restore");
    assert_eq!(fx.ids(""), vec![b]);
}

#[test]
fn tags_rename_merge_and_delete() {
    let mut fx = Fixture::new();
    let a = fx.add("a.jpg", &metadata(Format::Jpeg, "2020-01-01 00:00"), None);
    let b = fx.add("b.jpg", &metadata(Format::Jpeg, "2020-01-02 00:00"), None);
    let kid = fx.writer.add_tag(&[a], "kids").expect("tag");
    let family = fx.writer.add_tag(&[b], "Family").expect("tag");
    let renamed = fx.writer.rename_tag(kid, " children ").expect("rename");
    assert_eq!(renamed, kid);
    assert_eq!(fx.ids("children"), vec![a]);
    let merged = fx
        .writer
        .rename_tag(kid, "family")
        .expect("merge by rename");
    assert_eq!(merged, family);
    let tags = fx.writer.tags().expect("tags");
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].count, 2);
    assert_eq!(tags[0].name, "family");
    fx.writer.delete_tag(family).expect("delete");
    assert!(fx.writer.tags().expect("tags").is_empty());
    assert!(fx.ids("family").is_empty());
    assert_eq!(
        fx.ids(""),
        vec![b, a],
        "deleting a tag never deletes photos"
    );
}

#[test]
fn manual_dates_survive_metadata_refresh_and_can_be_reset() {
    let mut fx = Fixture::new();
    let a = fx.add("a.jpg", &metadata(Format::Jpeg, "2020-01-01 10:00"), None);
    let chosen = chrono::NaiveDate::from_ymd_opt(1999, 12, 31)
        .and_then(|d| d.and_hms_opt(23, 0, 0))
        .expect("date");
    fx.writer
        .set_taken(
            &[a],
            CaptureTime::floating(chosen, DateSource::Manual, Confidence::High),
        )
        .expect("set");
    fx.writer
        .refresh_metadata(a, &metadata(Format::Jpeg, "2020-01-01 10:00"))
        .expect("refresh");
    let asset = fx.writer.asset(a).expect("asset");
    assert_eq!(asset.taken.local_ms, Some(local_ms_from_naive(chosen)));
    assert_eq!(asset.taken.source, DateSource::Manual);
    fx.writer.shift_taken(&[a], 3_600_000).expect("shift");
    fx.writer.reset_taken(&[a]).expect("reset");
    assert_eq!(
        fx.writer.asset(a).expect("asset").taken.source,
        DateSource::Exif
    );
}

#[test]
fn live_photos_pair_by_name_and_hide_the_video() {
    let mut fx = Fixture::new();
    let photo = fx.add(
        "dcim/IMG_0001.HEIC",
        &metadata(Format::Heic, "2024-06-01 10:00"),
        None,
    );
    let mut clip = metadata(Format::Mov, "2024-06-01 10:00");
    clip.kind = MediaKind::Video;
    clip.duration_ms = Some(2_800);
    let video = fx.add("dcim/IMG_0001.MOV", &clip, None);
    let asset = fx.writer.asset(photo).expect("asset");
    assert_eq!(asset.live_video, Some(video));
    assert_eq!(fx.ids(""), vec![photo]);
    assert_eq!(fx.ids("is:live"), vec![photo]);
}

#[test]
fn review_items_deduplicate_per_subject() {
    let mut fx = Fixture::new();
    let path = PathBytes::from_vec(b"/media/card/DSC_1.JPG".to_vec());
    let detail = serde_json::json!({ "reason": "unreadable" });
    let first = fx
        .writer
        .open_review(
            ReviewKind::FailedImport,
            ReviewSubject::Path(&path),
            &detail,
        )
        .expect("open");
    let second = fx
        .writer
        .open_review(
            ReviewKind::FailedImport,
            ReviewSubject::Path(&path),
            &detail,
        )
        .expect("again");
    assert_eq!(first, second);
    let items = fx.writer.reviews(None, 10).expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].subject, "DSC_1.JPG");
    fx.writer
        .close_path_reviews(ReviewKind::FailedImport, &path)
        .expect("close");
    assert!(fx.writer.reviews(None, 10).expect("items").is_empty());
}

#[test]
fn removing_a_source_forgets_only_its_assets() {
    let mut fx = Fixture::new();
    let a = fx.add("a.jpg", &metadata(Format::Jpeg, "2020-01-01 00:00"), None);
    let removed = fx.writer.remove_source(fx.linked).expect("remove");
    assert_eq!(removed.len(), 1);
    assert!(fx.writer.try_asset(a).expect("lookup").is_none());
    let managed = fx.writer.managed_source().expect("managed");
    assert!(fx.writer.remove_source(managed.id).is_err());
}

#[test]
fn metadata_export_round_trips_into_a_new_catalog() {
    let mut fx = Fixture::new();
    let hash = [5u8; 32];
    let a = fx.add(
        "a.jpg",
        &metadata(Format::Jpeg, "2020-01-01 00:00"),
        Some(hash),
    );
    fx.writer.add_tag(&[a], "Trip").expect("tag");
    fx.writer.set_rating(&[a], 5).expect("rating");
    let export = fx.writer.export_metadata().expect("export");
    let json = serde_json::to_string(&export).expect("json");
    let parsed: medianest_catalog::MetadataExport = serde_json::from_str(&json).expect("parse");
    assert_eq!(parsed.assets.len(), 1);

    let mut other = Fixture::new();
    let b = other.add(
        "elsewhere/a.jpg",
        &metadata(Format::Jpeg, "2020-01-01 00:00"),
        Some(hash),
    );
    let entry = &parsed.assets[0];
    let found = other
        .writer
        .asset_by_hash(&entry.hash_bytes().expect("hash"))
        .expect("lookup");
    assert_eq!(found, Some(b));
    other
        .writer
        .apply_user_metadata(b, &entry.metadata)
        .expect("apply");
    let asset = other.writer.asset(b).expect("asset");
    assert_eq!(asset.rating, 5);
    assert_eq!(other.ids("tag:trip"), vec![b]);
    let _unused = UserMetadata::default();
}

#[test]
fn backups_are_standalone_catalogs() {
    let mut fx = Fixture::new();
    fx.add("a.jpg", &metadata(Format::Jpeg, "2020-01-01 00:00"), None);
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("backup.sqlite3");
    fx.writer.backup_to(&target).expect("backup");
    let restored = Db::open_read_only(&target).expect("open backup");
    assert_eq!(restored.stats().expect("stats").assets, 1);
}

fn local(text: &str) -> i64 {
    local_ms_from_naive(
        chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").expect("date"),
    )
}

fn draft(members: &[AssetId], times: (&str, &str), trip: Option<usize>) -> MomentDraft {
    MomentDraft {
        start_local: local(times.0),
        end_local: local(times.1),
        kind: if trip.is_some() {
            MomentKind::Trip
        } else {
            MomentKind::Everyday
        },
        trip,
        cover: members.first().copied(),
        place: PlaceName {
            city: Some("Lyon".into()),
            ..PlaceName::default()
        },
        distance_km: None,
        members: members.to_vec(),
    }
}

#[test]
fn moments_are_stored_and_keep_their_ids_when_recomputed() {
    let mut fx = Fixture::new();
    let a = fx.add("a.jpg", &metadata(Format::Jpeg, "2024-08-14 10:00"), None);
    let b = fx.add("b.jpg", &metadata(Format::Jpeg, "2024-08-14 11:00"), None);
    let c = fx.add("c.jpg", &metadata(Format::Jpeg, "2024-08-15 18:00"), None);
    let morning = ("2024-08-14 10:00", "2024-08-14 11:00");
    let evening = ("2024-08-15 18:00", "2024-08-15 18:00");
    let first = fx
        .writer
        .replace_moments(
            LocalRange::ALL,
            &[],
            &[draft(&[a, b], morning, None), draft(&[c], evening, None)],
        )
        .expect("store");
    assert_eq!((first.moments_added, first.assets_moved), (2, 3));
    let moments = fx.writer.moments().expect("moments");
    assert_eq!(moments.len(), 2);
    let (newer, older) = (moments[0].clone(), moments[1].clone());
    assert_eq!(older.item_count, 2);
    assert_eq!(older.cover, Some(a));
    assert_eq!(older.place.name(), Some("Lyon"));
    assert_eq!(fx.writer.asset(a).expect("a").moment, Some(older.id));
    assert_eq!(
        fx.writer.moment_of(c).expect("of").map(|m| m.id),
        Some(newer.id)
    );

    // The same result changes nothing.
    let again = fx
        .writer
        .replace_moments(
            LocalRange::ALL,
            &[],
            &[draft(&[a, b], morning, None), draft(&[c], evening, None)],
        )
        .expect("again");
    assert!(again.is_empty(), "{again:?}");
    assert_eq!(fx.writer.moments().expect("moments"), moments);

    // Moving one asset keeps both ids.
    let moved = fx
        .writer
        .replace_moments(
            LocalRange::ALL,
            &[],
            &[draft(&[a], morning, None), draft(&[b, c], evening, None)],
        )
        .expect("move");
    assert_eq!((moved.moments_kept, moved.assets_moved), (2, 1));
    assert_eq!(fx.writer.asset(b).expect("b").moment, Some(newer.id));

    // A moment with nothing left is removed and its assets leave it.
    let removed = fx
        .writer
        .replace_moments(LocalRange::ALL, &[], &[draft(&[a], morning, None)])
        .expect("remove");
    assert_eq!(removed.moments_removed, 1);
    assert_eq!(fx.writer.asset(c).expect("c").moment, None);
    assert!(fx.writer.moment(newer.id).is_err());
}

#[test]
fn replacing_a_range_leaves_other_moments_alone() {
    let mut fx = Fixture::new();
    let a = fx.add("a.jpg", &metadata(Format::Jpeg, "2023-01-01 10:00"), None);
    let b = fx.add("b.jpg", &metadata(Format::Jpeg, "2024-01-01 10:00"), None);
    let one = ("2023-01-01 10:00", "2023-01-01 10:00");
    let two = ("2024-01-01 10:00", "2024-01-01 10:00");
    fx.writer
        .replace_moments(
            LocalRange::ALL,
            &[],
            &[draft(&[a], one, None), draft(&[b], two, None)],
        )
        .expect("store");
    let before = fx.writer.moments().expect("moments");
    let range = LocalRange {
        start: local("2023-12-31 00:00"),
        end: local("2024-01-02 00:00"),
    };
    let grown = fx.writer.moment_range_around(range).expect("around");
    assert_eq!(grown, range, "nothing reaches outside the range");
    fx.writer
        .replace_moments(range, &[], &[])
        .expect("empty range");
    let after = fx.writer.moments().expect("moments");
    assert_eq!(after, vec![before[1].clone()]);
    assert_eq!(fx.writer.asset(a).expect("a").moment, Some(before[1].id));
    assert_eq!(fx.writer.asset(b).expect("b").moment, None);

    // A range touching a moment grows to hold all of it.
    let touching = LocalRange {
        start: local("2023-01-01 10:00"),
        end: local("2023-01-01 10:01"),
    };
    let around = fx
        .writer
        .moment_range_around(LocalRange {
            start: local("2022-12-31 00:00"),
            end: touching.start,
        })
        .expect("around");
    assert_eq!(around.start, local("2022-12-31 00:00"));
    assert_eq!(
        around.end, touching.start,
        "a moment starting at the end is outside"
    );
    let around = fx.writer.moment_range_around(touching).expect("around");
    assert!(around.contains(local("2023-01-01 10:00")));
}

#[test]
fn trips_hold_their_moments_and_keep_their_ids() {
    let mut fx = Fixture::new();
    let a = fx.add("a.jpg", &metadata(Format::Jpeg, "2024-08-14 10:00"), None);
    let b = fx.add("b.jpg", &metadata(Format::Jpeg, "2024-08-16 10:00"), None);
    let trip = TripDraft {
        start_local: local("2024-08-14 10:00"),
        end_local: local("2024-08-16 10:00"),
        cover: Some(b),
        item_count: 2,
        place: PlaceName {
            city: Some("Rome".into()),
            country: Some("Italy".into()),
            country_code: Some("IT".into()),
            ..PlaceName::default()
        },
        distance_km: Some(1_100.0),
    };
    let moments = [
        draft(&[a], ("2024-08-14 10:00", "2024-08-14 10:00"), Some(0)),
        draft(&[b], ("2024-08-16 10:00", "2024-08-16 10:00"), Some(0)),
    ];
    fx.writer
        .replace_moments(LocalRange::ALL, std::slice::from_ref(&trip), &moments)
        .expect("store");
    let trips = fx.writer.trips().expect("trips");
    assert_eq!(trips.len(), 1);
    assert_eq!(trips[0].place.name(), Some("Rome"));
    let parts = fx.writer.trip_moments(trips[0].id).expect("parts");
    assert_eq!(parts.len(), 2);
    assert!(parts.iter().all(|m| m.trip == Some(trips[0].id)));
    let counts = fx.writer.moment_counts().expect("counts");
    assert_eq!((counts.moments, counts.trips, counts.day_outs), (2, 1, 0));

    let again = fx
        .writer
        .replace_moments(LocalRange::ALL, &[trip], &moments)
        .expect("again");
    assert_eq!((again.trips_kept, again.trips_added), (1, 0));
    assert_eq!(fx.writer.trips().expect("trips")[0].id, trips[0].id);
    assert!(
        fx.writer
            .replace_moments(LocalRange::ALL, &[], &moments)
            .is_err(),
        "moments may not point at missing trips"
    );
}

#[test]
fn only_trustworthy_visible_own_photos_take_part_in_moments() {
    let mut fx = Fixture::new();
    let mut camera = metadata(Format::Jpeg, "2024-01-01 10:00");
    camera.source = AssetSource::Camera;
    camera.location = GeoPoint::new(48.85, 2.35, None);
    let keep = fx.add("keep.jpg", &camera, None);
    let unknown = fx.add(
        "unknown.jpg",
        &metadata(Format::Jpeg, "2024-01-01 11:00"),
        None,
    );
    let mut chat = metadata(Format::Jpeg, "2024-01-01 12:00");
    chat.source = AssetSource::Chats;
    fx.add("IMG-20240101-WA0001.jpg", &chat, None);
    let mut guessed = metadata(Format::Jpeg, "2024-01-01 13:00");
    guessed.taken.confidence = Confidence::Low;
    fx.add("guessed.jpg", &guessed, None);
    fx.add("undated.jpg", &metadata(Format::Jpeg, ""), None);
    let hidden = fx.add(
        "hidden.jpg",
        &metadata(Format::Jpeg, "2024-01-01 14:00"),
        None,
    );
    fx.writer.set_hidden(&[hidden], true).expect("hide");
    let trashed = fx.add(
        "trashed.jpg",
        &metadata(Format::Jpeg, "2024-01-01 15:00"),
        None,
    );
    fx.writer.set_trashed(&[trashed], true).expect("trash");
    fx.add(
        "dcim/IMG_0001.HEIC",
        &metadata(Format::Heic, "2024-01-01 16:00"),
        None,
    );
    let mut clip = metadata(Format::Mov, "2024-01-01 16:00");
    clip.kind = MediaKind::Video;
    clip.duration_ms = Some(2_000);
    fx.add("dcim/IMG_0001.MOV", &clip, None);
    let mut movie = metadata(Format::Mp4, "2024-01-01 17:00");
    movie.kind = MediaKind::Video;
    let movie = fx.add("movie.mp4", &movie, None);

    let items = fx.writer.moment_items(LocalRange::ALL).expect("items");
    let ids: Vec<AssetId> = items.iter().map(|item| item.id).collect();
    let live_still = fx.ids("is:live")[0];
    assert_eq!(ids, vec![keep, unknown, live_still, movie]);
    assert_eq!(items[0].location, Some((48.85, 2.35)));
    assert_eq!(fx.writer.moment_locations().expect("locations").len(), 1);
    let counts = fx.writer.source_counts().expect("sources");
    assert!(counts.contains(&(AssetSource::Chats, 1)), "{counts:?}");
    assert_eq!(
        fx.writer.asset(keep).expect("asset").source,
        AssetSource::Camera
    );

    fx.writer
        .set_sources(&[(unknown, AssetSource::Download)])
        .expect("set source");
    assert_eq!(
        fx.writer
            .moment_items(LocalRange::ALL)
            .expect("items")
            .len(),
        3
    );
}

#[test]
fn changes_to_capture_times_wait_until_moments_catch_up() {
    let mut fx = Fixture::new();
    let a = fx.add("a.jpg", &metadata(Format::Jpeg, "2024-01-01 10:00"), None);
    let (newest, times) = fx.writer.moments_pending().expect("pending");
    assert_eq!(times, vec![local("2024-01-01 10:00")]);
    fx.writer.clear_moments_pending(newest).expect("clear");
    assert!(fx.writer.moments_pending().expect("pending").1.is_empty());
    fx.writer.shift_taken(&[a], 86_400_000).expect("shift");
    fx.writer.set_favorite(&[a], true).expect("favorite");
    let (_, times) = fx.writer.moments_pending().expect("pending");
    assert_eq!(
        times,
        vec![local("2024-01-01 10:00"), local("2024-01-02 10:00")]
    );
}

#[test]
fn moments_from_earlier_years_are_found_by_day() {
    let mut fx = Fixture::new();
    let a = fx.add("a.jpg", &metadata(Format::Jpeg, "2021-10-12 10:00"), None);
    let b = fx.add("b.jpg", &metadata(Format::Jpeg, "2026-10-12 10:00"), None);
    fx.writer
        .replace_moments(
            LocalRange::ALL,
            &[],
            &[
                draft(&[a], ("2021-10-12 10:00", "2021-10-12 10:00"), None),
                draft(&[b], ("2026-10-12 10:00", "2026-10-12 10:00"), None),
            ],
        )
        .expect("store");
    let this_year = local("2026-01-01 00:00");
    let found = fx.writer.moments_on(1012, this_year, 1).expect("on");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].start_local, local("2021-10-12 10:00"));
    assert!(
        fx.writer
            .moments_on(1012, this_year, 2)
            .expect("on")
            .is_empty()
    );
    assert!(
        fx.writer
            .moments_on(1013, this_year, 1)
            .expect("on")
            .is_empty()
    );
    assert!(
        fx.writer
            .trips_on(1012, this_year, 1)
            .expect("on")
            .is_empty()
    );
}

#[test]
fn sources_and_moments_combine_with_other_filters() {
    let mut fx = Fixture::new();
    let mut rome = metadata(Format::Jpeg, "2024-08-14 10:00");
    rome.source = AssetSource::Camera;
    rome.place = Some(Place {
        city: "Rome".into(),
        region: None,
        country: "Italy".into(),
        country_code: "IT".into(),
    });
    let rome = fx.add("rome.jpg", &rome, None);
    let mut chat = metadata(Format::Jpeg, "2024-08-14 11:00");
    chat.source = AssetSource::Chats;
    let chat = fx.add("IMG-20240814-WA0001.jpg", &chat, None);
    let mut lake = metadata(Format::Jpeg, "2024-09-01 10:00");
    lake.source = AssetSource::Camera;
    let lake = fx.add("lake.jpg", &lake, None);
    let home = fx.add(
        "home.jpg",
        &metadata(Format::Jpeg, "2024-09-02 10:00"),
        None,
    );
    fx.writer.set_favorite(&[lake], true).expect("favorite");

    let trip = TripDraft {
        start_local: local("2024-08-14 10:00"),
        end_local: local("2024-08-14 10:00"),
        cover: Some(rome),
        item_count: 1,
        place: PlaceName::default(),
        distance_km: Some(3_400.0),
    };
    let mut day_out = draft(&[lake], ("2024-09-01 10:00", "2024-09-01 10:00"), None);
    day_out.kind = MomentKind::DayOut;
    fx.writer
        .replace_moments(
            LocalRange::ALL,
            &[trip],
            &[
                draft(&[rome], ("2024-08-14 10:00", "2024-08-14 10:00"), Some(0)),
                day_out,
                draft(&[home], ("2024-09-02 10:00", "2024-09-02 10:00"), None),
            ],
        )
        .expect("moments");
    let moments = fx.writer.moments().expect("moments");
    let trip_id = fx.writer.trips().expect("trips")[0].id;

    assert_eq!(fx.ids("from:camera"), vec![lake, rome]);
    assert_eq!(fx.ids("from:chats"), vec![chat]);
    assert_eq!(fx.ids("-from:chats"), vec![home, lake, rome]);
    assert_eq!(fx.ids("from:unknown"), vec![home]);
    assert_eq!(fx.ids("is:trip"), vec![rome]);
    assert_eq!(fx.ids("is:dayout"), vec![lake]);
    assert_eq!(fx.ids("-is:trip"), vec![home, lake, chat]);
    assert_eq!(fx.ids("is:trip from:camera place:rome 2024"), vec![rome]);
    assert_eq!(fx.ids("is:dayout is:fav"), vec![lake]);
    assert!(fx.ids("is:trip -from:camera").is_empty());
    assert_eq!(fx.ids(&format!("trip:{trip_id}")), vec![rome]);
    assert_eq!(fx.ids(&format!("moment:{}", moments[0].id)), vec![home]);
    assert_eq!(
        fx.ids(&format!("moment:{} -is:fav", moments[1].id)),
        Vec::<AssetId>::new()
    );
    assert!(fx.ids("trip:999").is_empty());
}

#[test]
fn recognized_tags_hold_phrases_corrections_and_found_pictures() {
    let mut fx = Fixture::new();
    let dog = fx.add("dog.jpg", &metadata(Format::Jpeg, "2024-05-01 10:00"), None);
    let park = fx.add(
        "park.jpg",
        &metadata(Format::Jpeg, "2024-05-01 10:10"),
        None,
    );
    let desk = fx.add(
        "desk.jpg",
        &metadata(Format::Jpeg, "2024-05-01 10:20"),
        None,
    );
    let phrases = |list: &[&str]| list.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
    let tag = fx
        .writer
        .create_recognized_tag(" Dog ", &phrases(&["a photo of a  dog", "", "a puppy"]))
        .expect("tag");
    assert!(
        fx.writer
            .create_recognized_tag("cat", &phrases(&[" "]))
            .is_err(),
        "phrases are needed"
    );
    let office = fx
        .writer
        .create_recognized_tag("office", &phrases(&["a photo of an office"]))
        .expect("office");
    let found = fx
        .writer
        .tags()
        .expect("tags")
        .into_iter()
        .find(|tag| tag.name == "Dog")
        .expect("dog");
    assert_eq!(found.phrases, vec!["a photo of a dog", "a puppy"]);
    assert!(found.is_recognized());

    fx.writer
        .replace_recognized(
            None,
            &[(dog, tag, 0.97), (park, tag, 0.61), (desk, office, 0.88)],
        )
        .expect("store");
    assert_eq!(fx.ids("tag:dog"), vec![park, dog]);
    assert_eq!(fx.ids("-tag:dog"), vec![desk]);
    assert_eq!(fx.ids("tag:dog tag:office"), Vec::<AssetId>::new());
    assert_eq!(fx.ids("dog"), vec![park, dog], "words find recognized tags");
    let of_dog = fx.writer.tags_of(dog).expect("tags of");
    assert_eq!(of_dog.len(), 1);
    assert_eq!(of_dog[0].name, "Dog");
    assert!(of_dog[0].score.is_some(), "found, not chosen");

    // Saying a picture does not show a tag takes effect at once and lasts.
    fx.writer
        .set_tag_example(tag, park, Some(false))
        .expect("not a dog");
    assert_eq!(fx.ids("tag:dog"), vec![dog]);
    assert_eq!(fx.ids("dog"), vec![dog], "the index follows");
    fx.writer
        .set_tag_example(tag, desk, Some(true))
        .expect("a dog");
    assert_eq!(fx.ids("tag:dog"), vec![desk, dog]);
    fx.writer.set_tag_example(tag, desk, None).expect("forget");
    fx.writer
        .set_tag_example(tag, dog, Some(true))
        .expect("a dog");
    assert_eq!(fx.writer.tag_examples().expect("examples").len(), 2);
    assert_eq!(
        fx.writer.tags_of(dog).expect("tags")[0].score,
        None,
        "confirming makes the tag the user's"
    );

    // Looking again replaces what was found and keeps what the user said.
    fx.writer
        .replace_recognized(Some(tag), &[(dog, tag, 0.99), (desk, office, 0.1)])
        .expect("store dog");
    assert_eq!(fx.ids("tag:dog"), vec![desk, dog]);
    assert_eq!(fx.ids("tag:office"), vec![desk], "other tags stay");
    fx.writer
        .replace_recognized(Some(tag), &[(park, tag, 0.9)])
        .expect("store dog");
    assert_eq!(
        fx.ids("tag:dog"),
        vec![desk, dog],
        "the user's marks outweigh what was found"
    );
    fx.writer.set_tag_example(tag, park, None).expect("forget");
    assert_eq!(fx.writer.tag_examples().expect("examples").len(), 1);

    // A tag the user adds or removes teaches the model, if it looks for it.
    fx.writer.remove_tag(&[dog], tag).expect("remove");
    assert!(
        fx.writer
            .tag_examples()
            .expect("examples")
            .iter()
            .any(|example| example.asset == dog && !example.shows)
    );
    fx.writer.add_tag(&[dog], "dog").expect("add");
    assert_eq!(fx.writer.tags_of(dog).expect("tags")[0].score, None);
    let plain = fx.writer.add_tag(&[park], "work").expect("plain tag");
    assert!(
        fx.writer
            .tag_examples()
            .expect("examples")
            .iter()
            .all(|example| example.tag != plain),
        "a tag the model does not look for has no examples"
    );

    let tags = fx.writer.tags().expect("tags");
    let office_tag = tags
        .iter()
        .find(|tag| tag.name == "office")
        .expect("office");
    assert_eq!((office_tag.count, office_tag.examples), (1, 0));
    assert_eq!(
        fx.writer.tag_suggestions("d", 5).expect("suggest")[0].value,
        "Dog"
    );

    // Moments are described by the tags a third of their pictures have.
    fx.writer
        .replace_moments(
            LocalRange::ALL,
            &[],
            &[draft(
                &[dog, park, desk],
                ("2024-05-01 10:00", "2024-05-01 10:20"),
                None,
            )],
        )
        .expect("moment");
    let moment = fx.writer.moments().expect("moments")[0].id;
    let described = fx.writer.moment_tags().expect("moment tags");
    assert_eq!(described[&moment], vec!["Dog", "office", "work"]);

    // A tag few moments have names a moment before one most moments have.
    fx.writer
        .replace_moments(
            LocalRange::ALL,
            &[],
            &[
                draft(
                    &[dog, park, desk],
                    ("2024-05-01 10:00", "2024-05-01 10:20"),
                    None,
                ),
                draft(&[dog], ("2024-06-01 10:00", "2024-06-01 10:20"), None),
            ],
        )
        .expect("two moments");
    let both = fx.writer.moment_tags().expect("moment tags");
    let first = fx
        .writer
        .moments()
        .expect("moments")
        .into_iter()
        .find(|m| m.item_count == 3)
        .expect("first")
        .id;
    assert_eq!(both[&first], vec!["office", "work", "Dog"]);
    fx.writer
        .replace_moments(
            LocalRange::ALL,
            &[],
            &[draft(
                &[dog, park, desk],
                ("2024-05-01 10:00", "2024-05-01 10:20"),
                None,
            )],
        )
        .expect("one moment again");
    let moment = fx.writer.moments().expect("moments")[0].id;

    // Without phrases the model stops looking, and what it found goes.
    fx.writer
        .replace_recognized(Some(office), &[(desk, office, 0.9)])
        .expect("store office");
    fx.writer.set_tag_phrases(office, &[]).expect("stop");
    assert!(fx.ids("tag:office").is_empty());
    assert!(
        !fx.writer
            .tags()
            .expect("tags")
            .iter()
            .any(|tag| tag.name == "office" && tag.is_recognized())
    );
    fx.writer.delete_tag(tag).expect("delete");
    assert!(fx.ids("tag:dog").is_empty());
    assert!(fx.writer.tag_examples().expect("examples").is_empty());
    let subjects = fx.writer.recognition_subjects().expect("subjects");
    assert_eq!(subjects.len(), 3);
    assert_eq!(subjects[0].moment, Some(moment));
}
