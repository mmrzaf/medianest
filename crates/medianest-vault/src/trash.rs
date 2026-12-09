//! Moving assets to the system trash and back.
//!
//! MediaNest never deletes a photo outright. "Move to Trash" sends the files
//! to the desktop's trash (the same one the file manager uses), so they can
//! be restored from MediaNest or from the file manager until the trash is
//! emptied.

use std::path::{Path, PathBuf};

use medianest_core::{AssetId, AssetUuid, PathBytes, SourceKind};

use crate::{Result, Vault, VaultError};

/// What to do with files in linked folders when their asset is trashed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LinkedPolicy {
    /// Move the file to the system trash too.
    MoveToTrash,
    /// Leave the file alone and stop showing it in MediaNest.
    RemoveFromLibrary,
}

/// What a trash or restore request did.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct TrashReport {
    pub trashed: u32,
    pub restored: u32,
    /// Assets removed from the library without touching their files.
    pub forgotten: Vec<AssetUuid>,
    /// Files that could not be handled, with the reason.
    pub failed: Vec<(String, String)>,
}

/// Whether `item` is the file that was at `original`.
///
/// Windows names a trashed file as Explorer shows it, which leaves the
/// extension out while Explorer hides known ones (its default); the file's
/// own place in the recycle bin keeps the extension.
fn was_at(item: &trash::TrashItem, original: &Path) -> bool {
    if Some(item.original_parent.as_path()) != original.parent() {
        return false;
    }
    let name = Some(item.name.as_os_str());
    name == original.file_name()
        || (cfg!(windows)
            && original.extension().is_some()
            && name == original.file_stem()
            && Path::new(&item.id).extension() == original.extension())
}

/// The newest trashed file that was at `original`, named as it was there:
/// restoring puts a file back under the item's name, which on Windows may
/// lack the extension (see [`was_at`]).
fn find_trashed(original: &Path) -> Option<trash::TrashItem> {
    let items = trash::os_limited::list().ok()?;
    let mut item = items
        .into_iter()
        .filter(|item| was_at(item, original))
        .max_by_key(|item| item.time_deleted)?;
    item.name = original.file_name()?.to_owned();
    Some(item)
}

