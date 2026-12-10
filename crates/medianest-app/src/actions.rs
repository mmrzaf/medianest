//! Changes to photos that several screens offer, and how each is undone.
//!
//! Every change goes through [`apply`], so each is reported the same way:
//! a short note of what happened, with Undo where undoing makes sense.

use medianest_service::Library;
use medianest_service::core::{AssetId, CaptureTime, TagId};
use medianest_service::vault::LinkedPolicy;

use crate::format::count;

/// A change to some photos and videos.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Favorite(Vec<AssetId>, bool),
    Rating(Vec<AssetId>, u8),
    /// Clockwise, in degrees.
    Rotate(Vec<AssetId>, i32),
    Hidden(Vec<AssetId>, bool),
    Trash(Vec<AssetId>, LinkedPolicy),
    Restore(Vec<AssetId>),
    /// Removes trashed items from the library for good.
    Forget(Vec<AssetId>),
    AddTag(Vec<AssetId>, String),
    /// Takes a tag off photos; a tag MediaNest looks for learns from it.
    RemoveTag(Vec<AssetId>, TagId),
    /// Puts a tag back on photos it was taken off.
    ConfirmTag(Vec<AssetId>, TagId),
    /// A caption, or none to clear it.
    Caption(AssetId, Option<String>),
    SetDate(Vec<AssetId>, CaptureTime),
    /// Moves capture dates by milliseconds, for a camera clock that was off.
    ShiftDates(Vec<AssetId>, i64),
    /// Goes back to the dates read from the files.
    ResetDates(Vec<AssetId>),
}

/// What a change did, to tell the reader and to undo it.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub note: Option<String>,
    pub undo: Option<Change>,
    /// Problems with some of the items, as (name, reason).
    pub failed: Vec<(String, String)>,
}

impl Outcome {
    fn quiet() -> Self {
        Self {
            note: None,
            undo: None,
            failed: Vec::new(),
        }
    }

    fn noted(note: String, undo: Option<Change>) -> Self {
        Self {
            note: Some(note),
            undo,
            failed: Vec::new(),
        }
    }
}

fn items(ids: &[AssetId]) -> String {
    count(ids.len() as u64, "item", "items")
}

