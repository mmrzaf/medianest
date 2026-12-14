#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use medianest_catalog::{Writer, flags};
use medianest_core::{FileStatus, OperationState, OperationUuid, ReviewKind, SourceKind};
use medianest_media::MediaToolkit;
use medianest_vault::{
    Checkpoint, Control, CrashAt, CrossDevice, ImportMode, ImportOutcome, Layout, LinkedPolicy,
    RecoveryReport, Vault, VaultError,
};

struct Library {
    _lock: medianest_vault::LibraryLock,
    _dir: tempfile::TempDir,
    root: PathBuf,
    outside: PathBuf,
    layout: Layout,
    writer: Mutex<Writer>,
    toolkit: MediaToolkit,
}

impl Library {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("Library");
        let outside = dir.path().join("Camera");
        fs::create_dir_all(&outside).expect("outside");
        let opened = medianest_vault::create(&root).expect("create");
        Self {
            _lock: opened.lock,
            _dir: dir,
            root,
            outside,
            layout: opened.layout,
            writer: Mutex::new(opened.writer),
            toolkit: MediaToolkit::in_process(),
        }
    }

    fn vault(&self) -> Vault<'_> {
        Vault::new(&self.layout, &self.writer)
    }

    fn photo(&self, name: &str, seed: u8) -> PathBuf {
        let path = self.outside.join(name);
        write_photo(&path, seed);
        path
    }

    /// A photo with a second hard link next to it. A move cannot rename such a
    /// file into the library, so it is copied and its original removed.
    fn linked_photo(&self, name: &str, seed: u8) -> PathBuf {
        let path = self.photo(name, seed);
        fs::hard_link(&path, self.outside.join(format!("{name}.link"))).expect("link");
        path
    }

    fn import(&self, path: &Path, mode: ImportMode) -> medianest_vault::Result<ImportOutcome> {
        let metadata = self.toolkit.probe(path).expect("probe");
        self.vault()
            .import_file(path, &metadata, mode, Some("test"), &Control::new())
    }

    fn managed_files(&self) -> Vec<PathBuf> {
        walk(&self.layout.media())
    }

    fn probe_fn(
        &self,
    ) -> impl Fn(&Path) -> Result<medianest_core::AssetMetadata, medianest_media::ProbeError> + Sync + '_
    {
        move |path: &Path| self.toolkit.probe(path)
    }
}

fn write_photo(path: &Path, seed: u8) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("dir");
    }
    let image = image::RgbImage::from_fn(64, 48, |x, y| {
        image::Rgb([seed.wrapping_add(x as u8), y as u8, seed.wrapping_mul(3)])
    });
    image
        .save_with_format(path, image::ImageFormat::Png)
        .expect("save");
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(walk(&path));
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Which file a path names, as the volume and file number the system gives it.
fn identity(path: &Path) -> (u64, u64) {
    let stamp = medianest_vault::stamp(path).expect("stat");
    (stamp.device, stamp.inode)
}

#[test]
fn copy_import_installs_a_verified_copy_and_keeps_the_original() {
    let lib = Library::new();
    let original = lib.photo("IMG_20230701_101500.png", 1);
    let bytes = fs::read(&original).expect("read");
    let outcome = lib.import(&original, ImportMode::Copy).expect("import");
    let ImportOutcome::Imported { relpath, asset, .. } = outcome else {
        panic!("expected a new import, got {outcome:?}");
    };
    assert_eq!(relpath.display(), "2023/07/01/IMG_20230701_101500.png");
    assert_eq!(
        fs::read(&original).expect("original"),
        bytes,
        "original untouched"
    );
    assert_eq!(
        fs::read(lib.layout.media().join(relpath.as_path())).expect("copy"),
        bytes
    );
    let writer = lib.writer.lock().unwrap();
    let files = writer.files_of(asset).expect("files");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file.status, FileStatus::Verified);
    assert_eq!(files[0].source_kind, SourceKind::Managed);
    assert!(writer.unfinished_operations().expect("ops").is_empty());
}

#[test]
fn guessed_dates_go_to_unsorted() {
    let lib = Library::new();
    let original = lib.photo("photo.png", 2);
    let ImportOutcome::Imported { relpath, .. } =
        lib.import(&original, ImportMode::Copy).expect("import")
    else {
        panic!("expected import");
    };
    assert_eq!(relpath.display(), "Unsorted/photo.png");
}

#[test]
fn identical_content_is_imported_only_once() {
    let lib = Library::new();
    let first = lib.photo("a.png", 3);
    let second = lib.outside.join("copy-of-a.png");
    fs::copy(&first, &second).expect("copy");
    lib.import(&first, ImportMode::Copy).expect("first");
    let outcome = lib.import(&second, ImportMode::Copy).expect("second");
    assert!(matches!(outcome, ImportOutcome::AlreadyInLibrary { .. }));
    assert_eq!(lib.managed_files().len(), 1);
}

#[test]
fn different_files_with_the_same_name_both_survive() {
    let lib = Library::new();
    let first = lib.photo("one/IMG_1.png", 4);
    let second = lib.photo("two/IMG_1.png", 5);
    lib.import(&first, ImportMode::Copy).expect("first");
    let ImportOutcome::Imported { relpath, .. } =
        lib.import(&second, ImportMode::Copy).expect("second")
    else {
        panic!("expected import");
    };
    assert!(
        relpath.display().starts_with("Unsorted/IMG_1~"),
        "{}",
        relpath.display()
    );
    assert_eq!(lib.managed_files().len(), 2);
}