impl Vault<'_> {
    /// Moves assets to the trash. Linked files follow `linked`.
    pub fn trash_assets(&self, assets: &[AssetId], linked: LinkedPolicy) -> Result<TrashReport> {
        let mut report = TrashReport::default();
        for &asset in assets {
            let files = self.writer().files_of(asset)?;
            let mut trashed_any = false;
            for location in files {
                if location.file.trash_path.is_some() {
                    continue;
                }
                let path = location.path();
                let remove_only = location.source_kind == SourceKind::Linked
                    && linked == LinkedPolicy::RemoveFromLibrary;
                if remove_only {
                    let (source, relpath, file) = (
                        location.file.source_id,
                        location.file.relpath.clone(),
                        location.file.id,
                    );
                    let forgotten = self.write(|writer| {
                        writer.exclude(source, &relpath)?;
                        writer.remove_file(file)
                    })?;
                    if let Some(uuid) = forgotten {
                        report.forgotten.push(uuid);
                    }
                    continue;
                }
                if !path.exists() {
                    continue;
                }
                match trash::delete(&path) {
                    Ok(()) => {
                        let original = PathBytes::from_path(&path);
                        let file = location.file.id;
                        self.write(|writer| writer.set_trash_path(file, Some(&original)))?;
                        trashed_any = true;
                    }
                    Err(error) => report
                        .failed
                        .push((path.display().to_string(), error.to_string())),
                }
            }
            let still_exists = self.writer().try_asset(asset)?.is_some();
            let all_trashed = still_exists
                && self
                    .writer()
                    .files_of(asset)?
                    .iter()
                    .all(|f| f.file.trash_path.is_some());
            if still_exists && (trashed_any || all_trashed) {
                self.write(|writer| writer.set_trashed(&[asset], true))?;
                report.trashed += 1;
            }
        }
        Ok(report)
    }

    /// Brings assets back from the trash, restoring their files.
    pub fn restore_assets(&self, assets: &[AssetId]) -> Result<TrashReport> {
        let mut report = TrashReport::default();
        for &asset in assets {
            let trashed = self.writer().trash_paths(asset)?;
            let mut all_restored = true;
            for (file, original) in trashed {
                let original_path: PathBuf = original.to_path_buf();
                if original_path.exists() {
                    // Something already sits at the original path; do not replace it.
                    if let Some(item) = find_trashed(&original_path) {
                        report.failed.push((
                            original.display(),
                            format!(
                                "a different file now uses this name; “{}” is still in the trash",
                                item.name.to_string_lossy()
                            ),
                        ));
                        all_restored = false;
                        continue;
                    }
                    self.write(|writer| writer.set_trash_path(file, None))?;
                    continue;
                }
                match find_trashed(&original_path) {
                    Some(item) => match trash::os_limited::restore_all([item]) {
                        Ok(()) => self.write(|writer| writer.set_trash_path(file, None))?,
                        Err(error) => {
                            report.failed.push((original.display(), error.to_string()));
                            all_restored = false;
                        }
                    },
                    None => {
                        report
                            .failed
                            .push((original.display(), "no longer in the trash".into()));
                        all_restored = false;
                    }
                }
            }
            if all_restored {
                self.write(|writer| writer.set_trashed(&[asset], false))?;
                report.restored += 1;
            }
        }
        Ok(report)
    }

    /// Forgets trashed assets whose files are no longer in the system trash
    /// (the user emptied it). Returns their uuids for cache cleanup.
    pub fn purge_emptied_trash(&self) -> Result<Vec<AssetUuid>> {
        let trashed = self.writer().trashed_before(i64::MAX)?;
        if trashed.is_empty() {
            return Ok(Vec::new());
        }
        let items =
            trash::os_limited::list().map_err(|error| VaultError::Trash(error.to_string()))?;
        let mut forgotten = Vec::new();
        for asset in trashed {
            let paths = self.writer().trash_paths(asset)?;
            let gone = !paths.is_empty()
                && paths.iter().all(|(_, original)| {
                    let path = original.to_path_buf();
                    !path.exists() && !items.iter().any(|item| was_at(item, &path))
                });
            if gone {
                forgotten.push(self.write(|writer| writer.forget_asset(asset))?);
            }
        }
        Ok(forgotten)
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use super::was_at;

    fn item(id: &str, name: &str, parent: &str) -> trash::TrashItem {
        trash::TrashItem {
            id: OsString::from(id),
            name: OsString::from(name),
            original_parent: PathBuf::from(parent),
            time_deleted: 0,
        }
    }

    #[test]
    fn a_trashed_file_is_found_by_where_it_was() {
        let original = Path::new("/library/Media/2024/IMG_1.jpg");
        assert!(was_at(
            &item("/trash/files/IMG_1.jpg", "IMG_1.jpg", "/library/Media/2024"),
            original
        ));
        assert!(!was_at(
            &item("/trash/files/IMG_1.jpg", "IMG_1.jpg", "/library/Media/2023"),
            original
        ));
        assert!(!was_at(
            &item("/trash/files/IMG_2.jpg", "IMG_2.jpg", "/library/Media/2024"),
            original
        ));
    }

    #[test]
    fn a_name_shown_without_its_extension_matches_only_on_windows() {
        let original = Path::new("/library/Media/2024/IMG_1.jpg");
        let hidden = item("/bin/$RX1.jpg", "IMG_1", "/library/Media/2024");
        assert_eq!(was_at(&hidden, original), cfg!(windows));
        let other_kind = item("/bin/$RX1.png", "IMG_1", "/library/Media/2024");
        assert!(!was_at(&other_kind, original));
    }
}
