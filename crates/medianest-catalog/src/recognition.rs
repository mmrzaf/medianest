//! Recognized tags: what the recognition model finds in pictures, and the
//! user's corrections.
//!
//! A tag with phrases is looked for in every picture. What it finds is stored
//! as `asset_tags` rows with a score, next to the tags the user chose, which
//! have none. The user's corrections decide a picture's tag at once and teach
//! the model what the tag looks like.

use std::collections::{HashMap, HashSet};

use medianest_core::{AssetId, AssetUuid, MomentId, TagId, normalize_tag, now_ms, tidy_tag};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::convert::{u64_of, uuid_of};
use crate::db::Db;
use crate::writer::{Writer, fts_refresh, tag_by_user, untag_by_user};
use crate::{CatalogError, Result};

/// A moment is described by the tags at least this share of its pictures have.
const MOMENT_TAG_SHARE: u64 = 3;
/// A moment is described by at most this many tags.
const MOMENT_TAGS: usize = 3;

/// A picture the model can look at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subject {
    pub id: AssetId,
    pub uuid: AssetUuid,
    pub moment: Option<MomentId>,
    /// Its thumbnail exists, so it can be looked at.
    pub thumbnail_ready: bool,
}

/// A user's correction: this picture shows the tag (`shows`) or does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagExample {
    pub tag: TagId,
    pub asset: AssetId,
    pub shows: bool,
}

