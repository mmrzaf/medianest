//! Labels: things MediaNest recognizes in pictures, the user's corrections,
//! and the labels each picture was found to have.

use std::collections::HashMap;

use medianest_core::{AssetId, AssetUuid, LabelId, MomentId, normalize_tag, now_ms, tidy_tag};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::convert::{u64_of, uuid_of};
use crate::db::Db;
use crate::writer::Writer;
use crate::{CatalogError, Result};

/// A label of a moment is one at least this share of its pictures have.
const MOMENT_LABEL_SHARE: u64 = 3;
/// A moment is described by at most this many labels.
const MOMENT_LABELS: usize = 3;

/// Something MediaNest recognizes in pictures.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub id: LabelId,
    pub name: String,
    /// Phrases describing what the label looks like, such as "a photo of a dog".
    pub phrases: Vec<String>,
    /// Pictures found to have it, outside the trash.
    pub count: u64,
    /// Pictures the user marked as showing it or not.
    pub examples: u64,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// A label a picture was found to have.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetLabel {
    pub label: LabelId,
    pub name: String,
    /// Probability that the picture shows it, in `[0, 1]`.
    pub score: f32,
    /// Whether the user marked this picture as showing it.
    pub confirmed: bool,
}

/// A picture that can have labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LabelSubject {
    pub id: AssetId,
    pub uuid: AssetUuid,
    pub moment: Option<MomentId>,
    /// Its thumbnail exists, so it can be looked at.
    pub thumbnail_ready: bool,
}

/// A user's correction: this picture shows the label (`shows`) or does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelExample {
    pub label: LabelId,
    pub asset: AssetId,
    pub shows: bool,
}

fn phrases_of(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn tidy_phrases(phrases: &[String]) -> Result<String> {
    let lines: Vec<String> = phrases
        .iter()
        .flat_map(|phrase| phrase.lines())
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return Err(CatalogError::Invalid(
            "a label needs at least one phrase describing it".into(),
        ));
    }
    Ok(lines.join("\n"))
}

const LABEL_SELECT: &str = "SELECT l.id, l.name, l.phrases, l.created_ms, l.updated_ms, \
    (SELECT count(*) FROM asset_labels al JOIN assets a ON a.id = al.asset_id \
     WHERE al.label_id = l.id AND a.trashed_ms IS NULL), \
    (SELECT count(*) FROM label_examples le WHERE le.label_id = l.id) FROM labels l";

fn label_from_row(row: &Row<'_>) -> rusqlite::Result<Label> {
    let phrases: String = row.get(2)?;
    Ok(Label {
        id: LabelId(row.get(0)?),
        name: row.get(1)?,
        phrases: phrases_of(&phrases),
        created_ms: row.get(3)?,
        updated_ms: row.get(4)?,
        count: u64_of(row.get(5)?),
        examples: u64_of(row.get(6)?),
    })
}