/// Crashes a move after the copy is catalogued, then lets `tamper` change the
/// original before recovery tries to remove it.
fn stage_move(lib: &Library, original: &Path, tamper: impl FnOnce()) -> RecoveryReport {
    let metadata = lib.toolkit.probe(original).expect("probe");
    let crashing = Vault {
        layout: &lib.layout,
        catalog: &lib.writer,
        faults: &CrashAt(Checkpoint::AfterCatalogued),
    };
    let result = crashing.import_file(original, &metadata, ImportMode::Move, None, &Control::new());
    assert!(
        matches!(result, Err(VaultError::Interrupted(_))),
        "{result:?}"
    );
    tamper();
    lib.vault().recover(&lib.probe_fn()).expect("recover")
}

fn assert_original_kept_for_review(lib: &Library, original: &Path) -> OperationUuid {
    assert!(original.exists(), "the original is kept");
    let writer = lib.writer.lock().unwrap();
    assert_eq!(
        writer
            .reviews(Some(ReviewKind::PendingRemoval), 10)
            .expect("reviews")
            .len(),
        1
    );
    let unfinished = writer.unfinished_operations().expect("ops");
    assert_eq!(unfinished.len(), 1);
    assert_eq!(unfinished[0].state, OperationState::AwaitingRemoval);
    unfinished[0].uuid
}

#[test]
fn moves_rename_the_original_into_the_library() {
    let lib = Library::new();
    let original = lib.photo("rename.png", 6);
    let inode = identity(&original);
    let bytes = fs::read(&original).expect("read");
    let outcome = lib.import(&original, ImportMode::Move).expect("import");
    let ImportOutcome::Imported {
        awaiting_removal: None,
        ..
    } = outcome
    else {
        panic!("expected a finished move, got {outcome:?}");
    };
    assert!(!original.exists());
    let files = lib.managed_files();
    assert_eq!(files.len(), 1);
    assert_eq!(identity(&files[0]), inode);
    assert_eq!(fs::read(&files[0]).expect("read"), bytes);
    let writer = lib.writer.lock().unwrap();
    assert_eq!(writer.stats().expect("stats").managed_files, 1);
    assert!(writer.reviews(None, 10).expect("reviews").is_empty());
    assert!(writer.unfinished_operations().expect("ops").is_empty());
    drop(writer);
    assert!(walk(&lib.outside).is_empty(), "nothing is left behind");
}

#[test]
fn moves_copy_originals_that_have_other_links() {
    let lib = Library::new();
    let original = lib.linked_photo("linked.png", 16);
    let inode = identity(&original);
    let bytes = fs::read(&original).expect("read");
    lib.import(&original, ImportMode::Move).expect("import");
    assert!(!original.exists());
    let files = lib.managed_files();
    assert_eq!(files.len(), 1);
    assert_ne!(
        identity(&files[0]),
        inode,
        "the library file must not share its content with a file outside"
    );
    assert_eq!(fs::read(&files[0]).expect("read"), bytes);
    assert_eq!(
        fs::read(lib.outside.join("linked.png.link")).expect("other link"),
        bytes
    );
    assert!(
        lib.writer
            .lock()
            .unwrap()
            .unfinished_operations()
            .expect("ops")
            .is_empty()
    );
}

#[test]
fn moves_fall_back_to_copying_when_the_rename_crosses_filesystems() {
    let lib = Library::new();
    let original = lib.photo("far.png", 17);
    let inode = identity(&original);
    let bytes = fs::read(&original).expect("read");
    let metadata = lib.toolkit.probe(&original).expect("probe");
    let vault = Vault {
        layout: &lib.layout,
        catalog: &lib.writer,
        faults: &CrossDevice,
    };
    let outcome = vault
        .import_file(
            &original,
            &metadata,
            ImportMode::Move,
            None,
            &Control::new(),
        )
        .expect("import");
    assert!(matches!(
        outcome,
        ImportOutcome::Imported {
            awaiting_removal: None,
            ..
        }
    ));
    assert!(!original.exists());
    let files = lib.managed_files();
    assert_eq!(files.len(), 1);
    assert_ne!(identity(&files[0]), inode);
    assert_eq!(fs::read(&files[0]).expect("read"), bytes);
    let writer = lib.writer.lock().unwrap();
    assert!(writer.unfinished_operations().expect("ops").is_empty());
    assert!(writer.reviews(None, 10).expect("reviews").is_empty());
}

/// Stops a move after its original was set aside and returns where the
/// original's bytes now live.
fn crash_after_aside(lib: &Library, name: &str, seed: u8) -> (PathBuf, Vec<u8>) {
    let original = lib.linked_photo(name, seed);
    let bytes = fs::read(&original).expect("read");
    let metadata = lib.toolkit.probe(&original).expect("probe");
    let crashing = Vault {
        layout: &lib.layout,
        catalog: &lib.writer,
        faults: &CrashAt(Checkpoint::AfterAside),
    };
    let result = crashing.import_file(
        &original,
        &metadata,
        ImportMode::Move,
        None,
        &Control::new(),
    );
    assert!(
        matches!(result, Err(VaultError::Interrupted(_))),
        "{result:?}"
    );
    assert!(!original.exists(), "the original is set aside");
    (original, bytes)
}

fn open_reviews(lib: &Library) -> Vec<ReviewKind> {
    lib.writer
        .lock()
        .unwrap()
        .reviews(None, 10)
        .expect("reviews")
        .into_iter()
        .map(|item| item.kind)
        .collect()
}

fn aside_file(lib: &Library, original: &Path) -> PathBuf {
    walk(&lib.outside)
        .into_iter()
        .find(|path| {
            path != original
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(".medianest-removing"))
        })
        .expect("the set-aside file")
}

