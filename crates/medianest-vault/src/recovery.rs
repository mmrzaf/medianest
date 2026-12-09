//! Finishing or undoing operations interrupted by a crash or power loss.
//!
//! Recovery only advances an operation when the bytes on disk prove the
//! journaled state. It removes the original of a move only after the same
//! checks as at import time. Running it twice has the same effect as running
//! it once.
//!
//! Where a rename cannot refuse to replace by itself, it first reserves the
//! new name with an empty file (see `platform::rename_no_replace`). An
//! interruption between the two steps leaves that empty file under a name the
//! operation was renaming into; recovery removes it before judging what is on
//! disk. Photos and videos are never empty, so it cannot be one of them.

use std::path::{Path, PathBuf};

use medianest_catalog::{Operation, ReviewSubject};
use medianest_core::{AssetMetadata, OperationKind, OperationState, PathBytes, ReviewKind};
use medianest_media::ProbeError;

use crate::control::Control;
use crate::fsops::{hash_file, sync_dir};
use crate::import::temp_name;
use crate::naming::with_hash_suffix;
use crate::platform;
use crate::{ImportOutcome, Result, Vault, VaultError};

/// What recovery did.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct RecoveryReport {
    /// Finished copies or removals.
    pub completed: u32,
    /// Interrupted before anything was installed; cleaned up, originals untouched.
    pub rolled_back: u32,
    /// Moves whose original could not be removed and wait for the user.
    pub awaiting_removal: u32,
    /// Situations recovery could not decide; listed in the review inbox.
    pub needs_review: u32,
}

impl RecoveryReport {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.completed + self.rolled_back + self.needs_review == 0
    }
}

type Probe<'p> = &'p dyn Fn(&Path) -> std::result::Result<AssetMetadata, ProbeError>;