/// Makes the change. Blocking: run it off the interface thread.
pub fn apply(library: &Library, change: Change) -> Result<Outcome, String> {
    let text = |error: medianest_service::Error| error.to_string();
    match change {
        Change::Favorite(ids, favorite) => {
            library.set_favorite(&ids, favorite).map_err(text)?;
            if ids.len() < 2 {
                return Ok(Outcome::quiet());
            }
            let note = if favorite {
                format!("{} added to Favorites", items(&ids))
            } else {
                format!("{} removed from Favorites", items(&ids))
            };
            Ok(Outcome::noted(note, Some(Change::Favorite(ids, !favorite))))
        }
        Change::Rating(ids, rating) => {
            library.set_rating(&ids, rating).map_err(text)?;
            Ok(Outcome::quiet())
        }
        Change::Rotate(ids, degrees) => {
            library.rotate(&ids, degrees).map_err(text)?;
            if ids.len() < 2 {
                return Ok(Outcome::quiet());
            }
            let note = format!("{} rotated", items(&ids));
            Ok(Outcome::noted(note, Some(Change::Rotate(ids, -degrees))))
        }
        Change::Hidden(ids, hidden) => {
            library.set_hidden(&ids, hidden).map_err(text)?;
            let note = if hidden {
                format!(
                    "{} hidden. Search for “is:hidden” to see hidden items.",
                    items(&ids)
                )
            } else {
                format!("{} shown again", items(&ids))
            };
            Ok(Outcome::noted(note, Some(Change::Hidden(ids, !hidden))))
        }
        Change::Trash(ids, policy) => {
            let report = library.trash(&ids, policy).map_err(text)?;
            let mut outcome = if report.trashed > 0 {
                Outcome::noted(
                    format!(
                        "{} moved to the trash",
                        count(u64::from(report.trashed), "item", "items")
                    ),
                    Some(Change::Restore(ids)),
                )
            } else if report.forgotten.is_empty() {
                Outcome::quiet()
            } else {
                Outcome::noted(
                    format!(
                        "{} removed from the library",
                        count(report.forgotten.len() as u64, "item", "items")
                    ),
                    None,
                )
            };
            outcome.failed = report.failed;
            Ok(outcome)
        }
        Change::Restore(ids) => {
            let report = library.restore(&ids).map_err(text)?;
            let mut outcome = if report.restored > 0 {
                Outcome::noted(
                    format!(
                        "{} restored",
                        count(u64::from(report.restored), "item", "items")
                    ),
                    None,
                )
            } else {
                Outcome::quiet()
            };
            outcome.failed = report.failed;
            Ok(outcome)
        }
        Change::Forget(ids) => {
            let removed = library.forget_trashed(&ids).map_err(text)?;
            Ok(Outcome::noted(
                format!("{} removed", count(removed as u64, "item", "items")),
                None,
            ))
        }
        Change::AddTag(ids, name) => {
            let tag = library.add_tag(&ids, &name).map_err(text)?;
            // An existing tag keeps its own spelling, whatever was typed.
            let name = library
                .read(|db| db.tags_in(&ids))
                .map_err(text)?
                .into_iter()
                .find(|existing| existing.id == tag)
                .map_or(name, |existing| existing.name);
            Ok(Outcome::noted(
                format!("Tagged {} “{name}”", items(&ids)),
                Some(Change::RemoveTag(ids, tag)),
            ))
        }
        Change::RemoveTag(ids, tag) => {
            library.correct_tag(&ids, tag, false).map_err(text)?;
            Ok(Outcome::noted(
                format!("Tag removed from {}", items(&ids)),
                Some(Change::ConfirmTag(ids, tag)),
            ))
        }
        Change::ConfirmTag(ids, tag) => {
            library.correct_tag(&ids, tag, true).map_err(text)?;
            Ok(Outcome::quiet())
        }
        Change::Caption(id, caption) => {
            library.set_caption(id, caption.as_deref()).map_err(text)?;
            Ok(Outcome::quiet())
        }
        Change::SetDate(ids, time) => {
            library.set_taken(&ids, time).map_err(text)?;
            Ok(Outcome::noted(
                if ids.len() == 1 {
                    "Date changed".to_owned()
                } else {
                    format!("Date of {} changed", items(&ids))
                },
                None,
            ))
        }
        Change::ShiftDates(ids, shift) => {
            library.shift_taken(&ids, shift).map_err(text)?;
            Ok(Outcome::noted(
                format!("{} shifted", count(ids.len() as u64, "date", "dates")),
                Some(Change::ShiftDates(ids, -shift)),
            ))
        }
        Change::ResetDates(ids) => {
            library.reset_taken(&ids).map_err(text)?;
            Ok(Outcome::noted(
                "Dates set back to the files’ own".to_owned(),
                None,
            ))
        }
    }
}

/// What failed, for an error message.
#[must_use]
pub fn what_failed(change: &Change) -> &'static str {
    match change {
        Change::Favorite(..) => "Could not change favorites",
        Change::Rating(..) => "Could not change the rating",
        Change::Rotate(..) => "Could not rotate",
        Change::Hidden(..) => "Could not change visibility",
        Change::Trash(..) => "Could not move to the trash",
        Change::Restore(..) => "Could not restore",
        Change::Forget(..) => "Could not remove",
        Change::AddTag(..) => "Could not add the tag",
        Change::RemoveTag(..) | Change::ConfirmTag(..) => "Could not change the tag",
        Change::Caption(..) => "Could not save the caption",
        Change::SetDate(..) | Change::ShiftDates(..) | Change::ResetDates(..) => {
            "Could not change the date"
        }
    }
}