#[test]
fn recovery_never_removes_an_original_whose_library_copy_is_missing() {
    let lib = Library::new();
    let (original, bytes) = crash_after_aside(&lib, "gone.png", 30);
    fs::remove_file(&lib.managed_files()[0]).expect("lose the copy");

    let report = lib.vault().recover(&lib.probe_fn()).expect("recover");

    assert_eq!(report.awaiting_removal, 1, "{report:?}");
    assert_eq!(fs::read(&original).expect("put back"), bytes);
    assert!(
        !walk(&lib.outside)
            .iter()
            .any(|p| p.to_string_lossy().contains("removing"))
    );
    assert_eq!(open_reviews(&lib), vec![ReviewKind::PendingRemoval]);
    let operation = lib
        .writer
        .lock()
        .unwrap()
        .unfinished_operations()
        .expect("ops");
    assert_eq!(operation[0].state, OperationState::AwaitingRemoval);
}

#[test]
fn recovery_never_removes_an_original_whose_library_copy_is_corrupt() {
    let lib = Library::new();
    let (original, bytes) = crash_after_aside(&lib, "bad.png", 31);
    let copy = lib.managed_files().remove(0);
    let mut damaged = fs::read(&copy).expect("read");
    let last = damaged.len() - 1;
    damaged[last] ^= 0xFF;
    fs::write(&copy, damaged).expect("corrupt the copy");

    let report = lib.vault().recover(&lib.probe_fn()).expect("recover");

    assert_eq!(report.awaiting_removal, 1, "{report:?}");
    assert_eq!(fs::read(&original).expect("put back"), bytes);
    assert_eq!(open_reviews(&lib), vec![ReviewKind::PendingRemoval]);
}

#[test]
fn a_set_aside_original_stays_where_it_is_when_its_name_is_taken_and_the_copy_is_lost() {
    let lib = Library::new();
    let (original, bytes) = crash_after_aside(&lib, "taken.png", 32);
    fs::remove_file(&lib.managed_files()[0]).expect("lose the copy");
    fs::write(&original, b"a new file at the old name").expect("occupy");
    let aside = aside_file(&lib, &original);

    let report = lib.vault().recover(&lib.probe_fn()).expect("recover");

    assert_eq!(report.needs_review, 1, "{report:?}");
    assert_eq!(fs::read(&aside).expect("kept aside"), bytes);
    assert_eq!(
        fs::read(&original).expect("untouched"),
        b"a new file at the old name"
    );
    let operation = lib
        .writer
        .lock()
        .unwrap()
        .unfinished_operations()
        .expect("ops")
        .remove(0);
    assert_eq!(operation.state, OperationState::NeedsReview);
    assert!(
        operation.error.expect("reason").contains(
            &aside
                .file_name()
                .expect("a name")
                .to_string_lossy()
                .into_owned()
        ),
        "the review says where the original is"
    );
}

#[test]
fn recovery_leaves_an_unrelated_empty_file_at_a_planned_name_alone() {
    let lib = Library::new();
    let original = lib.photo("planned.png", 18);
    let bytes = fs::read(&original).expect("read");
    let metadata = lib.toolkit.probe(&original).expect("probe");
    let crashing = Vault {
        layout: &lib.layout,
        catalog: &lib.writer,
        faults: &CrashAt(Checkpoint::AfterVerified),
    };
    crashing
        .import_file(
            &original,
            &metadata,
            ImportMode::Move,
            None,
            &Control::new(),
        )
        .expect_err("crash");
    let operation = lib
        .writer
        .lock()
        .unwrap()
        .unfinished_operations()
        .expect("ops")
        .remove(0);
    let destination = lib
        .layout
        .media()
        .join(operation.dest_relpath.expect("planned").as_path());
    fs::create_dir_all(destination.parent().unwrap()).expect("dir");
    fs::write(&destination, b"").expect("somebody's empty file");

    let report = lib.vault().recover(&lib.probe_fn()).expect("recover");

    assert_eq!(report.rolled_back, 1, "{report:?}");
    assert!(
        destination.exists(),
        "an empty file is still somebody's file"
    );
    assert_eq!(fs::read(&original).expect("untouched"), bytes);
}

#[test]
fn recovery_finishes_a_rename_interrupted_between_linking_and_unlinking() {
    let lib = Library::new();
    let original = lib.photo("back.png", 19);
    let bytes = fs::read(&original).expect("read");
    let metadata = lib.toolkit.probe(&original).expect("probe");
    let crashing = Vault {
        layout: &lib.layout,
        catalog: &lib.writer,
        faults: &CrashAt(Checkpoint::AfterRename),
    };
    crashing
        .import_file(
            &original,
            &metadata,
            ImportMode::Move,
            None,
            &Control::new(),
        )
        .expect_err("crash");
    // A rename on a filesystem without an atomic one links the new name, then
    // removes the old: stop in between.
    fs::hard_link(&lib.managed_files()[0], &original).expect("both names");

    let report = lib.vault().recover(&lib.probe_fn()).expect("recover");

    assert_eq!(report.completed, 1, "{report:?}");
    assert!(!original.exists(), "the old name is dropped");
    let files = lib.managed_files();
    assert_eq!(files.len(), 1);
    assert_eq!(fs::read(&files[0]).expect("read"), bytes);
}