pub(crate) fn phrases_of(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The phrases as stored: one per line, words separated by single spaces, or
/// `None` when there is none.
fn tidy_phrases(phrases: &[String]) -> Option<String> {
    let lines: Vec<String> = phrases
        .iter()
        .flat_map(|phrase| phrase.lines())
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

impl Db {
    /// Every correction the user made.
    pub fn tag_examples(&self) -> Result<Vec<TagExample>> {
        let mut statement = self
            .conn
            .prepare("SELECT tag_id, asset_id, shows FROM tag_examples")?;
        let rows = statement.query_map([], |row| {
            Ok(TagExample {
                tag: TagId(row.get(0)?),
                asset: AssetId(row.get(1)?),
                shows: row.get::<_, i64>(2)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The tags that describe each moment: those at least a third of its
    /// pictures have, at most three, the most distinctive first. A tag is
    /// distinctive when many of the moment's pictures have it and few
    /// moments do (the share of pictures times the logarithm of how many
    /// moments there are per moment having the tag), so "beach" names a
    /// moment before "night" does.
    pub fn moment_tags(&self) -> Result<HashMap<MomentId, Vec<String>>> {
        let total: i64 = self
            .conn
            .query_row("SELECT count(*) FROM moments", [], |row| row.get(0))?;
        let mut statement = self.conn.prepare(
            "SELECT a.moment_id, t.name, count(*) AS n, m.item_count FROM asset_tags at \
             JOIN assets a ON a.id = at.asset_id JOIN moments m ON m.id = a.moment_id \
             JOIN tags t ON t.id = at.tag_id \
             GROUP BY a.moment_id, at.tag_id ORDER BY a.moment_id, t.norm",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                MomentId(row.get(0)?),
                row.get::<_, String>(1)?,
                u64_of(row.get(2)?),
                u64_of(row.get(3)?),
            ))
        })?;
        let mut described: Vec<(MomentId, String, f64)> = Vec::new();
        let mut moments_with: HashMap<String, u32> = HashMap::new();
        for row in rows {
            let (moment, name, count, items) = row?;
            if count * MOMENT_TAG_SHARE >= items {
                *moments_with.entry(name.clone()).or_default() += 1;
                #[allow(clippy::cast_precision_loss)]
                described.push((moment, name, count as f64 / items as f64));
            }
        }
        let mut scored: HashMap<MomentId, Vec<(f64, String)>> = HashMap::new();
        for (moment, name, share) in described {
            let rare = (total as f64 / f64::from(moments_with[&name])).ln();
            scored.entry(moment).or_default().push((share * rare, name));
        }
        Ok(scored
            .into_iter()
            .map(|(moment, mut tags)| {
                // Equal scores keep the order the rows came in: by name.
                tags.sort_by(|a, b| b.0.total_cmp(&a.0));
                let names = tags
                    .into_iter()
                    .take(MOMENT_TAGS)
                    .map(|(_, name)| name)
                    .collect();
                (moment, names)
            })
            .collect())
    }

    /// Pictures the model can look at: everything outside the trash except
    /// the video half of Live Photos.
    pub fn recognition_subjects(&self) -> Result<Vec<Subject>> {
        let mut statement = self.conn.prepare(
            "SELECT id, uuid, moment_id, thumb_state FROM assets \
             WHERE trashed_ms IS NULL AND live_component = 0 ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            let uuid: Vec<u8> = row.get(1)?;
            Ok(Subject {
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
    /// Adds a tag the model looks for, described by `phrases`. A tag of that
    /// name that already exists starts being looked for.
    pub fn create_recognized_tag(&mut self, name: &str, phrases: &[String]) -> Result<TagId> {
        let (display, norm) = (tidy_tag(name), normalize_tag(name));
        if norm.is_empty() {
            return Err(CatalogError::Invalid("a tag needs a name".into()));
        }
        let Some(phrases) = tidy_phrases(phrases) else {
            return Err(CatalogError::Invalid(
                "a recognized tag needs at least one phrase describing it".into(),
            ));
        };
        self.conn().execute(
            "INSERT INTO tags (name, norm, phrases, created_ms) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (norm) DO UPDATE SET phrases = ?3",
            params![display, norm, phrases, now_ms()],
        )?;
        let id = self
            .tag_by_name(name)?
            .ok_or(CatalogError::NotFound("tag"))?;
        Ok(id)
    }

    /// Replaces the phrases the model looks for a tag with. No phrases stop the
    /// looking and remove the tag from the pictures it was found in.
    pub fn set_tag_phrases(&mut self, tag: TagId, phrases: &[String]) -> Result<()> {
        let transaction = self.tx()?;
        let phrases = tidy_phrases(phrases);
        let changed = transaction.execute(
            "UPDATE tags SET phrases = ? WHERE id = ?",
            params![phrases, tag.get()],
        )?;
        if changed == 0 {
            return Err(CatalogError::NotFound("tag"));
        }
        if phrases.is_none() {
            let assets = recognized_assets(&transaction, Some(tag))?;
            transaction.execute(
                "DELETE FROM asset_tags WHERE tag_id = ? AND score IS NOT NULL",
                [tag.get()],
            )?;
            transaction.execute("DELETE FROM tag_examples WHERE tag_id = ?", [tag.get()])?;
            for asset in assets {
                fts_refresh(&transaction, asset)?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Records that a picture shows a tag (`Some(true)`), does not
    /// (`Some(false)`), or forgets the correction (`None`). A correction
    /// decides the picture's tag at once; a forgotten one leaves it to the
    /// next time pictures are looked at.
    pub fn set_tag_example(
        &mut self,
        tag: TagId,
        asset: AssetId,
        shows: Option<bool>,
    ) -> Result<()> {
        let transaction = self.tx()?;
        match shows {
            Some(true) => tag_by_user(&transaction, asset, tag)?,
            Some(false) => untag_by_user(&transaction, asset, tag)?,
            None => {
                transaction.execute(
                    "DELETE FROM tag_examples WHERE tag_id = ? AND asset_id = ?",
                    params![tag.get(), asset.get()],
                )?;
            }
        }
        fts_refresh(&transaction, asset)?;
        transaction.commit()?;
        Ok(())
    }

    /// Replaces the tags the model found: of one tag, or of every tag when
    /// `tag` is `None`. Rows are `(picture, tag, probability)`. Tags the user
    /// chose stay, and so do the user's rejections.
    pub fn replace_recognized(
        &mut self,
        tag: Option<TagId>,
        rows: &[(AssetId, TagId, f32)],
    ) -> Result<()> {
        let transaction = self.tx()?;
        let before = recognized_pairs(&transaction, tag)?;
        transaction.execute(
            "DELETE FROM asset_tags WHERE score IS NOT NULL AND (?1 IS NULL OR tag_id = ?1)",
            [tag.map(TagId::get)],
        )?;
        {
            let mut statement = transaction.prepare_cached(
                "INSERT INTO asset_tags (asset_id, tag_id, score) \
                 SELECT ?1, ?2, ?3 WHERE NOT EXISTS ( \
                     SELECT 1 FROM tag_examples WHERE asset_id = ?1 AND tag_id = ?2 AND shows = 0) \
                 ON CONFLICT (asset_id, tag_id) DO NOTHING",
            )?;
            for (asset, row_tag, score) in rows {
                if tag.is_none_or(|tag| tag == *row_tag) {
                    statement.execute(params![asset.get(), row_tag.get(), f64::from(*score)])?;
                }
            }
        }
        let after = recognized_pairs(&transaction, tag)?;
        let changed: HashSet<AssetId> = before
            .symmetric_difference(&after)
            .map(|(asset, _)| *asset)
            .collect();
        for asset in changed {
            fts_refresh(&transaction, asset)?;
        }
        transaction.commit()?;
        Ok(())
    }
}

/// The `(picture, tag)` pairs the model found, of one tag or of every tag.
fn recognized_pairs(
    connection: &rusqlite::Connection,
    tag: Option<TagId>,
) -> Result<HashSet<(AssetId, TagId)>> {
    let mut statement = connection.prepare_cached(
        "SELECT asset_id, tag_id FROM asset_tags WHERE score IS NOT NULL AND (?1 IS NULL OR tag_id = ?1)",
    )?;
    let rows = statement.query_map([tag.map(TagId::get)], |row| {
        Ok((AssetId(row.get(0)?), TagId(row.get(1)?)))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn recognized_assets(
    connection: &rusqlite::Connection,
    tag: Option<TagId>,
) -> Result<Vec<AssetId>> {
    Ok(recognized_pairs(connection, tag)?
        .into_iter()
        .map(|(asset, _)| asset)
        .collect())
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
        assert!(tidy_phrases(&[" ".into()]).is_none());
    }
}
