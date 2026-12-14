//! Careful filesystem primitives.

use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::path::Path;

use crate::control::{Control, Progress};
use crate::platform::{self, Opened};
use crate::{Result, VaultError};

const BUFFER: usize = 1 << 20;

/// Free space kept back from imports for the catalog, its journal, thumbnails
/// and backups, which also grow while photos arrive.
pub const SPACE_RESERVE: u64 = 512 << 20;

/// Opens an existing regular file for reading without following a final symlink.
pub fn open_regular(path: &Path) -> Result<(File, Metadata)> {
    let file = match platform::open_no_follow(path) {
        Ok(Opened::File(file)) => file,
        Ok(Opened::Link) => return Err(VaultError::Symlink(path.to_path_buf())),
        Err(error) => return Err(VaultError::io("could not open", path)(error)),
    };
    let metadata = file
        .metadata()
        .map_err(VaultError::io("could not inspect", path))?;
    if !metadata.is_file() {
        return Err(VaultError::Io {
            action: "not a regular file:",
            path: path.to_path_buf(),
            source: io::Error::from(io::ErrorKind::InvalidInput),
        });
    }
    Ok((file, metadata))
}

/// Streams `reader` to completion, hashing with BLAKE3. Returns the hash and byte count.
pub fn hash_reader(mut reader: impl Read, control: &Control) -> Result<([u8; 32], u64)> {
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; BUFFER];
    let mut total = 0u64;
    loop {
        control.checkpoint()?;
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(VaultError::Io {
                    action: "could not read",
                    path: Default::default(),
                    source: error,
                });
            }
        };
        hasher.update(&buffer[..read]);
        total += read as u64;
        control.report(Progress::Bytes(read as u64));
    }
    Ok((*hasher.finalize().as_bytes(), total))
}

/// Hashes a file's full content.
pub fn hash_file(path: &Path, control: &Control) -> Result<([u8; 32], u64)> {
    let (file, _) = open_regular(path)?;
    hash_reader(file, control).map_err(|error| with_path(error, path))
}

fn with_path(error: VaultError, path: &Path) -> VaultError {
    match error {
        VaultError::Io {
            action,
            path: empty,
            source,
        } if empty.as_os_str().is_empty() => VaultError::Io {
            action,
            path: path.to_path_buf(),
            source,
        },
        other => other,
    }
}

/// Copies `source` into `destination`, hashing while streaming, and syncs the
/// destination to disk. Returns the hash and byte count of what was read.
pub fn copy_hashed(
    source: &mut File,
    destination: &mut File,
    control: &Control,
    destination_path: &Path,
) -> Result<([u8; 32], u64)> {
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; BUFFER];
    let mut total = 0u64;
    loop {
        control.checkpoint()?;
        let read = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(VaultError::Io {
                    action: "could not read the original",
                    path: destination_path.to_path_buf(),
                    source: error,
                });
            }
        };
        hasher.update(&buffer[..read]);
        destination
            .write_all(&buffer[..read])
            .map_err(VaultError::io("could not write", destination_path))?;
        total += read as u64;
        control.report(Progress::Bytes(read as u64));
    }
    destination
        .sync_all()
        .map_err(VaultError::io("could not flush", destination_path))?;
    platform::drop_cached(destination);
    Ok((*hasher.finalize().as_bytes(), total))
}

/// Flushes a file's content to disk. Windows flushes only files opened for
/// writing, so the file is opened that way; nothing is written.
pub fn sync_file(path: &Path) -> Result<()> {
    File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.sync_all())
        .map_err(VaultError::io("could not flush", path))
}

/// Flushes a directory entry change (create, rename, unlink) to disk.
pub fn sync_dir(path: &Path) -> Result<()> {
    platform::sync_dir(path).map_err(VaultError::io("could not flush folder", path))
}

/// Creates `dir` and any missing parents, and makes every new entry durable.
///
/// A new folder is only reachable after a crash once its parent has been
/// flushed. Folders that already exist cost nothing.
pub fn create_dir_all_durable(dir: &Path) -> Result<()> {
    let mut missing = Vec::new();
    for ancestor in dir.ancestors() {
        if ancestor.exists() {
            break;
        }
        missing.push(ancestor);
    }
    fs::create_dir_all(dir).map_err(VaultError::io("could not create", dir))?;
    for created in missing {
        if let Some(parent) = created.parent() {
            sync_dir(parent)?;
        }
    }
    Ok(())
}

/// Creates a new file that must not already exist.
pub fn create_new(path: &Path) -> Result<File> {
    File::options()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(VaultError::io("could not create", path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_and_hashes_identically() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("a.bin");
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        fs::write(&source, &data).expect("write");
        let (mut input, _) = open_regular(&source).expect("open");
        let target = dir.path().join("b.bin");
        let mut output = create_new(&target).expect("create");
        let (hash, size) =
            copy_hashed(&mut input, &mut output, &Control::new(), &target).expect("copy");
        assert_eq!(size, data.len() as u64);
        assert_eq!(hash, *blake3::hash(&data).as_bytes());
        assert_eq!(hash_file(&target, &Control::new()).expect("hash").0, hash);
        assert!(create_new(&target).is_err());
    }

    /// A full disk fails the copy with the out-of-space error, rather than
    /// leaving the caller to think the copy is whole.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_fails_the_copy_and_says_so() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("a.bin");
        fs::write(&source, vec![7u8; 4096]).expect("write");
        let (mut input, _) = open_regular(&source).expect("open");
        let mut full = File::options().write(true).open("/dev/full").expect("open");
        let error = copy_hashed(
            &mut input,
            &mut full,
            &Control::new(),
            Path::new("copy.tmp"),
        )
        .expect_err("a full disk fails");
        assert!(matches!(error, VaultError::NoSpace(_)), "{error:?}");
    }

    /// A source that stops answering mid-copy, as a pulled drive does, is an
    /// error and never a short copy that passes for the whole file.
    #[cfg(unix)]
    #[test]
    fn a_source_that_cannot_be_read_fails_the_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut unreadable = File::open(dir.path()).expect("a folder opens");
        let target = dir.path().join("b.bin");
        let mut output = create_new(&target).expect("create");
        let error = copy_hashed(&mut unreadable, &mut output, &Control::new(), &target)
            .expect_err("reading a folder fails");
        assert!(
            matches!(error, VaultError::Io { action, .. } if action == "could not read the original"),
            "{error:?}"
        );
    }

    #[test]
    fn creates_nested_folders_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let nested = dir.path().join("2023/07/01");
        create_dir_all_durable(&nested).expect("create");
        assert!(nested.is_dir());
        create_dir_all_durable(&nested).expect("already there");
        let file = dir.path().join("2023/file");
        fs::write(&file, b"x").expect("write");
        assert!(create_dir_all_durable(&file.join("inside")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().join("real");
        fs::write(&real, b"x").expect("write");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        assert!(matches!(open_regular(&link), Err(VaultError::Symlink(_))));
    }

    #[test]
    fn hashing_stops_when_cancelled() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().join("real");
        fs::write(&real, b"x").expect("write");
        let control = Control::new();
        control.cancel();
        assert!(matches!(
            hash_file(&real, &control),
            Err(VaultError::Cancelled)
        ));
    }
}