#[test]
fn recovery_installs_a_copy_beside_an_unrelated_empty_file() {
    let lib = Library::new();
    let original = lib.photo("copied.png", 20);
    let metadata = lib.toolkit.probe(&original).expect("probe");
    let crashing = Vault {
        layout: &lib.layout,
        catalog: &lib.writer,
        faults: &CrashAt(Checkpoint::AfterVerified),
    };
    crashing
        .import_file(
            &original,
            &metadata,
            ImportMode::Copy,
            None,
            &Control::new(),
        )
        .expect_err("crash");
    let operation = lib
        .writer
        .lock()
        .unwrap()
        .unfinished_operations()
        .expect("ops")
        .remove(0);
    let destination = lib
        .layout
        .media()
        .join(operation.dest_relpath.expect("planned").as_path());
    fs::write(&destination, b"").expect("somebody's empty file");

    let report = lib.vault().recover(&lib.probe_fn()).expect("recover");

    assert_eq!(report.completed, 1, "{report:?}");
    assert_eq!(fs::read(&destination).expect("kept"), b"");
    let copies: Vec<_> = lib
        .managed_files()
        .into_iter()
        .filter(|p| p != &destination)
        .collect();
    assert_eq!(copies.len(), 1, "the copy took another name");
    assert_eq!(
        fs::read(&copies[0]).expect("read"),
        fs::read(&original).expect("read")
    );
}

#[test]
fn recovery_drops_a_second_link_made_while_setting_an_original_aside() {
    let lib = Library::new();
    let original = lib.linked_photo("kept.png", 21);
    let bytes = fs::read(&original).expect("read");
    let metadata = lib.toolkit.probe(&original).expect("probe");
    let crashing = Vault {
        layout: &lib.layout,
        catalog: &lib.writer,
        faults: &CrashAt(Checkpoint::AfterAside),
    };
    crashing
        .import_file(
            &original,
            &metadata,
            ImportMode::Move,
            None,
            &Control::new(),
        )
        .expect_err("crash");
    // Rebuild the moment before the old name was unlinked: both names exist.
    let aside = lib
        .writer
        .lock()
        .unwrap()
        .unfinished_operations()
        .expect("ops")
        .remove(0)
        .aside_path
        .expect("aside")
        .to_path_buf();
    fs::hard_link(&aside, &original).expect("both names");

    let report = lib.vault().recover(&lib.probe_fn()).expect("recover");

    assert_eq!(report.awaiting_removal, 1, "{report:?}");
    assert!(!aside.exists());
    assert_eq!(fs::read(&original).expect("kept"), bytes);
}

#[test]
fn a_library_copy_lost_outside_the_app_is_restored_by_importing_the_photo_again() {
    let lib = Library::new();
    let first = lib.photo("lost.png", 16);
    lib.import(&first, ImportMode::Copy).expect("copy");
    let managed = lib.managed_files();
    assert_eq!(managed.len(), 1);
    // Deleted by another program; the catalog has not noticed.
    fs::remove_file(&managed[0]).expect("delete");

    let outcome = lib.import(&first, ImportMode::Copy).expect("import again");
    let ImportOutcome::Imported {
        asset, new_asset, ..
    } = outcome
    else {
        panic!("a lost copy is not a duplicate: {outcome:?}");
    };
    assert!(!new_asset, "the photo keeps its identity");
    assert_eq!(
        lib.managed_files(),
        managed,
        "the copy is back, where it was"
    );
    let files = lib.writer.lock().unwrap().files_of(asset).expect("files");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file.status, FileStatus::Verified);
    assert_eq!(
        fs::read(&managed[0]).expect("read"),
        fs::read(&first).expect("read")
    );
}

#[test]
fn a_move_never_leaves_neither_the_original_nor_a_library_copy() {
    let lib = Library::new();
    let first = lib.photo("only.png", 17);
    lib.import(&first, ImportMode::Copy).expect("copy");
    fs::remove_file(&lib.managed_files()[0]).expect("delete");
    let second = lib.photo("only-again.png", 17);

    let _ = lib.import(&second, ImportMode::Move);
    assert!(
        second.exists() || !lib.managed_files().is_empty(),
        "the photo is somewhere"
    );
    assert!(
        !lib.managed_files().is_empty(),
        "and the library has it again"
    );
    let writer = lib.writer.lock().unwrap();
    assert_eq!(
        writer
            .count(&medianest_catalog::View::library())
            .expect("count"),
        1,
        "one photo, not two"
    );
    assert!(
        writer
            .files_with_status(FileStatus::Missing, medianest_core::FileId(0), 10)
            .expect("files")
            .is_empty(),
        "nothing is left recorded as missing"
    );
}

#[test]
fn moving_a_duplicate_removes_the_original_too() {
    let lib = Library::new();
    let first = lib.photo("first.png", 15);
    lib.import(&first, ImportMode::Copy).expect("copy");
    let second = lib.photo("second.png", 15);
    let outcome = lib.import(&second, ImportMode::Move).expect("move");
    assert!(matches!(
        outcome,
        ImportOutcome::AlreadyInLibrary {
            awaiting_removal: None,
            ..
        }
    ));
    assert!(!second.exists());
    assert!(first.exists());
    assert_eq!(lib.managed_files().len(), 1);
}

#[test]
fn a_replaced_original_is_kept_even_with_identical_bytes() {
    let lib = Library::new();
    let original = lib.linked_photo("replace.png", 7);
    let report = stage_move(&lib, &original, || {
        let bytes = fs::read(&original).expect("read");
        fs::remove_file(&original).expect("remove");
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&original, &bytes).expect("recreate");
    });
    assert_eq!(report.awaiting_removal, 1);
    assert_original_kept_for_review(&lib, &original);
}

