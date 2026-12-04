//! Schema definition and migrations.

use rusqlite::{Connection, params};

use crate::{CatalogError, Result};

/// `MNST` in ASCII. Identifies a MediaNest catalog file.
pub const APPLICATION_ID: i32 = 0x4D4E_5354;

/// Ordered migrations. Index `n` upgrades `user_version` from `n` to `n + 1`.
const MIGRATIONS: &[&str] = &[V1, V2, V3];

/// Current schema version written by this build.
#[must_use]
pub fn latest_version() -> i32 {
    i32::try_from(MIGRATIONS.len()).unwrap_or(i32::MAX)
}

const V1: &str = r#"
CREATE TABLE meta (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;

CREATE TABLE sources (
    id         INTEGER PRIMARY KEY,
    kind       INTEGER NOT NULL CHECK (kind IN (1, 2)),
    path       BLOB NOT NULL UNIQUE,
    name       TEXT NOT NULL,
    watch      INTEGER NOT NULL DEFAULT 1 CHECK (watch IN (0, 1)),
    status     INTEGER NOT NULL DEFAULT 1 CHECK (status IN (1, 2)),
    added_ms   INTEGER NOT NULL,
    scanned_ms INTEGER
) STRICT;

CREATE TABLE assets (
    id                 INTEGER PRIMARY KEY,
    uuid               BLOB NOT NULL UNIQUE CHECK (length(uuid) = 16),
    kind               INTEGER NOT NULL CHECK (kind IN (1, 2)),
    format             TEXT NOT NULL,
    name               TEXT NOT NULL,
    hash               BLOB CHECK (hash IS NULL OR length(hash) = 32),
    size               INTEGER NOT NULL CHECK (size >= 0),
    width              INTEGER,
    height             INTEGER,
    duration_ms        INTEGER,
    orientation        INTEGER NOT NULL DEFAULT 1 CHECK (orientation BETWEEN 1 AND 8),
    rotation           INTEGER NOT NULL DEFAULT 0 CHECK (rotation IN (0, 90, 180, 270)),
    taken_local        INTEGER,
    taken_offset       INTEGER,
    taken_source       INTEGER NOT NULL DEFAULT 0,
    taken_confidence   INTEGER NOT NULL DEFAULT 0,
    probed_local       INTEGER,
    probed_offset      INTEGER,
    probed_source      INTEGER NOT NULL DEFAULT 0,
    probed_confidence  INTEGER NOT NULL DEFAULT 0,
    camera_make        TEXT,
    camera_model       TEXT,
    lens               TEXT,
    focal_mm           REAL,
    focal35_mm         REAL,
    aperture           REAL,
    exposure_s         REAL,
    iso                INTEGER,
    latitude           REAL,
    longitude          REAL,
    altitude           REAL,
    place_city         TEXT,
    place_region       TEXT,
    place_country      TEXT,
    place_cc           TEXT,
    favorite           INTEGER NOT NULL DEFAULT 0 CHECK (favorite IN (0, 1)),
    rating             INTEGER NOT NULL DEFAULT 0 CHECK (rating BETWEEN 0 AND 5),
    hidden             INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1)),
    caption            TEXT,
    trashed_ms         INTEGER,
    screenshot         INTEGER NOT NULL DEFAULT 0 CHECK (screenshot IN (0, 1)),
    content_id         TEXT,
    motion_offset      INTEGER,
    live_video_id      INTEGER REFERENCES assets (id) ON DELETE SET NULL,
    live_component     INTEGER NOT NULL DEFAULT 0 CHECK (live_component IN (0, 1)),
    color              INTEGER,
    phash              INTEGER,
    thumb_state        INTEGER NOT NULL DEFAULT 0 CHECK (thumb_state IN (0, 1, 2)),
    file_state         INTEGER NOT NULL DEFAULT 1 CHECK (file_state BETWEEN 1 AND 4),
    added_ms           INTEGER NOT NULL,
    updated_ms         INTEGER NOT NULL
) STRICT;

