//! Verified, journaled copies into the managed folder.

use std::ffi::OsStr;
use std::path::Path;

use medianest_catalog::{FileLocation, NewFile, Operation, ReviewSubject};
use medianest_core::{
    AssetId, AssetMetadata, FileId, FileStatus, OperationKind, OperationState, OperationUuid,
    PathBytes, ReviewKind, SourceKind,
};

use crate::control::Control;
use crate::faults::{Checkpoint, hit};
use crate::fsops::{
    SPACE_RESERVE, copy_hashed, create_dir_all_durable, create_new, hash_file, open_regular,
    sync_dir,
};
use crate::naming::{managed_relpath, with_hash_suffix};
use crate::platform::{self, rename_no_replace};
use crate::removal::CopyCheck;
use crate::{Result, Vault, VaultError};

/// What happens to originals after a managed import.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ImportMode {
    /// Originals stay where they are.
    Copy,
    /// Each original is removed as soon as its library copy is verified, so
    /// both copies never take up space for longer than one file. An original
    /// that cannot be removed safely is kept and left for the user to decide.
    Move,
}

/// Result of importing one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportOutcome {
    /// A new verified copy now lives in the library.
    Imported {
        asset: AssetId,
        file: FileId,
        relpath: PathBytes,
        new_asset: bool,
        /// For moves: the operation whose original could not be removed and
        /// waits for the user to decide.
        awaiting_removal: Option<OperationUuid>,
    },
    /// Identical content is already in the managed folder; nothing was copied.
    AlreadyInLibrary {
        asset: AssetId,
        awaiting_removal: Option<OperationUuid>,
    },
}

pub(crate) fn temp_name(operation: OperationUuid) -> String {
    format!(".medianest-{}.part", operation.simple())
}