#[test]
fn an_edited_original_is_kept_until_the_user_decides() {
    let lib = Library::new();
    let original = lib.linked_photo("edit.png", 8);
    let report = stage_move(&lib, &original, || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_photo(&original, 9);
    });
    assert_eq!(report.awaiting_removal, 1);
    let operation = assert_original_kept_for_review(&lib, &original);
    assert!(
        lib.vault()
            .approve_removal(operation, &Control::new())
            .is_err()
    );
    assert!(original.exists());
    lib.vault().keep_original(operation).expect("keep");
    assert!(
        lib.writer
            .lock()
            .unwrap()
            .reviews(None, 10)
            .expect("reviews")
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn imports_refuse_symlinks() {
    let lib = Library::new();
    let real = lib.photo("real.png", 10);
    let link = lib.outside.join("link.png");
    std::os::unix::fs::symlink(&real, &link).expect("symlink");
    let metadata = lib.toolkit.probe(&real).expect("probe");
    let result = lib
        .vault()
        .import_file(&link, &metadata, ImportMode::Copy, None, &Control::new());
    assert!(matches!(result, Err(VaultError::Symlink(_))));
}

#[test]
fn imports_refuse_files_inside_the_library() {
    let lib = Library::new();
    let inside = lib.root.join("inside.png");
    write_photo(&inside, 11);
    let metadata = lib.toolkit.probe(&inside).expect("probe");
    let result =
        lib.vault()
            .import_file(&inside, &metadata, ImportMode::Copy, None, &Control::new());
    assert!(matches!(result, Err(VaultError::InsideLibrary(_))));
}

#[test]
fn cancelled_imports_leave_nothing_behind() {
    let lib = Library::new();
    let original = lib.photo("cancel.png", 12);
    let metadata = lib.toolkit.probe(&original).expect("probe");
    let control = Control::new();
    control.cancel();
    let result = lib
        .vault()
        .import_file(&original, &metadata, ImportMode::Copy, None, &control);
    assert!(matches!(result, Err(VaultError::Cancelled)));
    assert!(lib.managed_files().is_empty());
}

#[test]
fn recovery_after_a_crash_at_any_checkpoint_keeps_the_invariant() {
    // A copy, a rename move, and a move that has to copy because the
    // original has another hard link.
    let mut reached = std::collections::HashSet::new();
    for (mode, linked) in [
        (ImportMode::Copy, false),
        (ImportMode::Move, false),
        (ImportMode::Move, true),
    ] {
        for &checkpoint in Checkpoint::ALL {
            let lib = Library::new();
            let original = if linked {
                lib.linked_photo("crash.png", 13)
            } else {
                lib.photo("crash.png", 13)
            };
            let bytes = fs::read(&original).expect("read");
            let metadata = lib.toolkit.probe(&original).expect("probe");
            let crashing = Vault {
                layout: &lib.layout,
                catalog: &lib.writer,
                faults: &CrashAt(checkpoint),
            };
            let result = crashing.import_file(&original, &metadata, mode, None, &Control::new());
            if result.is_ok() {
                // This kind of import never passes through the checkpoint.
                continue;
            }
            assert!(
                matches!(result, Err(VaultError::Interrupted(_))),
                "{checkpoint:?}: {result:?}"
            );
            reached.insert(checkpoint);

            let probe = lib.probe_fn();
            let first = lib.vault().recover(&probe).expect("recover");
            let second = lib.vault().recover(&probe).expect("recover again");
            assert!(
                second.completed == 0 && second.rolled_back == 0,
                "{checkpoint:?}: recovery is idempotent"
            );

            let files = lib.managed_files();
            if original.exists() {
                assert_eq!(
                    fs::read(&original).expect("original survives"),
                    bytes,
                    "{mode:?} {checkpoint:?}"
                );
            } else {
                assert_eq!(mode, ImportMode::Move, "{checkpoint:?}");
                assert_eq!(
                    files.len(),
                    1,
                    "{checkpoint:?}: a removed original has a copy"
                );
                assert_eq!(fs::read(&files[0]).expect("copy"), bytes, "{checkpoint:?}");
            }
            assert!(
                files.iter().all(|path| !path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with(".part")),
                "{checkpoint:?}: no temporary files remain: {files:?}"
            );
            let writer = lib.writer.lock().unwrap();
            let stats = writer.stats().expect("stats");
            match files.len() {
                0 => assert_eq!(stats.assets, 0, "{checkpoint:?}"),
                1 => {
                    assert_eq!(fs::read(&files[0]).expect("copy"), bytes, "{checkpoint:?}");
                    assert_eq!(
                        stats.managed_files, 1,
                        "{checkpoint:?}: the copy is catalogued"
                    );
                }
                n => panic!("{checkpoint:?}: {n} managed files"),
            }
            let unfinished = writer.unfinished_operations().expect("ops");
            assert!(
                unfinished.is_empty(),
                "{mode:?} {checkpoint:?}: {unfinished:?}"
            );
            drop(writer);
            let _ = first;
        }
    }
    assert_eq!(
        reached.len(),
        Checkpoint::ALL.len(),
        "every checkpoint is exercised by some kind of import"
    );
}

#[test]
fn recovery_finishes_a_removal_interrupted_after_the_rename() {
    let lib = Library::new();
    let original = lib.linked_photo("aside.png", 14);
    let metadata = lib.toolkit.probe(&original).expect("probe");
    let crashing = Vault {
        layout: &lib.layout,
        catalog: &lib.writer,
        faults: &CrashAt(Checkpoint::AfterAside),
    };
    let result = crashing.import_file(
        &original,
        &metadata,
        ImportMode::Move,
        None,
        &Control::new(),
    );
    assert!(
        matches!(result, Err(VaultError::Interrupted(_))),
        "{result:?}"
    );
    assert!(!original.exists());
    assert_eq!(
        walk(&lib.outside).len(),
        2,
        "the original is set aside next to its other link, not yet removed"
    );
    let probe = lib.probe_fn();
    let report = lib.vault().recover(&probe).expect("recover");
    assert_eq!(report.completed, 1);
    assert_eq!(walk(&lib.outside), vec![lib.outside.join("aside.png.link")]);
    assert_eq!(lib.managed_files().len(), 1);
}

#[test]
fn a_file_swapped_in_before_the_rename_aside_is_put_back_not_deleted() {
    let lib = Library::new();
    let original = lib.linked_photo("swap.png", 15);
    let metadata = lib.toolkit.probe(&original).expect("probe");
    let crashing = Vault {
        layout: &lib.layout,
        catalog: &lib.writer,
        faults: &CrashAt(Checkpoint::AfterAside),
    };
    let result = crashing.import_file(
        &original,
        &metadata,
        ImportMode::Move,
        None,
        &Control::new(),
    );
    assert!(
        matches!(result, Err(VaultError::Interrupted(_))),
        "{result:?}"
    );
    // What was moved aside is not the imported file: something else was at
    // the path when the rename happened.
    let aside = walk(&lib.outside)
        .into_iter()
        .find(|path| path != &lib.outside.join("swap.png.link"))
        .expect("the set-aside file");
    fs::remove_file(&aside).expect("remove");
    fs::write(&aside, b"somebody else's new file").expect("write");

    let probe = lib.probe_fn();
    lib.vault().recover(&probe).expect("recover");

    assert_eq!(
        fs::read(&original).expect("it is back where it was"),
        b"somebody else's new file"
    );
    assert!(
        !walk(&lib.outside)
            .iter()
            .any(|path| path != &original && path != &lib.outside.join("swap.png.link"))
    );
}

#[test]
fn scans_track_additions_edits_moves_and_disappearances() {
    let lib = Library::new();
    let folder = lib.outside.join("Pictures");
    write_photo(&folder.join("2023/a.png"), 20);
    write_photo(&folder.join("2023/b.png"), 21);
    write_photo(&folder.join("2023/c.png"), 22);
    fs::write(folder.join("notes.txt"), b"not media").expect("write");
    write_photo(&folder.join(".thumbnails/hidden.png"), 23);
    let vault = lib.vault();
    let source = vault.add_source(&folder).expect("add");
    let probe = lib.probe_fn();
    let report = vault
        .scan_source(source, &probe, &Control::new())
        .expect("scan");
    assert_eq!((report.found, report.added), (3, 3));

    let unchanged = vault
        .scan_source(source, &probe, &Control::new())
        .expect("rescan");
    assert_eq!(unchanged.unchanged, 3);

    // Tag b, then rename it: the tag must survive the move.
    let b_asset = {
        let writer = lib.writer.lock().unwrap();
        let relpath = medianest_core::PathBytes::from_vec(b"2023/b.png".to_vec());
        writer
            .file_by_path(source, &relpath)
            .expect("lookup")
            .expect("b")
            .asset_id
    };
    lib.writer
        .lock()
        .unwrap()
        .add_tag(&[b_asset], "keeper")
        .expect("tag");
    fs::rename(folder.join("2023/b.png"), folder.join("2023/b-renamed.png")).expect("rename");
    std::thread::sleep(std::time::Duration::from_millis(20));
    write_photo(&folder.join("2023/a.png"), 24);
    fs::remove_file(folder.join("2023/c.png")).expect("delete");

    let report = vault
        .scan_source(source, &probe, &Control::new())
        .expect("scan after changes");
    assert_eq!(
        (report.moved, report.modified, report.missing, report.added),
        (1, 1, 1, 0),
        "{report:?}"
    );
    let writer = lib.writer.lock().unwrap();
    assert_eq!(writer.tags_of(b_asset).expect("tags")[0].name, "keeper");
    assert_eq!(
        writer
            .reviews(Some(ReviewKind::MissingFile), 10)
            .expect("reviews")
            .len(),
        1
    );
}

#[test]
fn unplugged_or_empty_sources_are_offline_not_missing() {
    let lib = Library::new();
    let folder = lib.outside.join("Drive");
    write_photo(&folder.join("a.png"), 30);
    let vault = lib.vault();
    let source = vault.add_source(&folder).expect("add");
    let probe = lib.probe_fn();
    vault
        .scan_source(source, &probe, &Control::new())
        .expect("scan");

    fs::remove_file(folder.join("a.png")).expect("empty the mount point");
    let report = vault
        .scan_source(source, &probe, &Control::new())
        .expect("scan");
    assert!(report.offline);
    let renamed = lib.outside.join("Drive-elsewhere");
    fs::rename(&folder, &renamed).expect("unplug");
    let report = vault
        .scan_source(source, &probe, &Control::new())
        .expect("scan");
    assert!(report.offline);
    assert_eq!(
        lib.writer
            .lock()
            .unwrap()
            .stats()
            .expect("stats")
            .missing_files,
        0
    );
}

#[test]
fn sources_cannot_contain_or_be_inside_the_library() {
    let lib = Library::new();
    let vault = lib.vault();
    assert!(matches!(
        vault.add_source(&lib.layout.media()),
        Err(VaultError::InsideLibrary(_))
    ));
    let parent = lib.root.parent().expect("parent").to_path_buf();
    assert!(matches!(
        vault.add_source(&parent),
        Err(VaultError::ContainsLibrary(_))
    ));
}

#[test]
fn verification_detects_corruption_and_merges_linked_duplicates() {
    let lib = Library::new();
    let original = lib.photo("verify.png", 40);
    let ImportOutcome::Imported { asset, relpath, .. } =
        lib.import(&original, ImportMode::Copy).expect("import")
    else {
        panic!("expected import");
    };
    // A linked folder holds the same picture: hashing reveals it is one asset.
    let folder = lib.outside.join("Linked");
    fs::create_dir_all(&folder).expect("dir");
    fs::copy(&original, folder.join("same.png")).expect("copy");
    let vault = lib.vault();
    let source = vault.add_source(&folder).expect("add");
    let probe = lib.probe_fn();
    vault
        .scan_source(source, &probe, &Control::new())
        .expect("scan");
    assert_eq!(lib.writer.lock().unwrap().stats().expect("stats").assets, 2);
    let unverified = lib
        .writer
        .lock()
        .unwrap()
        .files_with_status(FileStatus::Unverified, medianest_core::FileId(0), 10)
        .expect("files");
    let outcome = vault
        .verify_file(&unverified[0], &Control::new())
        .expect("verify");
    assert!(
        matches!(outcome, medianest_vault::VerifyOutcome::Merged { .. }),
        "{outcome:?}"
    );
    assert_eq!(lib.writer.lock().unwrap().stats().expect("stats").assets, 1);
    assert_eq!(
        lib.writer
            .lock()
            .unwrap()
            .files_of(asset)
            .expect("files")
            .len(),
        2
    );

    // Corrupt the managed copy.
    let managed = lib.layout.media().join(relpath.as_path());
    let mut bytes = fs::read(&managed).expect("read");
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    fs::write(&managed, bytes).expect("corrupt");
    let location = lib
        .writer
        .lock()
        .unwrap()
        .files_of(asset)
        .expect("files")
        .into_iter()
        .find(|location| location.source_kind == SourceKind::Managed)
        .expect("managed");
    let outcome = vault
        .verify_file(&location, &Control::new())
        .expect("verify");
    assert_eq!(outcome, medianest_vault::VerifyOutcome::Changed);
    let items = lib
        .writer
        .lock()
        .unwrap()
        .timeline(&medianest_catalog::View::library())
        .expect("timeline");
    assert!(items[0].has(flags::CHANGED));
}

#[test]
fn backups_restore_the_catalog() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("Library");
    let camera = dir.path().join("Camera");
    let toolkit = MediaToolkit::in_process();
    let import = |vault: &Vault<'_>, name: &str, seed: u8| {
        let path = camera.join(name);
        write_photo(&path, seed);
        let metadata = toolkit.probe(&path).expect("probe");
        vault
            .import_file(&path, &metadata, ImportMode::Copy, None, &Control::new())
            .expect("import");
    };
    let backup = {
        let opened = medianest_vault::create(&root).expect("create");
        let writer = Mutex::new(opened.writer);
        let vault = Vault::new(&opened.layout, &writer);
        import(&vault, "x.png", 50);
        let backup = medianest_vault::create_backup(&writer.lock().unwrap(), &opened.layout)
            .expect("backup");
        import(&vault, "y.png", 51);
        assert_eq!(
            medianest_vault::list_backups(&opened.layout)
                .expect("list")
                .len(),
            1
        );
        backup
    };
    let layout = Layout::new(root.canonicalize().expect("root"));
    medianest_vault::restore_backup(&layout, &backup).expect("restore");
    let reopened = medianest_vault::open(&root).expect("open");
    assert_eq!(reopened.writer.stats().expect("stats").assets, 1);
}