CREATE UNIQUE INDEX assets_hash ON assets (hash) WHERE hash IS NOT NULL;
CREATE INDEX assets_timeline ON assets (taken_local DESC, id DESC);
CREATE INDEX assets_added ON assets (added_ms DESC, id DESC);
CREATE INDEX assets_thumb_pending ON assets (thumb_state) WHERE thumb_state = 0;
CREATE INDEX assets_content_id ON assets (content_id) WHERE content_id IS NOT NULL;
CREATE INDEX assets_trashed ON assets (trashed_ms) WHERE trashed_ms IS NOT NULL;

CREATE TABLE files (
    id          INTEGER PRIMARY KEY,
    asset_id    INTEGER NOT NULL REFERENCES assets (id) ON DELETE CASCADE,
    source_id   INTEGER NOT NULL REFERENCES sources (id) ON DELETE CASCADE,
    relpath     BLOB NOT NULL,
    size        INTEGER NOT NULL CHECK (size >= 0),
    mtime_ns    INTEGER NOT NULL,
    ctime_ns    INTEGER NOT NULL,
    btime_ns    INTEGER,
    device      INTEGER NOT NULL,
    inode       INTEGER NOT NULL,
    status      INTEGER NOT NULL CHECK (status BETWEEN 1 AND 4),
    hash        BLOB CHECK (hash IS NULL OR length(hash) = 32),
    checked_ms  INTEGER,
    trash_path  BLOB,
    added_ms    INTEGER NOT NULL,
    updated_ms  INTEGER NOT NULL,
    UNIQUE (source_id, relpath)
) STRICT;

CREATE INDEX files_asset ON files (asset_id);
CREATE INDEX files_status ON files (status);
CREATE INDEX files_size ON files (size);

CREATE TABLE exclusions (
    source_id INTEGER NOT NULL REFERENCES sources (id) ON DELETE CASCADE,
    relpath   BLOB NOT NULL,
    added_ms  INTEGER NOT NULL,
    PRIMARY KEY (source_id, relpath)
) STRICT, WITHOUT ROWID;