impl Db {
    /// Every label, by name.
    pub fn labels(&self) -> Result<Vec<Label>> {
        let mut statement = self
            .conn
            .prepare(&format!("{LABEL_SELECT} ORDER BY l.norm"))?;
        let rows = statement.query_map([], label_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn label(&self, id: LabelId) -> Result<Label> {
        self.conn
            .query_row(
                &format!("{LABEL_SELECT} WHERE l.id = ?"),
                [id.get()],
                label_from_row,
            )
            .optional()?
            .ok_or(CatalogError::NotFound("label"))
    }

    /// The label with this name, in any case.
    pub fn label_by_name(&self, name: &str) -> Result<Option<Label>> {
        Ok(self
            .conn
            .query_row(
                &format!("{LABEL_SELECT} WHERE l.norm = ?"),
                [normalize_tag(name)],
                label_from_row,
            )
            .optional()?)
    }

    /// The labels a picture was found to have, most likely first.
    pub fn labels_of(&self, asset: AssetId) -> Result<Vec<AssetLabel>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT l.id, l.name, al.score, coalesce(le.shows, 0) FROM asset_labels al \
             JOIN labels l ON l.id = al.label_id \
             LEFT JOIN label_examples le ON le.label_id = al.label_id AND le.asset_id = al.asset_id \
             WHERE al.asset_id = ? ORDER BY al.score DESC, l.norm",
        )?;
        let rows = statement.query_map([asset.get()], |row| {
            #[allow(clippy::cast_possible_truncation)]
            Ok(AssetLabel {
                label: LabelId(row.get(0)?),
                name: row.get(1)?,
                score: row.get::<_, f64>(2)? as f32,
                confirmed: row.get::<_, i64>(3)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every correction the user made.
    pub fn label_examples(&self) -> Result<Vec<LabelExample>> {
        let mut statement = self
            .conn
            .prepare("SELECT label_id, asset_id, shows FROM label_examples")?;
        let rows = statement.query_map([], |row| {
            Ok(LabelExample {
                label: LabelId(row.get(0)?),
                asset: AssetId(row.get(1)?),
                shows: row.get::<_, i64>(2)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Labels whose name starts with `prefix`, with how many pictures have them.
    pub fn label_suggestions(&self, prefix: &str, limit: u32) -> Result<Vec<crate::Facet>> {
        let pattern = format!("{}%", normalize_tag(prefix).replace(['%', '_'], ""));
        let mut statement = self.conn.prepare_cached(
            "SELECT l.name, NULL, count(a.id) AS n FROM labels l \
             LEFT JOIN asset_labels al ON al.label_id = l.id \
             LEFT JOIN assets a ON a.id = al.asset_id AND a.trashed_ms IS NULL \
             WHERE l.norm LIKE ?1 GROUP BY l.id ORDER BY n DESC, l.norm LIMIT ?2",
        )?;
        let rows = statement.query_map(params![pattern, limit], |row| {
            Ok(crate::Facet {
                value: row.get(0)?,
                detail: row.get(1)?,
                count: u64_of(row.get(2)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The labels that describe each moment: those at least a third of its
    /// pictures have, most common first, at most three.
    pub fn moment_labels(&self) -> Result<HashMap<MomentId, Vec<String>>> {
        let mut statement = self.conn.prepare(
            "SELECT a.moment_id, l.name, count(*) AS n, m.item_count FROM asset_labels al \
             JOIN assets a ON a.id = al.asset_id JOIN moments m ON m.id = a.moment_id \
             JOIN labels l ON l.id = al.label_id \
             GROUP BY a.moment_id, al.label_id ORDER BY a.moment_id, n DESC, l.norm",
        )?;
        let mut found: HashMap<MomentId, Vec<String>> = HashMap::new();
        let rows = statement.query_map([], |row| {
            Ok((
                MomentId(row.get(0)?),
                row.get::<_, String>(1)?,
                u64_of(row.get(2)?),
                u64_of(row.get(3)?),
            ))
        })?;
        for row in rows {
            let (moment, name, count, items) = row?;
            let labels = found.entry(moment).or_default();
            if count * MOMENT_LABEL_SHARE >= items && labels.len() < MOMENT_LABELS {
                labels.push(name);
            }
        }
        found.retain(|_, labels| !labels.is_empty());
        Ok(found)
    }

    /// Pictures that can have labels: everything outside the trash except
    /// the video half of Live Photos.
    pub fn label_subjects(&self) -> Result<Vec<LabelSubject>> {
        let mut statement = self.conn.prepare(
            "SELECT id, uuid, moment_id, thumb_state FROM assets \
             WHERE trashed_ms IS NULL AND live_component = 0 ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            let uuid: Vec<u8> = row.get(1)?;
            Ok(LabelSubject {
                id: AssetId(row.get(0)?),
                uuid: uuid_of(1, &uuid, AssetUuid::from_slice)?,
                moment: row.get::<_, Option<i64>>(2)?.map(MomentId),
                thumbnail_ready: row.get::<_, i64>(3)? == medianest_core::ThumbState::Ready.code(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

impl Writer {
    /// Adds a label described by `phrases`.
    pub fn create_label(&mut self, name: &str, phrases: &[String]) -> Result<LabelId> {
        let (display, norm) = (tidy_tag(name), normalize_tag(name));
        if norm.is_empty() {
            return Err(CatalogError::Invalid("a label needs a name".into()));
        }
        let phrases = tidy_phrases(phrases)?;
        if self.label_by_name(name)?.is_some() {
            return Err(CatalogError::Invalid(format!(
                "there is already a label named “{display}”"
            )));
        }
        let now = now_ms();
        self.conn().execute(
            "INSERT INTO labels (name, norm, phrases, created_ms, updated_ms) VALUES (?, ?, ?, ?, ?)",
            params![display, norm, phrases, now, now],
        )?;
        Ok(LabelId(self.conn().last_insert_rowid()))
    }

    /// Renames a label and replaces its phrases.
    pub fn update_label(&mut self, id: LabelId, name: &str, phrases: &[String]) -> Result<()> {
        let (display, norm) = (tidy_tag(name), normalize_tag(name));
        if norm.is_empty() {
            return Err(CatalogError::Invalid("a label needs a name".into()));
        }
        let phrases = tidy_phrases(phrases)?;
        if self
            .label_by_name(name)?
            .is_some_and(|other| other.id != id)
        {
            return Err(CatalogError::Invalid(format!(
                "there is already a label named “{display}”"
            )));
        }
        let changed = self.conn().execute(
            "UPDATE labels SET name = ?, norm = ?, phrases = ?, updated_ms = ? WHERE id = ?",
            params![display, norm, phrases, now_ms(), id.get()],
        )?;
        if changed == 0 {
            return Err(CatalogError::NotFound("label"));
        }
        Ok(())
    }

    /// Deletes a label with its corrections. Pictures are not affected.
    pub fn delete_label(&mut self, id: LabelId) -> Result<()> {
        self.conn()
            .execute("DELETE FROM labels WHERE id = ?", [id.get()])?;
        Ok(())
    }

    /// Records that a picture shows a label (`Some(true)`), does not
    /// (`Some(false)`), or forgets the correction (`None`).
    /// Records that a picture shows a label (`Some(true)`), does not
    /// (`Some(false)`), or forgets the correction (`None`). A correction
    /// decides the picture's label at once; a forgotten one leaves it to the
    /// next time labels are found.
    pub fn set_label_example(
        &mut self,
        label: LabelId,
        asset: AssetId,
        shows: Option<bool>,
    ) -> Result<()> {
        let transaction = self.tx()?;
        match shows {
            Some(shows) => transaction.execute(
                "INSERT INTO label_examples (label_id, asset_id, shows, added_ms) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT (label_id, asset_id) DO UPDATE SET shows = ?3, added_ms = ?4",
                params![label.get(), asset.get(), shows, now_ms()],
            )?,
            None => transaction.execute(
                "DELETE FROM label_examples WHERE label_id = ? AND asset_id = ?",
                params![label.get(), asset.get()],
            )?,
        };
        apply_corrections(&transaction, Some(label))?;
        transaction.commit()?;
        Ok(())
    }

    /// Replaces the labels pictures were found to have: of one label, or of
    /// every label when `label` is `None`. Rows are `(picture, label,
    /// probability)`; the user's corrections are applied over them.
    pub fn replace_asset_labels(
        &mut self,
        label: Option<LabelId>,
        rows: &[(AssetId, LabelId, f32)],
    ) -> Result<()> {
        let transaction = self.tx()?;
        match label {
            Some(label) => {
                transaction.execute("DELETE FROM asset_labels WHERE label_id = ?", [label.get()])?
            }
            None => transaction.execute("DELETE FROM asset_labels", [])?,
        };
        {
            let mut statement = transaction.prepare_cached(
                "INSERT INTO asset_labels (asset_id, label_id, score) VALUES (?, ?, ?) \
                 ON CONFLICT (asset_id, label_id) DO UPDATE SET score = excluded.score",
            )?;
            for (asset, row_label, score) in rows {
                if label.is_none_or(|label| label == *row_label) {
                    statement.execute(params![asset.get(), row_label.get(), f64::from(*score)])?;
                }
            }
        }
        apply_corrections(&transaction, label)?;
        transaction.commit()?;
        Ok(())
    }
}

/// Makes the labels pictures have agree with the user's corrections, of one
/// label or of every label: confirmed pictures have it for certain, rejected
/// ones do not have it.
fn apply_corrections(conn: &rusqlite::Connection, label: Option<LabelId>) -> Result<()> {
    let only = label.map(LabelId::get);
    conn.execute(
        "INSERT INTO asset_labels (asset_id, label_id, score) \
         SELECT asset_id, label_id, 1.0 FROM label_examples \
         WHERE shows = 1 AND (?1 IS NULL OR label_id = ?1) \
         ON CONFLICT (asset_id, label_id) DO UPDATE SET score = 1.0",
        [only],
    )?;
    conn.execute(
        "DELETE FROM asset_labels WHERE (?1 IS NULL OR label_id = ?1) AND EXISTS ( \
             SELECT 1 FROM label_examples le WHERE le.label_id = asset_labels.label_id \
             AND le.asset_id = asset_labels.asset_id AND le.shows = 0)",
        [only],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_are_tidied_into_lines() {
        let tidy =
            tidy_phrases(&["  a photo   of a dog ".into(), "a puppy\n\n".into()]).expect("tidy");
        assert_eq!(tidy, "a photo of a dog\na puppy");
        assert_eq!(phrases_of(&tidy), vec!["a photo of a dog", "a puppy"]);
        assert!(tidy_phrases(&[" ".into()]).is_err());
    }
}