#[test]
fn trash_and_restore_round_trip() {
    // The trash location comes from the environment, so run the real test in
    // a child process with a private data folder.
    let home = tempfile::tempdir().expect("home");
    let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--ignored",
            "--exact",
            "trash_round_trip_in_private_home",
            "--test-threads=1",
        ])
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("HOME", home.path())
        .status()
        .expect("run");
    assert!(status.success());
}

#[test]
#[ignore = "run by trash_and_restore_round_trip with a private data folder"]
fn trash_round_trip_in_private_home() {
    if cfg!(unix) {
        assert!(std::env::var_os("XDG_DATA_HOME").is_some());
    }
    let lib = Library::new();
    let original = lib.photo("trash-me.png", 60);
    let ImportOutcome::Imported { asset, relpath, .. } =
        lib.import(&original, ImportMode::Copy).expect("import")
    else {
        panic!("expected import");
    };
    let managed = lib.layout.media().join(relpath.as_path());
    let report = lib
        .vault()
        .trash_assets(&[asset], LinkedPolicy::MoveToTrash)
        .expect("trash");
    assert_eq!(report.trashed, 1, "{report:?}");
    assert!(!managed.exists());
    assert!(
        lib.writer
            .lock()
            .unwrap()
            .asset(asset)
            .expect("asset")
            .trashed_ms
            .is_some()
    );
    let forgotten = lib.vault().purge_emptied_trash().expect("purge");
    assert!(
        forgotten.is_empty(),
        "a file still in the trash was forgotten"
    );
    let report = lib.vault().restore_assets(&[asset]).expect("restore");
    assert_eq!(report.restored, 1, "{report:?}");
    assert!(managed.exists());
    assert!(
        lib.writer
            .lock()
            .unwrap()
            .asset(asset)
            .expect("asset")
            .trashed_ms
            .is_none()
    );

    // Removing a linked file from the library leaves it on disk and out of rescans.
    let folder = lib.outside.join("Linked");
    write_photo(&folder.join("keep-on-disk.png"), 61);
    let vault = lib.vault();
    let source = vault.add_source(&folder).expect("add");
    let probe = lib.probe_fn();
    vault
        .scan_source(source, &probe, &Control::new())
        .expect("scan");
    let linked = {
        let writer = lib.writer.lock().unwrap();
        let relpath = medianest_core::PathBytes::from_vec(b"keep-on-disk.png".to_vec());
        writer
            .file_by_path(source, &relpath)
            .expect("lookup")
            .expect("file")
            .asset_id
    };
    let report = vault
        .trash_assets(&[linked], LinkedPolicy::RemoveFromLibrary)
        .expect("remove");
    assert_eq!(report.forgotten.len(), 1);
    assert!(folder.join("keep-on-disk.png").exists());
    let rescan = vault
        .scan_source(source, &probe, &Control::new())
        .expect("rescan");
    assert_eq!(rescan.added, 0, "excluded files stay out");
}