impl Vault<'_> {
    /// Reconciles every unfinished operation with what is on disk.
    pub fn recover(&self, probe: Probe<'_>) -> Result<RecoveryReport> {
        let mut report = RecoveryReport::default();
        let operations = self.writer().unfinished_operations()?;
        for mut operation in operations {
            let uuid = operation.uuid;
            match self.recover_one(&mut operation, probe) {
                Ok(Outcome::Completed) => report.completed += 1,
                Ok(Outcome::RolledBack) => report.rolled_back += 1,
                Ok(Outcome::Awaiting) => report.awaiting_removal += 1,
                Ok(Outcome::Review) => report.needs_review += 1,
                Err(error) => {
                    tracing::error!(operation = %uuid, %error, "recovery could not decide");
                    self.escalate(&mut operation, &error.to_string())?;
                    report.needs_review += 1;
                }
            }
        }
        if !report.is_empty() {
            tracing::info!(?report, "recovered interrupted operations");
        }
        Ok(report)
    }

    fn temp_of(&self, operation: &Operation) -> Option<PathBuf> {
        let temp = operation.temp_path.as_ref()?.to_path_buf();
        // Only ever touch a temporary file MediaNest itself named, inside Media/.
        let expected = temp_name(operation.uuid);
        let valid = temp.starts_with(self.layout.media())
            && temp
                .file_name()
                .is_some_and(|name| name == expected.as_str());
        valid.then_some(temp)
    }

    fn destination_of(&self, operation: &Operation) -> Option<PathBuf> {
        let relpath = operation.dest_relpath.as_ref()?;
        Some(self.layout.media().join(relpath.as_path()))
    }

    fn metadata_for(
        &self,
        operation: &Operation,
        fallback: &Path,
        probe: Probe<'_>,
    ) -> AssetMetadata {
        operation
            .source_path
            .as_ref()
            .map(PathBytes::to_path_buf)
            .filter(|source| source.is_file())
            .and_then(|source| probe(&source).ok())
            .or_else(|| probe(fallback).ok())
            .unwrap_or_else(|| {
                let format =
                    medianest_media::detect(fallback).unwrap_or(medianest_core::Format::Jpeg);
                AssetMetadata::minimal(format)
            })
    }

    fn roll_back(&self, operation: &mut Operation, reason: &str) -> Result<Outcome> {
        if let Some(temp) = self.temp_of(operation) {
            match platform::remove_file(&temp) {
                Ok(()) => {
                    if let Some(parent) = temp.parent() {
                        sync_dir(parent)?;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(VaultError::io("could not remove", temp)(error)),
            }
        }
        operation.state = OperationState::Failed;
        operation.error = Some(reason.to_owned());
        self.write(|writer| writer.save_operation(operation))?;
        Ok(Outcome::RolledBack)
    }

    pub(crate) fn escalate(&self, operation: &mut Operation, reason: &str) -> Result<()> {
        operation.state = OperationState::NeedsReview;
        operation.error = Some(reason.to_owned());
        let uuid = operation.uuid;
        let source = operation.source_path.clone();
        let detail = serde_json::json!({
            "reason": reason,
            "source": source.as_ref().map(PathBytes::display),
            "copy": operation.dest_relpath.as_ref().map(PathBytes::display),
        });
        self.write(|writer| {
            writer.save_operation(operation)?;
            writer.open_review(
                ReviewKind::InterruptedOperation,
                ReviewSubject::Operation(uuid, source.as_ref()),
                &detail,
            )?;
            Ok(())
        })
    }

    fn from_outcome(outcome: &ImportOutcome) -> Outcome {
        match outcome {
            ImportOutcome::Imported {
                awaiting_removal: Some(_),
                ..
            }
            | ImportOutcome::AlreadyInLibrary {
                awaiting_removal: Some(_),
                ..
            } => Outcome::Awaiting,
            _ => Outcome::Completed,
        }
    }

    /// A rename move interrupted around the rename itself. What is on disk
    /// decides: the original untouched means nothing happened; the file at the
    /// destination with the journaled identity and hash means the rename
    /// completed, even if the journal never heard of it.
    fn recover_rename(&self, operation: &mut Operation, probe: Probe<'_>) -> Result<Outcome> {
        let hash = operation.hash;
        let stamp = operation.source_stamp.ok_or(VaultError::InvalidState)?;
        let source = operation
            .source_path
            .as_ref()
            .map(PathBytes::to_path_buf)
            .ok_or(VaultError::InvalidState)?;
        let (Some(hash), Some(destination)) = (hash, self.destination_of(operation)) else {
            // Interrupted before the content was hashed: nothing was moved.
            return self.roll_back(
                operation,
                "interrupted before the rename; the original is untouched",
            );
        };
        let stamp_at = |path: &Path| platform::stamp(path).ok();
        if stamp_at(&source).is_some_and(|original| stamp.same_file_unchanged(&original)) {
            self.clear_reservation(&destination)?;
        }
        if stamp_at(&destination).is_some_and(|placed| stamp.same_file_renamed(&placed)) {
            // Putting the original back was interrupted.
            self.clear_reservation(&source)?;
        }
        match (stamp_at(&source), stamp_at(&destination)) {
            (Some(original), None) if stamp.same_file_unchanged(&original) => self.roll_back(
                operation,
                "interrupted before the rename; the original is untouched",
            ),
            (None, Some(placed))
                if stamp.same_file_renamed(&placed) && self.has_content(&destination, &hash) =>
            {
                self.finish_rename(operation, &destination, probe)
            }
            _ => self.needs_review(
                operation,
                "the original and its library copy do not match what was journaled",
            ),
        }
    }

    /// Removes the empty file an interrupted rename reserved at `path`.
    fn clear_reservation(&self, path: &Path) -> Result<()> {
        if platform::clear_reservation(path).map_err(VaultError::io("could not remove", path))?
            && let Some(parent) = path.parent()
        {
            sync_dir(parent)?;
        }
        Ok(())
    }

    /// Where a copy of `operation` may have been installed: its planned name,
    /// or that name with a hash suffix when the plain name was taken.
    fn install_candidates(
        &self,
        operation: &Operation,
        hash: &[u8; 32],
    ) -> Vec<(PathBytes, PathBuf)> {
        operation
            .dest_relpath
            .iter()
            .flat_map(|relpath| [relpath.clone(), with_hash_suffix(relpath, hash)])
            .map(|relpath| {
                let path = self.layout.media().join(relpath.as_path());
                (relpath, path)
            })
            .collect()
    }

    fn has_content(&self, path: &Path, hash: &[u8; 32]) -> bool {
        hash_file(path, &Control::new()).is_ok_and(|(found, _)| found == *hash)
    }

    fn needs_review(&self, operation: &mut Operation, reason: &str) -> Result<Outcome> {
        self.escalate(operation, reason)?;
        Ok(Outcome::Review)
    }

    fn finish_rename(
        &self,
        operation: &mut Operation,
        destination: &Path,
        probe: Probe<'_>,
    ) -> Result<Outcome> {
        let metadata = self.metadata_for(operation, destination, probe);
        let outcome = self.catalog_installed(operation, &metadata, &Control::new())?;
        Ok(Self::from_outcome(&outcome))
    }

    fn recover_one(&self, operation: &mut Operation, probe: Probe<'_>) -> Result<Outcome> {
        if operation.kind == OperationKind::RenameIn
            && matches!(
                operation.state,
                OperationState::Planned | OperationState::Verified
            )
        {
            return self.recover_rename(operation, probe);
        }
        match operation.state {
            OperationState::Planned => self.roll_back(
                operation,
                "interrupted before the copy was complete; the original is untouched",
            ),
            OperationState::Verified => {
                let hash = operation.hash.ok_or(VaultError::InvalidState)?;
                if let Some(temp) = self.temp_of(operation).filter(|temp| temp.is_file()) {
                    let intact =
                        hash_file(&temp, &Control::new()).is_ok_and(|(found, _)| found == hash);
                    if !intact {
                        return self.roll_back(
                            operation,
                            "the interrupted copy was incomplete; the original is untouched",
                        );
                    }
                    for (_, candidate) in self.install_candidates(operation, &hash) {
                        self.clear_reservation(&candidate)?;
                    }
                    let metadata = self.metadata_for(operation, &temp, probe);
                    let outcome =
                        self.finish_from_verified(operation, &metadata, &Control::new())?;
                    return Ok(Self::from_outcome(&outcome));
                }
                // The rename may have happened just before the interruption,
                // under the planned name or, if that was taken, the suffixed one.
                let installed = self
                    .install_candidates(operation, &hash)
                    .into_iter()
                    .find(|(_, path)| path.is_file() && self.has_content(path, &hash));
                match installed {
                    Some((relpath, destination)) => {
                        operation.dest_relpath = Some(relpath);
                        let metadata = self.metadata_for(operation, &destination, probe);
                        let outcome =
                            self.catalog_installed(operation, &metadata, &Control::new())?;
                        Ok(Self::from_outcome(&outcome))
                    }
                    None => self.roll_back(
                        operation,
                        "the interrupted copy was not found; the original is untouched",
                    ),
                }
            }
            OperationState::Catalogued => {
                let asset = operation.asset_id.ok_or(VaultError::InvalidState)?;
                let file = operation.file_id.ok_or(VaultError::InvalidState)?;
                let relpath = operation
                    .dest_relpath
                    .clone()
                    .ok_or(VaultError::InvalidState)?;
                let outcome = self.finish(
                    operation,
                    ImportOutcome::Imported {
                        asset,
                        file,
                        relpath,
                        new_asset: false,
                        awaiting_removal: None,
                    },
                    &Control::new(),
                )?;
                Ok(Self::from_outcome(&outcome))
            }
            OperationState::AwaitingRemoval => {
                self.open_removal_review(operation)?;
                Ok(Outcome::Awaiting)
            }
            OperationState::Removing => {
                let aside = operation.aside_path.as_ref().map(PathBytes::to_path_buf);
                let source = operation.source_path.as_ref().map(PathBytes::to_path_buf);
                let original_in_place =
                    source
                        .as_ref()
                        .zip(operation.source_stamp)
                        .is_some_and(|(source, stamp)| {
                            platform::stamp(source).is_ok_and(|now| stamp.same_file_renamed(&now))
                        });
                if let Some(aside) = aside.as_ref().filter(|_| original_in_place) {
                    self.clear_reservation(aside)?;
                }
                match (aside.filter(|path| path.is_file()), source) {
                    (Some(aside), _) => {
                        self.remove_aside(operation, &aside)?;
                        Ok(Outcome::Completed)
                    }
                    (None, Some(source)) if source.exists() => {
                        // The rename never happened; ask again.
                        operation.state = OperationState::AwaitingRemoval;
                        operation.aside_path = None;
                        self.write(|writer| writer.save_operation(operation))?;
                        Ok(Outcome::Awaiting)
                    }
                    _ => {
                        operation.state = OperationState::Completed;
                        let uuid = operation.uuid;
                        self.write(|writer| {
                            writer.save_operation(operation)?;
                            writer.close_operation_reviews(
                                uuid,
                                medianest_core::ReviewState::Resolved,
                            )
                        })?;
                        Ok(Outcome::Completed)
                    }
                }
            }
            OperationState::NeedsReview => Ok(Outcome::Review),
            OperationState::Completed | OperationState::Failed | OperationState::Cancelled => {
                Ok(Outcome::Completed)
            }
        }
    }
}

enum Outcome {
    Completed,
    RolledBack,
    Awaiting,
    Review,
}