CREATE TABLE tags (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    norm       TEXT NOT NULL UNIQUE,
    created_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE asset_tags (
    asset_id INTEGER NOT NULL REFERENCES assets (id) ON DELETE CASCADE,
    tag_id   INTEGER NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    PRIMARY KEY (asset_id, tag_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX asset_tags_tag ON asset_tags (tag_id, asset_id);

CREATE TABLE albums (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    query      TEXT,
    cover_id   INTEGER REFERENCES assets (id) ON DELETE SET NULL,
    sort       INTEGER NOT NULL DEFAULT 0 CHECK (sort IN (0, 1, 2)),
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE album_assets (
    album_id INTEGER NOT NULL REFERENCES albums (id) ON DELETE CASCADE,
    asset_id INTEGER NOT NULL REFERENCES assets (id) ON DELETE CASCADE,
    position REAL NOT NULL,
    added_ms INTEGER NOT NULL,
    PRIMARY KEY (album_id, asset_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX album_assets_asset ON album_assets (asset_id);

CREATE TABLE review_items (
    id           INTEGER PRIMARY KEY,
    kind         INTEGER NOT NULL,
    asset_id     INTEGER REFERENCES assets (id) ON DELETE CASCADE,
    file_id      INTEGER REFERENCES files (id) ON DELETE CASCADE,
    operation    BLOB,
    path         BLOB,
    detail       TEXT NOT NULL DEFAULT '{}',
    state        INTEGER NOT NULL DEFAULT 0 CHECK (state IN (0, 1, 2)),
    created_ms   INTEGER NOT NULL,
    updated_ms   INTEGER NOT NULL
) STRICT;

CREATE INDEX review_open ON review_items (state, kind);
CREATE UNIQUE INDEX review_open_file ON review_items (kind, file_id)
    WHERE state = 0 AND file_id IS NOT NULL;
CREATE UNIQUE INDEX review_open_asset ON review_items (kind, asset_id)
    WHERE state = 0 AND asset_id IS NOT NULL AND file_id IS NULL;
CREATE UNIQUE INDEX review_open_operation ON review_items (kind, operation)
    WHERE state = 0 AND operation IS NOT NULL;
CREATE UNIQUE INDEX review_open_path ON review_items (kind, path)
    WHERE state = 0 AND path IS NOT NULL AND file_id IS NULL AND asset_id IS NULL AND operation IS NULL;

CREATE TABLE operations (
    uuid            BLOB PRIMARY KEY NOT NULL CHECK (length(uuid) = 16),
    kind            INTEGER NOT NULL,
    state           INTEGER NOT NULL,
    source_path     BLOB,
    temp_path       BLOB,
    dest_relpath    BLOB,
    aside_path      BLOB,
    source_size     INTEGER,
    source_mtime_ns INTEGER,
    source_ctime_ns INTEGER,
    source_btime_ns INTEGER,
    source_device   INTEGER,
    source_inode    INTEGER,
    hash            BLOB CHECK (hash IS NULL OR length(hash) = 32),
    asset_id        INTEGER REFERENCES assets (id) ON DELETE SET NULL,
    file_id         INTEGER REFERENCES files (id) ON DELETE SET NULL,
    batch           TEXT,
    error           TEXT,
    created_ms      INTEGER NOT NULL,
    updated_ms      INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE INDEX operations_state ON operations (state);

CREATE TABLE jobs (
    id          INTEGER PRIMARY KEY,
    kind        TEXT NOT NULL,
    title       TEXT NOT NULL,
    state       INTEGER NOT NULL,
    started_ms  INTEGER NOT NULL,
    finished_ms INTEGER,
    summary     TEXT NOT NULL DEFAULT ''
) STRICT;

CREATE TABLE similar_dismissed (
    a INTEGER NOT NULL REFERENCES assets (id) ON DELETE CASCADE,
    b INTEGER NOT NULL REFERENCES assets (id) ON DELETE CASCADE,
    PRIMARY KEY (a, b)
) STRICT, WITHOUT ROWID;

CREATE VIRTUAL TABLE assets_fts USING fts5 (
    name, tags, albums, camera, place, caption,
    content = '',
    contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);
"#;

/// Sources, moments, trips and labels.
///
/// Every asset gets a `source` (an [`medianest_core::AssetSource`] code) and
/// the moment it belongs to. Moments and trips store structured fields only;
/// titles are made from them when shown. `month_day` is `month * 100 + day`
/// of `start_local`, for finding what happened on a day in earlier years.
///
/// Inserting, re-dating, hiding, trashing or deleting an asset records its
/// old and new capture times in `moments_pending`, so the moments around
/// them can be brought up to date without rereading the whole library.
///
/// Labels are things MediaNest recognizes in pictures, each described by
/// phrases (one per line). `label_examples` holds the user's corrections:
/// pictures that show a label or do not. `asset_labels` holds the labels
/// each picture was found to have, with their probability.
const V2: &str = r#"
CREATE TABLE trips (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    start_local   INTEGER NOT NULL,
    end_local     INTEGER NOT NULL CHECK (end_local >= start_local),
    month_day     INTEGER NOT NULL,
    cover_id      INTEGER REFERENCES assets (id) ON DELETE SET NULL,
    item_count    INTEGER NOT NULL CHECK (item_count >= 0),
    place_city    TEXT,
    place_region  TEXT,
    place_country TEXT,
    place_cc      TEXT,
    distance_km   REAL,
    user_title    TEXT,
    updated_ms    INTEGER NOT NULL
) STRICT;

CREATE INDEX trips_start ON trips (start_local DESC);
CREATE INDEX trips_month_day ON trips (month_day, start_local);

CREATE TABLE moments (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    start_local   INTEGER NOT NULL,
    end_local     INTEGER NOT NULL CHECK (end_local >= start_local),
    month_day     INTEGER NOT NULL,
    kind          INTEGER NOT NULL,
    trip_id       INTEGER REFERENCES trips (id) ON DELETE SET NULL,
    cover_id      INTEGER REFERENCES assets (id) ON DELETE SET NULL,
    item_count    INTEGER NOT NULL CHECK (item_count >= 0),
    place_city    TEXT,
    place_region  TEXT,
    place_country TEXT,
    place_cc      TEXT,
    distance_km   REAL,
    user_title    TEXT,
    updated_ms    INTEGER NOT NULL
) STRICT;

CREATE INDEX moments_start ON moments (start_local DESC);
CREATE INDEX moments_month_day ON moments (month_day, start_local);
CREATE INDEX moments_trip ON moments (trip_id) WHERE trip_id IS NOT NULL;
CREATE INDEX moments_kind ON moments (kind, start_local);

ALTER TABLE assets ADD COLUMN source INTEGER NOT NULL DEFAULT 0;
ALTER TABLE assets ADD COLUMN moment_id INTEGER REFERENCES moments (id) ON DELETE SET NULL;

CREATE INDEX assets_moment ON assets (moment_id) WHERE moment_id IS NOT NULL;

CREATE TABLE moments_pending (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    local_ms INTEGER NOT NULL
) STRICT;

CREATE TRIGGER assets_moments_insert AFTER INSERT ON assets
WHEN NEW.taken_local IS NOT NULL
BEGIN
    INSERT INTO moments_pending (local_ms) VALUES (NEW.taken_local);
END;

CREATE TRIGGER assets_moments_update
AFTER UPDATE OF taken_local, taken_confidence, source, hidden, trashed_ms, live_component ON assets
WHEN OLD.taken_local IS NOT NEW.taken_local
    OR OLD.taken_confidence IS NOT NEW.taken_confidence
    OR OLD.source IS NOT NEW.source
    OR OLD.hidden IS NOT NEW.hidden
    OR OLD.trashed_ms IS NOT NEW.trashed_ms
    OR OLD.live_component IS NOT NEW.live_component
BEGIN
    INSERT INTO moments_pending (local_ms) SELECT OLD.taken_local WHERE OLD.taken_local IS NOT NULL;
    INSERT INTO moments_pending (local_ms) SELECT NEW.taken_local
        WHERE NEW.taken_local IS NOT NULL AND NEW.taken_local IS NOT OLD.taken_local;
END;

CREATE TRIGGER assets_moments_delete AFTER DELETE ON assets
WHEN OLD.taken_local IS NOT NULL
BEGIN
    INSERT INTO moments_pending (local_ms) VALUES (OLD.taken_local);
END;

CREATE TABLE labels (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    norm       TEXT NOT NULL UNIQUE,
    phrases    TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE label_examples (
    label_id INTEGER NOT NULL REFERENCES labels (id) ON DELETE CASCADE,
    asset_id INTEGER NOT NULL REFERENCES assets (id) ON DELETE CASCADE,
    shows    INTEGER NOT NULL CHECK (shows IN (0, 1)),
    added_ms INTEGER NOT NULL,
    PRIMARY KEY (label_id, asset_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX label_examples_asset ON label_examples (asset_id);

CREATE TABLE asset_labels (
    asset_id INTEGER NOT NULL REFERENCES assets (id) ON DELETE CASCADE,
    label_id INTEGER NOT NULL REFERENCES labels (id) ON DELETE CASCADE,
    score    REAL NOT NULL,
    PRIMARY KEY (asset_id, label_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX asset_labels_label ON asset_labels (label_id, asset_id);
"#;

/// What the search index holds for an asset: its row id, then the columns of
/// `assets_fts`, selected `FROM assets a`.
macro_rules! search_document {
    () => {
        "a.id, \
         a.name || ' ' || coalesce((SELECT group_concat(CAST(f.relpath AS TEXT), ' ') FROM files f WHERE f.asset_id = a.id), ''), \
         coalesce((SELECT group_concat(t.name, ' ') FROM asset_tags at JOIN tags t ON t.id = at.tag_id WHERE at.asset_id = a.id), ''), \
         trim(coalesce(a.camera_make, '') || ' ' || coalesce(a.camera_model, '') || ' ' || coalesce(a.lens, '')), \
         trim(coalesce(a.place_city, '') || ' ' || coalesce(a.place_region, '') || ' ' || coalesce(a.place_country, '')), \
         coalesce(a.caption, '')"
    };
}

/// Inserts search index rows, to be followed by `FROM assets a` and a condition.
macro_rules! search_insert {
    () => {
        concat!(
            "INSERT INTO assets_fts (rowid, name, tags, camera, place, caption) SELECT ",
            search_document!()
        )
    };
}

/// Inserts the search index row of the one asset whose id is the parameter.
pub(crate) const SEARCH_INSERT_ONE: &str =
    concat!(search_insert!(), " FROM assets a WHERE a.id = ?");

/// Tags that recognize what pictures show, and no albums.
///
/// A tag is a name on a picture. Some are chosen by the user, and some are
/// found by the recognition model: a tag with `phrases` (one per line,
/// describing what it looks like) is recognized, and `asset_tags.score` is
/// the probability of a recognized tag, `NULL` for one the user chose.
/// `tag_examples` holds the user's corrections: pictures that show a tag
/// (`shows = 1`) or do not (`shows = 0`).
///
/// Albums become tags of the same name. The labels of version 2 become
/// recognized tags: the pictures they were found on keep them, and the ones
/// the user marked keep their marks. Albums with a saved search have no
/// pictures of their own and are dropped.
const V3: &str = concat!(
    r#"
ALTER TABLE tags ADD COLUMN phrases TEXT;
ALTER TABLE asset_tags ADD COLUMN score REAL;

CREATE TABLE tag_examples (
    tag_id   INTEGER NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    asset_id INTEGER NOT NULL REFERENCES assets (id) ON DELETE CASCADE,
    shows    INTEGER NOT NULL CHECK (shows IN (0, 1)),
    added_ms INTEGER NOT NULL,
    PRIMARY KEY (tag_id, asset_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX tag_examples_asset ON tag_examples (asset_id);

INSERT OR IGNORE INTO tags (name, norm, created_ms)
SELECT name, lower(name), created_ms FROM albums WHERE query IS NULL;

INSERT OR IGNORE INTO asset_tags (asset_id, tag_id)
SELECT aa.asset_id, t.id FROM album_assets aa
JOIN albums al ON al.id = aa.album_id AND al.query IS NULL
JOIN tags t ON t.norm = lower(al.name);

INSERT INTO tags (name, norm, phrases, created_ms)
SELECT name, norm, phrases, created_ms FROM labels WHERE true
ON CONFLICT (norm) DO UPDATE SET phrases = excluded.phrases;

INSERT INTO tag_examples (tag_id, asset_id, shows, added_ms)
SELECT t.id, le.asset_id, le.shows, le.added_ms FROM label_examples le
JOIN labels l ON l.id = le.label_id
JOIN tags t ON t.norm = l.norm;

INSERT OR IGNORE INTO asset_tags (asset_id, tag_id, score)
SELECT al.asset_id, t.id, al.score FROM asset_labels al
JOIN labels l ON l.id = al.label_id
JOIN tags t ON t.norm = l.norm;

UPDATE asset_tags SET score = NULL WHERE EXISTS (
    SELECT 1 FROM tag_examples te WHERE te.tag_id = asset_tags.tag_id
    AND te.asset_id = asset_tags.asset_id AND te.shows = 1);

DROP TABLE asset_labels;
DROP TABLE label_examples;
DROP TABLE labels;
DROP TABLE album_assets;
DROP TABLE albums;

DROP TABLE assets_fts;
CREATE VIRTUAL TABLE assets_fts USING fts5 (
    name, tags, camera, place, caption,
    content = '',
    contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);
"#,
    search_insert!(),
    " FROM assets a;"
);

/// Applies pending migrations. Fails for catalogs written by a newer build.
pub fn migrate(connection: &mut Connection) -> Result<()> {
    migrate_to(connection, latest_version())
}

/// Applies migrations up to schema `target`, which may be older than the
/// latest, for example to write a catalog as an earlier version did.
pub fn migrate_to(connection: &mut Connection, target: i32) -> Result<()> {
    let application_id: i32 =
        connection.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    let version: i32 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version == 0 {
        let tables: i64 = connection.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type = 'table'",
            [],
            |row| row.get(0),
        )?;
        if tables > 0 && application_id != APPLICATION_ID {
            return Err(CatalogError::NotACatalog);
        }
    } else if application_id != APPLICATION_ID {
        return Err(CatalogError::NotACatalog);
    }
    if version > latest_version() {
        return Err(CatalogError::TooNew {
            found: version,
            supported: latest_version(),
        });
    }
    for (index, sql) in MIGRATIONS
        .iter()
        .enumerate()
        .take(usize::try_from(target).unwrap_or(0))
        .skip(usize::try_from(version).unwrap_or(0))
    {
        let target = i32::try_from(index + 1).unwrap_or(i32::MAX);
        let transaction = connection.transaction()?;
        transaction.execute_batch(sql)?;
        transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
        transaction.pragma_update(None, "user_version", target)?;
        transaction.commit()?;
        tracing::info!(version = target, "catalog schema migrated");
    }
    Ok(())
}

/// Reads the schema version without changing anything.
pub fn version(connection: &Connection) -> Result<i32> {
    Ok(connection.query_row("PRAGMA user_version", params![], |row| row.get(0))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A catalog as version 1.0.0 wrote it, with one source and two assets.
    fn version_one() -> Connection {
        let mut connection = Connection::open_in_memory().expect("open");
        connection
            .pragma_update(None, "foreign_keys", true)
            .expect("foreign keys");
        let transaction = connection.transaction().expect("transaction");
        transaction.execute_batch(V1).expect("v1");
        transaction
            .pragma_update(None, "application_id", APPLICATION_ID)
            .expect("application id");
        transaction
            .pragma_update(None, "user_version", 1)
            .expect("version");
        transaction
            .execute_batch(
                "INSERT INTO sources (kind, path, name, added_ms) VALUES (1, x'2f6d', 'Library', 1);
                 INSERT INTO assets (uuid, kind, format, name, size, taken_local, taken_confidence, added_ms, updated_ms)
                 VALUES (zeroblob(16), 1, 'jpeg', 'IMG_1.jpg', 10, 1688205300000, 2, 1, 1),
                        (x'01000000000000000000000000000000', 1, 'jpeg', 'IMG_2.jpg', 10, NULL, 0, 1, 1);",
            )
            .expect("data");
        transaction.commit().expect("commit");
        connection
    }

    fn count(connection: &Connection, sql: &str) -> i64 {
        connection
            .query_row(sql, [], |row| row.get(0))
            .expect("count")
    }

    #[test]
    fn version_two_keeps_existing_assets_and_gives_them_a_source() {
        let mut connection = version_one();
        migrate(&mut connection).expect("migrate");
        assert_eq!(version(&connection).expect("version"), latest_version());
        assert_eq!(count(&connection, "SELECT count(*) FROM assets"), 2);
        assert_eq!(
            count(
                &connection,
                "SELECT count(*) FROM assets WHERE source = 0 AND moment_id IS NULL"
            ),
            2
        );
        assert_eq!(count(&connection, "SELECT count(*) FROM moments"), 0);
        assert_eq!(count(&connection, "SELECT count(*) FROM trips"), 0);
        assert_eq!(
            count(&connection, "SELECT count(*) FROM moments_pending"),
            0
        );
        // Migrating again changes nothing.
        migrate(&mut connection).expect("migrate again");
        assert_eq!(version(&connection).expect("version"), latest_version());
    }

    #[test]
    fn albums_and_labels_become_tags() {
        let mut connection = version_one();
        migrate_to(&mut connection, 2).expect("version 2");
        connection
            .execute_batch(
                "INSERT INTO tags (name, norm, created_ms) VALUES ('Trip', 'trip', 1);
                 INSERT INTO asset_tags (asset_id, tag_id) VALUES (1, 1);
                 INSERT INTO albums (name, query, sort, created_ms, updated_ms)
                 VALUES ('Best', NULL, 0, 1, 1), ('Smart', 'is:fav', 1, 1, 1);
                 INSERT INTO album_assets (album_id, asset_id, position, added_ms)
                 VALUES (1, 1, 1.0, 1), (1, 2, 2.0, 1);
                 INSERT INTO labels (name, norm, phrases, created_ms, updated_ms)
                 VALUES ('Dog', 'dog', 'a photo of a dog', 1, 1), ('Trip', 'trip', 'a trip', 1, 1);
                 INSERT INTO asset_labels (asset_id, label_id, score)
                 VALUES (1, 1, 0.9), (2, 1, 1.0), (2, 2, 0.7);
                 INSERT INTO label_examples (label_id, asset_id, shows, added_ms)
                 VALUES (1, 2, 1, 1);
                 INSERT INTO assets_fts (rowid, name, tags, albums, camera, place, caption)
                 VALUES (1, 'IMG_1.jpg', 'Trip', 'Best', '', '', '');",
            )
            .expect("data");
        migrate(&mut connection).expect("migrate");
        assert_eq!(version(&connection).expect("version"), 3);
        let names = |sql: &str| -> Vec<String> {
            connection
                .prepare(sql)
                .expect("prepare")
                .query_map([], |row| row.get(0))
                .expect("query")
                .collect::<rusqlite::Result<_>>()
                .expect("rows")
        };
        assert_eq!(
            names("SELECT name FROM tags ORDER BY norm"),
            vec!["Best", "Dog", "Trip"],
            "albums with pictures and labels are tags; saved searches are dropped"
        );
        assert_eq!(
            names("SELECT phrases FROM tags WHERE norm = 'trip'"),
            vec!["a trip"],
            "a label and a tag of one name become one tag"
        );
        // Picture 2 was marked as a dog, so the dog is its own; picture 1
        // was found to have one.
        assert_eq!(
            names(
                "SELECT t.name || ':' || coalesce(at.score, 'user') FROM asset_tags at \
                 JOIN tags t ON t.id = at.tag_id ORDER BY at.asset_id, t.norm"
            ),
            vec![
                "Best:user",
                "Dog:0.9",
                "Trip:user",
                "Best:user",
                "Dog:user",
                "Trip:0.7"
            ]
        );
        assert_eq!(count(&connection, "SELECT count(*) FROM tag_examples"), 1);
        for gone in [
            "albums",
            "album_assets",
            "labels",
            "label_examples",
            "asset_labels",
        ] {
            assert_eq!(
                count(
                    &connection,
                    &format!("SELECT count(*) FROM sqlite_schema WHERE name = '{gone}'")
                ),
                0,
                "{gone} is gone"
            );
        }
        // The search index is rebuilt from the tags.
        assert_eq!(
            count(
                &connection,
                "SELECT count(*) FROM assets_fts WHERE assets_fts MATCH 'best'"
            ),
            2
        );
    }

    #[test]
    fn changes_that_move_moments_are_recorded() {
        let mut connection = version_one();
        migrate(&mut connection).expect("migrate");
        let pending = |connection: &Connection| -> Vec<i64> {
            let mut statement = connection
                .prepare("SELECT local_ms FROM moments_pending ORDER BY id")
                .expect("prepare");
            statement
                .query_map([], |row| row.get(0))
                .expect("query")
                .collect::<rusqlite::Result<_>>()
                .expect("rows")
        };
        // Favorites and ratings do not change moments.
        connection
            .execute(
                "UPDATE assets SET favorite = 1, rating = 4 WHERE id = 1",
                [],
            )
            .expect("favorite");
        assert!(pending(&connection).is_empty());
        // Re-dating records both the old and the new time.
        connection
            .execute(
                "UPDATE assets SET taken_local = 1688291700000 WHERE id = 1",
                [],
            )
            .expect("re-date");
        assert_eq!(
            pending(&connection),
            vec![1_688_205_300_000, 1_688_291_700_000]
        );
        connection
            .execute("DELETE FROM moments_pending", [])
            .expect("clear");
        connection
            .execute("UPDATE assets SET hidden = 1 WHERE id = 1", [])
            .expect("hide");
        connection
            .execute("UPDATE assets SET source = 2 WHERE id = 1", [])
            .expect("source");
        connection
            .execute("DELETE FROM assets WHERE id = 1", [])
            .expect("delete");
        assert_eq!(pending(&connection), vec![1_688_291_700_000; 3]);
        // Assets without a date are never pending.
        connection
            .execute("UPDATE assets SET hidden = 1 WHERE id = 2", [])
            .expect("hide undated");
        assert_eq!(pending(&connection).len(), 3);
    }
}
