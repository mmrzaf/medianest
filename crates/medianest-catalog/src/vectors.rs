//! Picture and phrase vectors, kept next to the thumbnail cache.
//!
//! Vectors are derived from thumbnails by a recognition model and can be
//! made again, so they live outside the library, in their own small SQLite
//! file. Each vector is stored with the name of the model that made it.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use medianest_core::AssetUuid;
use rusqlite::{Connection, OptionalExtension, params};

use crate::Result;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS models (
    name  TEXT PRIMARY KEY NOT NULL,
    scale REAL NOT NULL,
    bias  REAL NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS pictures (
    model  TEXT NOT NULL,
    uuid   BLOB NOT NULL,
    vector BLOB NOT NULL,
    PRIMARY KEY (model, uuid)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS phrases (
    model  TEXT NOT NULL,
    phrase TEXT NOT NULL,
    vector BLOB NOT NULL,
    PRIMARY KEY (model, phrase)
) STRICT, WITHOUT ROWID;
";

/// How a model turns similarity into a logit, as SigLIP's scale and bias.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelScale {
    pub scale: f32,
    pub bias: f32,
}

#[derive(Debug)]
pub struct VectorStore {
    conn: Connection,
}

fn to_bytes(vector: &[f32]) -> Vec<u8> {
    vector
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn from_bytes(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

impl VectorStore {
    /// Opens the store, creating it when needed.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                crate::CatalogError::Unsupported(format!(
                    "cannot create {}: {error}",
                    parent.display()
                ))
            })?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    pub fn scale(&self, model: &str) -> Result<Option<ModelScale>> {
        #[allow(clippy::cast_possible_truncation)]
        Ok(self
            .conn
            .query_row(
                "SELECT scale, bias FROM models WHERE name = ?",
                [model],
                |row| {
                    Ok(ModelScale {
                        scale: row.get::<_, f64>(0)? as f32,
                        bias: row.get::<_, f64>(1)? as f32,
                    })
                },
            )
            .optional()?)
    }

    pub fn set_scale(&mut self, model: &str, scale: ModelScale) -> Result<()> {
        self.conn.execute(
            "INSERT INTO models (name, scale, bias) VALUES (?1, ?2, ?3) \
             ON CONFLICT (name) DO UPDATE SET scale = ?2, bias = ?3",
            params![model, f64::from(scale.scale), f64::from(scale.bias)],
        )?;
        Ok(())
    }

    /// Pictures that have a vector from `model`.
    pub fn picture_ids(&self, model: &str) -> Result<HashSet<AssetUuid>> {
        let mut statement = self
            .conn
            .prepare("SELECT uuid FROM pictures WHERE model = ?")?;
        let rows = statement.query_map([model], |row| row.get::<_, Vec<u8>>(0))?;
        let mut ids = HashSet::new();
        for row in rows {
            if let Some(uuid) = AssetUuid::from_slice(&row?) {
                ids.insert(uuid);
            }
        }
        Ok(ids)
    }

    /// Every picture vector from `model`.
    pub fn pictures(&self, model: &str) -> Result<HashMap<AssetUuid, Vec<f32>>> {
        let mut statement = self
            .conn
            .prepare("SELECT uuid, vector FROM pictures WHERE model = ?")?;
        let rows = statement.query_map([model], |row| {
            Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        let mut vectors = HashMap::new();
        for row in rows {
            let (uuid, vector) = row?;
            if let Some(uuid) = AssetUuid::from_slice(&uuid) {
                vectors.insert(uuid, from_bytes(&vector));
            }
        }
        Ok(vectors)
    }

    pub fn put_pictures(&mut self, model: &str, vectors: &[(AssetUuid, Vec<f32>)]) -> Result<()> {
        let transaction = self.conn.transaction()?;
        {
            let mut statement = transaction.prepare_cached(
                "INSERT OR REPLACE INTO pictures (model, uuid, vector) VALUES (?, ?, ?)",
            )?;
            for (uuid, vector) in vectors {
                statement.execute(params![model, uuid.as_bytes().as_slice(), to_bytes(vector)])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Forgets vectors of other models and of pictures not in `keep`.
    /// Returns how many were forgotten.
    pub fn retain_pictures(&mut self, model: &str, keep: &HashSet<AssetUuid>) -> Result<usize> {
        let mut removed = self
            .conn
            .execute("DELETE FROM pictures WHERE model != ?", [model])?;
        removed += self
            .conn
            .execute("DELETE FROM phrases WHERE model != ?", [model])?;
        let stale: Vec<AssetUuid> = self
            .picture_ids(model)?
            .into_iter()
            .filter(|uuid| !keep.contains(uuid))
            .collect();
        let transaction = self.conn.transaction()?;
        {
            let mut statement =
                transaction.prepare_cached("DELETE FROM pictures WHERE model = ? AND uuid = ?")?;
            for uuid in &stale {
                removed += statement.execute(params![model, uuid.as_bytes().as_slice()])?;
            }
        }
        transaction.commit()?;
        Ok(removed)
    }

    pub fn phrase(&self, model: &str, phrase: &str) -> Result<Option<Vec<f32>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT vector FROM phrases WHERE model = ? AND phrase = ?",
                [model, phrase],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?
            .map(|bytes| from_bytes(&bytes)))
    }

    pub fn put_phrase(&mut self, model: &str, phrase: &str, vector: &[f32]) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO phrases (model, phrase, vector) VALUES (?, ?, ?)",
            params![model, phrase, to_bytes(vector)],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors_round_trip_per_model() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = VectorStore::open(&dir.path().join("cache/vectors.sqlite3")).expect("open");
        let (a, b) = (AssetUuid::new(), AssetUuid::new());
        store
            .put_pictures("m1", &[(a, vec![0.5, -0.25]), (b, vec![1.0, 0.0])])
            .expect("put");
        store
            .put_pictures("m2", &[(a, vec![0.0, 1.0])])
            .expect("put");
        assert_eq!(store.pictures("m1").expect("get")[&a], vec![0.5, -0.25]);
        assert_eq!(store.picture_ids("m2").expect("ids"), HashSet::from([a]));
        store
            .put_phrase("m1", "a dog", &[0.1, 0.2])
            .expect("phrase");
        assert_eq!(
            store.phrase("m1", "a dog").expect("phrase"),
            Some(vec![0.1, 0.2])
        );
        assert_eq!(store.phrase("m2", "a dog").expect("phrase"), None);
        let scale = ModelScale {
            scale: 117.3,
            bias: -12.9,
        };
        store.set_scale("m1", scale).expect("scale");
        assert_eq!(store.scale("m1").expect("scale"), Some(scale));

        let removed = store
            .retain_pictures("m1", &HashSet::from([a]))
            .expect("retain");
        assert_eq!(removed, 2, "m2's vector and b's");
        assert_eq!(store.picture_ids("m1").expect("ids"), HashSet::from([a]));
        assert!(store.picture_ids("m2").expect("ids").is_empty());
    }
}
