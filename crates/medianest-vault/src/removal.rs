//! Removing originals after a move.

use std::path::Path;

use medianest_catalog::{FileLocation, Operation};
use medianest_core::{OperationKind, OperationState, OperationUuid, PathBytes, ReviewState};

use crate::control::Control;
use crate::faults::{Checkpoint, hit};
use crate::fsops::{hash_file, sync_dir};
use crate::platform::{self, rename_no_replace};
use crate::{Result, Vault, VaultError};

/// How much to trust the library's copy before removing the original.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyCheck {
    /// Read the copy again and compare its content.
    Content,
    /// The copy was verified by this operation and has not been touched since.
    Unchanged,
}

pub(crate) fn aside_name(operation: OperationUuid) -> String {
    format!(".medianest-removing-{}", operation.simple())
}

impl Vault<'_> {
    /// Removes the original of a move that is waiting for approval.
    ///
    /// Refuses unless a verified copy is in the library and the original is
    /// still the very same file, unchanged since it was copied: same device,
    /// inode, size, modification, change and birth times, and the same content.
    /// The original is first renamed aside atomically, so the path can never
    /// point at a different file at the moment of removal.
    pub fn approve_removal(&self, uuid: OperationUuid, control: &Control) -> Result<()> {
        let mut operation = self.writer().operation(uuid)?;
        if operation.kind != OperationKind::MoveIn
            || operation.state != OperationState::AwaitingRemoval
        {
            return Err(VaultError::InvalidState);
        }
        self.remove_original(&mut operation, control, CopyCheck::Content)
    }

    /// Removes `operation`'s original after the checks described at
    /// [`Self::approve_removal`].
    pub(crate) fn remove_original(
        &self,
        operation: &mut Operation,
        control: &Control,
        copy_check: CopyCheck,
    ) -> Result<()> {
        let uuid = operation.uuid;
        let hash = operation.hash.ok_or(VaultError::InvalidState)?;
        let stamp = operation.source_stamp.ok_or(VaultError::InvalidState)?;
        let source = operation
            .source_path
            .as_ref()
            .map(PathBytes::to_path_buf)
            .ok_or(VaultError::InvalidState)?;

        // Taken before the copy is read, and compared again once the original
        // has been read too: hashing a large video takes long enough for the
        // copy to change in between, and the original must not go then.
        let (location, copy_stamp) = self.verified_copy(operation, copy_check, control)?;

        let current = match platform::stamp(&source) {
            Ok(current) => current,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Already gone: nothing to remove.
                return self.complete_removal(operation);
            }
            Err(error) => {
                return Err(VaultError::Io {
                    action: "could not inspect",
                    path: source,
                    source: error,
                });
            }
        };
        if !stamp.same_file_unchanged(&current) {
            return Err(self.refuse(operation, VaultError::SourceReplaced(source)));
        }
        let content_same = hash_file(&source, control).is_ok_and(|(found, _)| found == hash);
        if !content_same {
            return Err(self.refuse(operation, VaultError::SourceReplaced(source)));
        }

        let copy_unchanged =
            platform::stamp(&location.path()).is_ok_and(|now| copy_stamp.same_file_unchanged(&now));
        if !copy_unchanged {
            return Err(VaultError::CopyNotVerified);
        }

        let parent = source
            .parent()
            .unwrap_or_else(|| Path::new("/"))
            .to_path_buf();
        let aside = parent.join(aside_name(uuid));
        operation.aside_path = Some(PathBytes::from_path(&aside));
        operation.state = OperationState::Removing;
        self.write(|writer| writer.save_operation(operation))?;
        if let Err(error) = rename_no_replace(&source, &aside) {
            // Nothing moved: the original is exactly where it was.
            operation.state = OperationState::AwaitingRemoval;
            operation.aside_path = None;
            self.write(|writer| writer.save_operation(operation))?;
            return Err(VaultError::io("could not move aside", &source)(error));
        }
        sync_dir(&parent)?;
        hit(self.faults, Checkpoint::AfterAside)?;
        self.remove_aside(operation, &aside, Some(copy_stamp), control)
    }

    /// The library's copy of `operation`'s file, read again and found to hold
    /// the imported content, with the stamp it had when it was read.
    fn verified_copy(
        &self,
        operation: &Operation,
        check: CopyCheck,
        control: &Control,
    ) -> Result<(FileLocation, medianest_core::FileStamp)> {
        let hash = operation.hash.ok_or(VaultError::InvalidState)?;
        let asset = operation.asset_id.ok_or(VaultError::CopyNotVerified)?;
        let location = self
            .managed_copy(asset)?
            .ok_or(VaultError::CopyNotVerified)?;
        let stamp = platform::stamp(&location.path()).map_err(|_| VaultError::CopyNotVerified)?;
        if !self.copy_is_intact(&location, &hash, check, control) {
            return Err(VaultError::CopyNotVerified);
        }
        Ok((location, stamp))
    }

    /// Whether the library's copy still holds the content `hash`.
    fn copy_is_intact(
        &self,
        location: &FileLocation,
        hash: &[u8; 32],
        check: CopyCheck,
        control: &Control,
    ) -> bool {
        let path = location.path();
        if check == CopyCheck::Unchanged && location.file.hash.as_ref() == Some(hash) {
            // Verified moments ago: the file untouched since proves it.
            let untouched = platform::stamp(&path)
                .is_ok_and(|now| location.file.stamp.same_file_unchanged(&now));
            if untouched {
                return true;
            }
        }
        hash_file(&path, control).is_ok_and(|(found, _)| found == *hash)
    }

    /// Deletes the renamed-aside original, the single place where an original
    /// is ever destroyed. Every route gets here: a move completing, the user
    /// approving, and recovery after a crash.
    ///
    /// Two things must hold at this moment, whatever happened before: the file
    /// aside is the imported original, and the library holds its content. The
    /// library's copy is trusted without being read again only if it still has
    /// the stamp `copy_verified` recorded when this operation read it. If
    /// either fails the original is put back under its own name, or, when
    /// that name is taken, left aside and handed to the user. It is never
    /// deleted on a guess.
    pub(crate) fn remove_aside(
        &self,
        operation: &mut Operation,
        aside: &Path,
        copy_verified: Option<medianest_core::FileStamp>,
        control: &Control,
    ) -> Result<()> {
        let stamp = operation.source_stamp.ok_or(VaultError::InvalidState)?;
        let found = platform::stamp(aside).map_err(VaultError::io("could not inspect", aside))?;
        if !stamp.same_file_renamed(&found) {
            // Something else was at the path when it was set aside. It is
            // not ours to delete, and not ours to leave under a temporary
            // name.
            let put_back = self.put_back(operation, aside);
            let reason = if put_back {
                "the file at the original's path was replaced while it was being removed; \
                 the new file was put back"
            } else {
                "the file set aside for removal is not the imported original, and could not be \
                 put back"
            };
            self.hold_for_review(operation, put_back, reason)?;
            return Err(VaultError::SourceReplaced(aside.to_path_buf()));
        }
        let check = match copy_verified {
            Some(_) => CopyCheck::Unchanged,
            None => CopyCheck::Content,
        };
        let copy_ok = match self.verified_copy(operation, check, control) {
            Ok((_, now)) => copy_verified.is_none_or(|before| before.same_file_unchanged(&now)),
            Err(VaultError::CopyNotVerified) => false,
            Err(other) => return Err(other),
        };
        if !copy_ok {
            let put_back = self.put_back(operation, aside);
            let reason = if put_back {
                "the library's copy could not be verified, so the original was put back"
            } else {
                "the library's copy could not be verified, and the original, still set aside, \
                 could not be put back"
            };
            self.hold_for_review(operation, put_back, reason)?;
            return Err(VaultError::CopyNotVerified);
        }
        platform::remove_file(aside).map_err(VaultError::io("could not remove", aside))?;
        if let Some(parent) = aside.parent() {
            sync_dir(parent)?;
        }
        tracing::info!(operation = %operation.uuid, "original removed after a move");
        self.complete_removal(operation)
    }

    /// Renames the set-aside file back to the original's path, unless the
    /// name has been taken since.
    fn put_back(&self, operation: &Operation, aside: &Path) -> bool {
        operation
            .source_path
            .as_ref()
            .map(PathBytes::to_path_buf)
            .is_some_and(|source| {
                rename_no_replace(aside, &source).is_ok() && {
                    let _ = sync_dir(source.parent().unwrap_or_else(|| Path::new("/")));
                    true
                }
            })
    }

    /// Records why an original was not removed. Back in its place, the move
    /// waits for the user's decision like any other (the caller makes sure a
    /// review is open); still aside, the
    /// operation needs a person to look and says where the file is.
    fn hold_for_review(
        &self,
        operation: &mut Operation,
        put_back: bool,
        reason: &str,
    ) -> Result<()> {
        if put_back {
            operation.state = OperationState::AwaitingRemoval;
            operation.aside_path = None;
            operation.error = Some(reason.to_owned());
            return self.write(|writer| writer.save_operation(operation));
        }
        let reason = match operation.aside_path.as_ref().map(PathBytes::display) {
            Some(aside) => format!("{reason} (it is at {aside})"),
            None => reason.to_owned(),
        };
        self.escalate(operation, &reason)
    }

    fn complete_removal(&self, operation: &mut Operation) -> Result<()> {
        operation.state = OperationState::Completed;
        operation.error = None;
        let uuid = operation.uuid;
        self.write(|writer| {
            writer.save_operation(operation)?;
            writer.close_operation_reviews(uuid, ReviewState::Resolved)
        })
    }

    fn refuse(&self, operation: &mut Operation, error: VaultError) -> VaultError {
        operation.error = Some(error.to_string());
        let _ = self.write(|writer| writer.save_operation(operation));
        error
    }

    /// Keeps the original of a staged move: the move becomes a copy.
    pub fn keep_original(&self, uuid: OperationUuid) -> Result<()> {
        let mut operation = self.writer().operation(uuid)?;
        if operation.state != OperationState::AwaitingRemoval {
            return Err(VaultError::InvalidState);
        }
        operation.state = OperationState::Completed;
        operation.error = Some("original kept".into());
        self.write(|writer| {
            writer.save_operation(&operation)?;
            writer.close_operation_reviews(uuid, ReviewState::Dismissed)
        })
    }
}