impl Vault<'_> {
    pub(crate) fn save(&self, operation: &Operation) -> Result<()> {
        self.write(|writer| writer.save_operation(operation))
    }

    pub(crate) fn fail(
        &self,
        operation: &mut Operation,
        state: OperationState,
        error: &VaultError,
    ) {
        operation.state = state;
        operation.error = Some(error.to_string());
        if let Err(save_error) = self.save(operation) {
            tracing::error!(operation = %operation.uuid, error = %save_error, "could not record failed operation");
        }
    }

    /// Removes a temporary copy. One left behind is harmless: recovery and
    /// the next import of its file both clean it up.
    fn remove_temp(&self, path: &Path) {
        match platform::remove_file(path) {
            Ok(()) => {
                if let Some(Err(error)) = path.parent().map(sync_dir) {
                    tracing::warn!(%error, "could not flush the removal of a temporary copy");
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "could not remove a temporary copy");
            }
        }
    }

    /// A present managed copy of `asset`, if any.
    pub(crate) fn managed_copy(&self, asset: AssetId) -> Result<Option<FileLocation>> {
        let files = self.writer().files_of(asset)?;
        Ok(files.into_iter().find(|location| {
            location.source_kind == SourceKind::Managed
                && matches!(
                    location.file.status,
                    FileStatus::Verified | FileStatus::Unverified
                )
                && location.file.trash_path.is_none()
        }))
    }

    /// Fails before anything is written when `size` bytes and the reserve do
    /// not fit, so a full disk stops an import instead of failing every file.
    fn ensure_space(&self, size: u64) -> Result<()> {
        let media = self.layout.media();
        let available = platform::available_space(&media)
            .map_err(VaultError::io("could not measure free space on", &media))?;
        if available < size.saturating_add(SPACE_RESERVE) {
            return Err(VaultError::NoSpace(media));
        }
        Ok(())
    }

    /// Brings one file into the managed folder.
    ///
    /// A copy is written next to its destination under a temporary name,
    /// synced, re-read and compared with the original's hash, then installed
    /// with a rename that never replaces an existing file. The original is
    /// only read. For [`ImportMode::Move`] it is then removed, after checks
    /// that it is still the file that was copied.
    ///
    /// A move of a file on the library's own filesystem renames it instead
    /// (see `rename.rs`): nothing is copied, so no extra space is needed.
    pub fn import_file(
        &self,
        source: &Path,
        metadata: &AssetMetadata,
        mode: ImportMode,
        batch: Option<&str>,
        control: &Control,
    ) -> Result<ImportOutcome> {
        control.checkpoint()?;
        let (mut source_file, source_metadata) = open_regular(source)?;
        let source =
            dunce::canonicalize(source).map_err(VaultError::io("could not resolve", source))?;
        if self.layout.contains(&source) {
            return Err(VaultError::InsideLibrary(source));
        }
        let stamp = platform::stamp_of(&source_file)
            .map_err(VaultError::io("could not inspect", &source))?;
        let file_name = source.file_name().unwrap_or_else(|| OsStr::new("unnamed"));
        let relpath = managed_relpath(metadata, file_name);
        let renamable = mode == ImportMode::Move && self.can_rename(&source_file, &stamp);
        let kind = match mode {
            ImportMode::Copy => OperationKind::CopyIn,
            ImportMode::Move if renamable => OperationKind::RenameIn,
            ImportMode::Move => OperationKind::MoveIn,
        };
        let mut operation = Operation::planned(
            kind,
            PathBytes::from_path(&source),
            stamp,
            relpath.clone(),
            batch.map(str::to_owned),
        );
        // The temporary copy's name is fixed by the operation, so it is
        // journaled with the plan and recovery knows what to clean up.
        let destination = self.layout.media().join(relpath.as_path());
        let folder = destination
            .parent()
            .map_or_else(|| self.layout.media(), Path::to_path_buf);
        let temp = folder.join(temp_name(operation.uuid));
        if !renamable {
            operation.temp_path = Some(PathBytes::from_path(&temp));
        }
        self.save(&operation)?;
        hit(self.faults, Checkpoint::AfterPlan)?;

        if renamable {
            if let Some(outcome) =
                self.rename_in(&mut operation, &mut source_file, metadata, control)?
            {
                return Ok(outcome);
            }
            // Not the same filesystem after all: copy, then remove the original.
            operation.kind = OperationKind::MoveIn;
            operation.hash = None;
            operation.state = OperationState::Planned;
            operation.temp_path = Some(PathBytes::from_path(&temp));
            self.save(&operation)?;
            source_file = open_regular(&source)?.0;
        }
        if let Err(error) = self.ensure_space(source_metadata.len()) {
            self.fail(&mut operation, OperationState::Failed, &error);
            return Err(error);
        }

        if let Err(error) = create_dir_all_durable(&folder) {
            self.fail(&mut operation, OperationState::Failed, &error);
            return Err(error);
        }
        let mut temp_file = match create_new(&temp) {
            Ok(file) => file,
            Err(error) => {
                self.fail(&mut operation, OperationState::Failed, &error);
                return Err(error);
            }
        };
        hit(self.faults, Checkpoint::AfterTempCreated)?;

        let copied = copy_hashed(&mut source_file, &mut temp_file, control, &temp);
        drop(temp_file);
        let (hash, size) = match copied {
            Ok(result) => result,
            Err(error) => {
                self.remove_temp(&temp);
                let state = if matches!(error, VaultError::Cancelled) {
                    OperationState::Cancelled
                } else {
                    OperationState::Failed
                };
                self.fail(&mut operation, state, &error);
                return Err(error);
            }
        };
        hit(self.faults, Checkpoint::AfterCopy)?;

        // The original must still be the same, untouched file.
        let unchanged = platform::stamp(&source)
            .is_ok_and(|after| stamp.same_file_unchanged(&after) && after.size == size);
        if !unchanged {
            self.remove_temp(&temp);
            let error = VaultError::SourceChanged(source.clone());
            self.fail(&mut operation, OperationState::Failed, &error);
            return Err(error);
        }
        // Read the copy back from disk and compare.
        let verified = hash_file(&temp, &Control::new())
            .is_ok_and(|(check, length)| check == hash && length == size);
        if !verified {
            self.remove_temp(&temp);
            let error = VaultError::VerificationFailed(source.clone());
            self.fail(&mut operation, OperationState::Failed, &error);
            return Err(error);
        }
        operation.hash = Some(hash);
        operation.state = OperationState::Verified;
        self.save(&operation)?;
        hit(self.faults, Checkpoint::AfterVerified)?;

        self.finish_from_verified(&mut operation, metadata, control)
    }

    /// Continues an operation whose temporary copy is verified: deduplicate,
    /// install, catalog and finish. Shared by imports and crash recovery.
    pub(crate) fn finish_from_verified(
        &self,
        operation: &mut Operation,
        metadata: &AssetMetadata,
        control: &Control,
    ) -> Result<ImportOutcome> {
        let hash = operation.hash.ok_or(VaultError::InvalidState)?;
        let temp = operation
            .temp_path
            .as_ref()
            .map(PathBytes::to_path_buf)
            .ok_or(VaultError::InvalidState)?;
        let relpath = operation
            .dest_relpath
            .clone()
            .ok_or(VaultError::InvalidState)?;

        // A catalog record is a claim, not proof: the content counts as already
        // in the library only while a copy of it is really there.
        let existing = self.writer().asset_by_hash(&hash)?;
        if let Some(existing) = existing
            && self.intact_copy(existing, &hash)?.is_some()
        {
            self.remove_temp(&temp);
            operation.asset_id = Some(existing);
            return self.finish(
                operation,
                ImportOutcome::AlreadyInLibrary {
                    asset: existing,
                    awaiting_removal: None,
                },
                control,
            );
        }

        let installed = self.install(&temp, &relpath, &hash)?;
        operation.dest_relpath = Some(installed);
        hit(self.faults, Checkpoint::AfterInstall)?;

        self.catalog_installed(operation, metadata, control)
    }

    /// Whether the library really holds the content `hash`: a managed copy of
    /// it is on disk and intact. A catalog record alone does not count.
    pub fn holds_content(&self, hash: &[u8; 32]) -> Result<bool> {
        // The catalog lock is released before the copy is looked at.
        let asset = self.writer().asset_by_hash(hash)?;
        match asset {
            Some(asset) => Ok(self.intact_copy(asset, hash)?.is_some()),
            None => Ok(false),
        }
    }

    /// A managed copy of `asset` that holds `hash` right now.
    ///
    /// Records are checked against the disk: a file taken away by another
    /// program becomes Missing and one whose bytes differ becomes Changed, so
    /// that neither counts as the library holding the content. A copy whose
    /// stamp matches its verified record is trusted without being read again,
    /// which keeps re-importing a card cheap. A copy that cannot be read at
    /// all is an error: nothing is known, so nothing is decided.
    pub(crate) fn intact_copy(
        &self,
        asset: AssetId,
        hash: &[u8; 32],
    ) -> Result<Option<FileLocation>> {
        let copies: Vec<FileLocation> = self
            .writer()
            .files_of(asset)?
            .into_iter()
            .filter(|location| {
                location.source_kind == SourceKind::Managed
                    && matches!(
                        location.file.status,
                        FileStatus::Verified | FileStatus::Unverified
                    )
                    && location.file.trash_path.is_none()
            })
            .collect();
        for location in copies {
            if self.copy_holds(&location, hash)? {
                return Ok(Some(location));
            }
        }
        Ok(None)
    }

    fn copy_holds(&self, location: &FileLocation, hash: &[u8; 32]) -> Result<bool> {
        let path = location.path();
        let stamp = match platform::stamp(&path) {
            Ok(stamp) => stamp,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && location.source_path.as_path().is_dir() =>
            {
                self.write(|writer| writer.set_file_status(location.file.id, FileStatus::Missing))?;
                return Ok(false);
            }
            Err(error) => return Err(VaultError::io("could not inspect", &path)(error)),
        };
        let record = &location.file;
        if record.status == FileStatus::Verified
            && record.hash.as_ref() == Some(hash)
            && record.stamp.same_file_unchanged(&stamp)
        {
            return Ok(true);
        }
        let (found, _) = hash_file(&path, &Control::new())?;
        if found == *hash {
            self.write(|writer| writer.update_file_stamp(record.id, &stamp, FileStatus::Verified))?;
            return Ok(true);
        }
        self.write(|writer| writer.set_file_status(record.id, FileStatus::Changed))?;
        Ok(false)
    }

    /// Whether the catalog already records a different file at `relpath` of
    /// the managed folder, so that installing there would collide with it.
    pub(crate) fn name_claimed(&self, relpath: &PathBytes, hash: &[u8; 32]) -> Result<bool> {
        let managed = self.writer().managed_source()?.id;
        Ok(self
            .writer()
            .file_by_path(managed, relpath)?
            .is_some_and(|record| record.hash.as_ref() != Some(hash)))
    }

    /// Forgets the records of library files of `asset` that were found
    /// missing, now that `kept` holds the content again: the record would
    /// otherwise stay as a missing file nobody can find.
    fn forget_replaced_copies(&self, asset: AssetId, kept: FileId) -> Result<()> {
        let lost: Vec<FileId> = self
            .writer()
            .files_of(asset)?
            .into_iter()
            .filter(|location| {
                location.source_kind == SourceKind::Managed
                    && location.file.status == FileStatus::Missing
                    && location.file.id != kept
            })
            .map(|location| location.file.id)
            .collect();
        for file in lost {
            self.write(|writer| writer.remove_file(file).map(drop))?;
        }
        Ok(())
    }

    /// Records an installed copy in the catalog, then finishes the operation.
    pub(crate) fn catalog_installed(
        &self,
        operation: &mut Operation,
        metadata: &AssetMetadata,
        control: &Control,
    ) -> Result<ImportOutcome> {
        let hash = operation.hash.ok_or(VaultError::InvalidState)?;
        let relpath = operation
            .dest_relpath
            .clone()
            .ok_or(VaultError::InvalidState)?;
        let destination = self.layout.media().join(relpath.as_path());
        let stamp = platform::stamp(&destination)
            .map_err(VaultError::io("could not inspect", &destination))?;
        let managed = self.writer().managed_source()?.id;
        let name = destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let existing_file = self.writer().file_by_path(managed, &relpath)?;
        // A copy or rename is finished by the same commit that catalogues it.
        operation.state = match operation.kind {
            OperationKind::CopyIn | OperationKind::RenameIn => OperationState::Completed,
            OperationKind::MoveIn => OperationState::Catalogued,
        };
        let (asset, file, new_asset) = match existing_file {
            // Recovery may find the copy already catalogued.
            Some(record) if record.hash.as_ref() == Some(&hash) => {
                // The bytes on disk are what the record says; its stamp is
                // refreshed in case the file was restored under it.
                operation.asset_id = Some(record.asset_id);
                operation.file_id = Some(record.id);
                self.save(operation)?;
                self.write(|writer| {
                    writer.update_file_stamp(record.id, &stamp, FileStatus::Verified)
                })?;
                (record.asset_id, record.id, false)
            }
            // Another photograph is recorded under this name. The file just
            // installed must not be filed as that photograph.
            Some(_) => return Err(VaultError::NameClaimed(relpath.to_path_buf())),
            None => {
                let added = self.write(|writer| {
                    writer.catalog_installed(
                        operation,
                        &NewFile {
                            source: managed,
                            relpath: &relpath,
                            stamp,
                            status: FileStatus::Verified,
                            hash: Some(hash),
                        },
                        &name,
                        metadata,
                    )
                })?;
                (added.asset, added.file, added.new_asset)
            }
        };
        operation.asset_id = Some(asset);
        operation.file_id = Some(file);
        if !new_asset {
            self.forget_replaced_copies(asset, file)?;
        }
        hit(self.faults, Checkpoint::AfterCatalogued)?;
        self.finish(
            operation,
            ImportOutcome::Imported {
                asset,
                file,
                relpath,
                new_asset,
                awaiting_removal: None,
            },
            control,
        )
    }

    /// Completes a copy, or completes a move by removing the original. When
    /// the original cannot be removed safely it is kept and a review is opened.
    pub(crate) fn finish(
        &self,
        operation: &mut Operation,
        outcome: ImportOutcome,
        control: &Control,
    ) -> Result<ImportOutcome> {
        match operation.kind {
            OperationKind::CopyIn | OperationKind::RenameIn => {
                if operation.state != OperationState::Completed {
                    // Duplicates and recovered operations were not completed
                    // by a catalog commit.
                    operation.state = OperationState::Completed;
                    self.save(operation)?;
                }
                Ok(outcome)
            }
            OperationKind::MoveIn => {
                operation.state = OperationState::AwaitingRemoval;
                let uuid = operation.uuid;
                match self.remove_original(operation, control, CopyCheck::Unchanged) {
                    Ok(()) => return Ok(outcome),
                    Err(error @ (VaultError::Cancelled | VaultError::Interrupted(_))) => {
                        return Err(error);
                    }
                    Err(error) => {
                        tracing::warn!(operation = %uuid, %error, "original kept after a move");
                        // The attempt records what it did to the original. One
                        // that needs a person has already opened its review;
                        // any other simply waits for approval.
                        if operation.state != OperationState::NeedsReview {
                            operation.state = OperationState::AwaitingRemoval;
                            operation.error.get_or_insert_with(|| error.to_string());
                            self.save(operation)?;
                            self.open_removal_review(operation)?;
                        }
                    }
                }
                Ok(match outcome {
                    ImportOutcome::Imported {
                        asset,
                        file,
                        relpath,
                        new_asset,
                        ..
                    } => ImportOutcome::Imported {
                        asset,
                        file,
                        relpath,
                        new_asset,
                        awaiting_removal: Some(uuid),
                    },
                    ImportOutcome::AlreadyInLibrary { asset, .. } => {
                        ImportOutcome::AlreadyInLibrary {
                            asset,
                            awaiting_removal: Some(uuid),
                        }
                    }
                })
            }
        }
    }

    /// Asks the user what to do with an original that was not removed.
    pub(crate) fn open_removal_review(&self, operation: &Operation) -> Result<()> {
        let uuid = operation.uuid;
        let source = operation.source_path.clone();
        let detail = serde_json::json!({
            "source": source.as_ref().map(PathBytes::display),
            "copy": operation.dest_relpath.as_ref().map(PathBytes::display),
            "size": operation.source_stamp.map(|stamp| stamp.size),
            "reason": operation.error,
        });
        self.write(|writer| {
            writer.open_review(
                ReviewKind::PendingRemoval,
                ReviewSubject::Operation(uuid, source.as_ref()),
                &detail,
            )
        })?;
        Ok(())
    }

    /// Moves a verified temporary copy to its final name without replacing
    /// anything. If a different file holds the name, a hash suffix is added.
    /// If an identical file is already there, it is reused.
    fn install(&self, temp: &Path, relpath: &PathBytes, hash: &[u8; 32]) -> Result<PathBytes> {
        let candidates = [relpath.clone(), with_hash_suffix(relpath, hash)];
        for candidate in candidates {
            if self.name_claimed(&candidate, hash)? {
                continue;
            }
            let destination = self.layout.media().join(candidate.as_path());
            match rename_no_replace(temp, &destination) {
                Ok(()) => {
                    if let Some(parent) = destination.parent() {
                        sync_dir(parent)?;
                    }
                    return Ok(candidate);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let same = hash_file(&destination, &Control::new())
                        .is_ok_and(|(existing, _)| existing == *hash);
                    if same {
                        self.remove_temp(temp);
                        return Ok(candidate);
                    }
                }
                Err(error) => {
                    return Err(VaultError::Io {
                        action: "could not install",
                        path: destination,
                        source: error,
                    });
                }
            }
        }
        Err(VaultError::Io {
            action: "could not find a free name for",
            path: self.layout.media().join(relpath.as_path()),
            source: std::io::Error::from(std::io::ErrorKind::AlreadyExists),
        })
    }
}