/// A copy of `first` recorded in the catalog, then damaged or taken away.
fn imported(lib: &Library, name: &str, seed: u8) -> (PathBuf, medianest_core::AssetId) {
    let original = lib.photo(name, seed);
    let asset = match lib.import(&original, ImportMode::Copy).expect("copy") {
        ImportOutcome::Imported { asset, .. } | ImportOutcome::AlreadyInLibrary { asset, .. } => {
            asset
        }
    };
    (original, asset)
}

#[test]
fn a_corrupt_library_copy_is_not_a_duplicate_and_is_replaced_beside_it() {
    let lib = Library::new();
    let (original, asset) = imported(&lib, "damaged.png", 40);
    let copy = lib.managed_files().remove(0);
    let mut bytes = fs::read(&copy).expect("read");
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    fs::write(&copy, &bytes).expect("damage");

    let outcome = lib
        .import(&original, ImportMode::Copy)
        .expect("import again");

    assert!(
        matches!(
            outcome,
            ImportOutcome::Imported {
                new_asset: false,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(
        fs::read(&copy).expect("the damaged file is not touched"),
        bytes
    );
    let files = lib.writer.lock().unwrap().files_of(asset).expect("files");
    assert_eq!(files.len(), 2);
    assert!(files.iter().any(|f| f.file.status == FileStatus::Changed));
    let good: Vec<_> = files
        .iter()
        .filter(|f| f.file.status == FileStatus::Verified)
        .collect();
    assert_eq!(good.len(), 1);
    assert_eq!(
        fs::read(good[0].path()).expect("read"),
        fs::read(&original).expect("read")
    );
}

#[test]
fn a_copy_replaced_by_another_file_is_restored_under_another_name_and_catalogued() {
    let lib = Library::new();
    let (original, asset) = imported(&lib, "reused.png", 41);
    let copy = lib.managed_files().remove(0);
    fs::remove_file(&copy).expect("delete");
    fs::write(&copy, b"somebody else's file").expect("reuse the name");

    let outcome = lib
        .import(&original, ImportMode::Copy)
        .expect("import again");

    assert!(
        matches!(
            outcome,
            ImportOutcome::Imported {
                new_asset: false,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(fs::read(&copy).expect("kept"), b"somebody else's file");
    let files = lib.writer.lock().unwrap().files_of(asset).expect("files");
    assert_eq!(files.len(), 2);
    assert!(
        files
            .iter()
            .any(|f| f.path() == copy && f.file.status == FileStatus::Changed),
        "the record of the file standing there now says it changed"
    );
    let restored: Vec<_> = files
        .iter()
        .filter(|f| f.file.status == FileStatus::Verified)
        .collect();
    assert_eq!(restored.len(), 1);
    assert_ne!(restored[0].path(), copy);
    assert_eq!(
        fs::read(restored[0].path()).expect("read"),
        fs::read(&original).expect("read")
    );
}

#[test]
fn different_content_under_the_name_of_a_deleted_photo_is_not_filed_as_that_photo() {
    let lib = Library::new();
    let (_, first) = imported(&lib, "IMG_1.png", 42);
    let copy = lib.managed_files().remove(0);
    fs::remove_file(&copy).expect("deleted outside the app");
    let other = lib.photo("IMG_1.png", 43);

    let outcome = lib.import(&other, ImportMode::Copy).expect("import");

    let ImportOutcome::Imported {
        asset,
        new_asset,
        file,
        ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(new_asset);
    assert_ne!(asset, first, "a different photograph is a different asset");
    let writer = lib.writer.lock().unwrap();
    let theirs = writer.files_of(asset).expect("files");
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs[0].file.id, file);
    assert_eq!(
        fs::read(theirs[0].path()).expect("read"),
        fs::read(&other).expect("read")
    );
    let old = writer.files_of(first).expect("files");
    assert_eq!(old.len(), 1, "the first photo keeps its own record");
}

#[cfg(unix)]
mod permissions {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
    }

    #[test]
    fn a_library_that_cannot_be_written_fails_the_import_and_keeps_the_original() {
        let lib = Library::new();
        let original = lib.photo("ro.png", 50);
        let bytes = fs::read(&original).expect("read");
        let media = lib.layout.media();
        set_mode(&media, 0o555);
        // Root ignores permissions, and then there is nothing to test.
        if fs::write(media.join("probe"), b"").is_ok() {
            set_mode(&media, 0o755);
            return;
        }

        let result = lib.import(&original, ImportMode::Move);
        set_mode(&media, 0o755);

        assert!(result.is_err(), "{result:?}");
        assert_eq!(fs::read(&original).expect("untouched"), bytes);
        assert!(lib.managed_files().is_empty());
        let writer = lib.writer.lock().unwrap();
        assert!(writer.unfinished_operations().expect("ops").is_empty());
    }

    #[test]
    fn an_unreadable_library_copy_is_an_error_not_a_duplicate_and_not_a_deletion() {
        let lib = Library::new();
        let original = lib.photo("locked.png", 51);
        lib.import(&original, ImportMode::Copy).expect("copy");
        let copy = lib.managed_files().remove(0);
        // Changed since it was catalogued, and then made unreadable.
        let file = fs::File::options().write(true).open(&copy).expect("open");
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(99))
            .expect("touch");
        drop(file);
        set_mode(&copy, 0o000);
        if fs::read(&copy).is_ok() {
            set_mode(&copy, 0o644);
            return;
        }

        let result = lib.import(&original, ImportMode::Move);
        set_mode(&copy, 0o644);

        assert!(
            result.is_err(),
            "nothing is known, so nothing is decided: {result:?}"
        );
        assert!(original.exists(), "the original stays");
    }
}
