//! What differs between Linux and Windows: identifying a file, opening it
//! without following links, renaming without replacing, and making directory
//! changes durable.
//!
//! Everything else in the vault is written once against these functions.

use std::fs::{self, File};
use std::io;
use std::path::Path;

pub use native::{can_remove_from, network_filesystem, stamp, stamp_of};
pub(crate) use native::{drop_cached, link_count, open_no_follow, retry_busy, sync_dir};

/// What opening a path without following links found.
pub(crate) enum Opened {
    File(File),
    Link,
}

/// Bytes an unprivileged user can still write on the filesystem holding `path`,
/// which must exist: Windows would otherwise measure the volume a missing
/// path names, where Linux fails.
pub fn available_space(path: &Path) -> io::Result<u64> {
    fs::metadata(path)?;
    fs4::available_space(path)
}

/// Renames `from` to `to`, failing with `AlreadyExists` if `to` exists. Never
/// overwrites, and the existence check and the rename are one operation in the
/// kernel, so another program creating `to` at the same moment cannot lose its
/// file.
///
/// This is [`tempfile::TempPath::persist_noclobber`]: `RENAME_NOREPLACE` on
/// Linux and `MoveFileExW` without the replace flag on Windows. Where a Linux
/// filesystem lacks the former it makes a hard link and then removes the old
/// name, so a crash in between leaves two names for the same
/// file, never a lost or half-written one; recovery finishes it. A filesystem
/// that cannot hard link (FAT, exFAT) fails with an error instead of falling
/// back to something weaker.
pub(crate) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    native::rename_no_replace(from, to)
}

/// The portable no-replace rename: see [`rename_no_replace`].
fn persist_noclobber(from: &Path, to: &Path) -> io::Result<()> {
    match tempfile::TempPath::try_from_path(from)?.persist_noclobber(to) {
        Ok(()) => Ok(()),
        Err(failed) => {
            // The file is the caller's, not a temporary one: it must outlive
            // the failure.
            std::mem::forget(failed.path);
            Err(failed.error)
        }
    }
}

/// Renames `from` to `to`, replacing `to`: only for MediaNest's own files,
/// such as a finished manifest or backup taking the place of the old one.
pub(crate) fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    retry_busy(|| fs::rename(from, to))
}

/// Removes a file, waiting briefly while another program holds it open.
pub(crate) fn remove_file(path: &Path) -> io::Result<()> {
    retry_busy(|| fs::remove_file(path))
}

#[cfg(unix)]
mod native {
    use std::fs::{File, Metadata};
    use std::io;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    use medianest_core::FileStamp;
    use rustix::fs::{Access, Mode, OFlags, StatVfsMountFlags};
    use rustix::io::Errno;

    use super::Opened;

    pub fn stamp(path: &Path) -> io::Result<FileStamp> {
        Ok(from_metadata(&std::fs::symlink_metadata(path)?))
    }

    pub fn stamp_of(file: &File) -> io::Result<FileStamp> {
        Ok(from_metadata(&file.metadata()?))
    }

    pub(crate) fn link_count(file: &File) -> io::Result<u64> {
        Ok(file.metadata()?.nlink())
    }

    fn from_metadata(metadata: &Metadata) -> FileStamp {
        FileStamp {
            size: metadata.len(),
            mtime_ns: metadata.mtime().saturating_mul(1_000_000_000) + metadata.mtime_nsec(),
            ctime_ns: Some(metadata.ctime().saturating_mul(1_000_000_000) + metadata.ctime_nsec()),
            btime_ns: metadata
                .created()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|duration| i64::try_from(duration.as_nanos()).ok()),
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }

    pub(crate) fn open_no_follow(path: &Path) -> io::Result<Opened> {
        match rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => Ok(Opened::File(File::from(fd))),
            Err(Errno::LOOP) => Ok(Opened::Link),
            Err(errno) => Err(errno.into()),
        }
    }

    pub(super) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
        super::persist_noclobber(from, to)
    }

    /// Flushes a directory entry change (create, rename, unlink) to disk.
    pub(crate) fn sync_dir(path: &Path) -> io::Result<()> {
        File::open(path)?.sync_all()
    }

    /// Asks the kernel to drop `file` from the page cache, so a later
    /// read-back comes from the disk. The kernel may ignore the hint, which
    /// only makes the check cheaper.
    pub(crate) fn drop_cached(file: &File) {
        if let Err(errno) = rustix::fs::fadvise(file, 0, None, rustix::fs::Advice::DontNeed) {
            tracing::debug!(%errno, "the page cache hint was refused");
        }
    }

    /// Linux has no transient sharing violations: every call runs once.
    pub(crate) fn retry_busy<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        action()
    }

    /// Whether files can be removed from the folder `dir`: it is writable and
    /// its filesystem is not mounted read-only.
    pub fn can_remove_from(dir: &Path) -> bool {
        let writable = rustix::fs::access(dir, Access::WRITE_OK | Access::EXEC_OK).is_ok();
        let read_only = rustix::fs::statvfs(dir)
            .is_ok_and(|stat| stat.f_flag.contains(StatVfsMountFlags::RDONLY));
        writable && !read_only
    }

    /// Filesystems where SQLite locking and durable writes are unreliable.
    pub fn network_filesystem(path: &Path) -> Option<&'static str> {
        let stat = rustix::fs::statfs(path).ok()?;
        #[allow(clippy::cast_sign_loss, clippy::unnecessary_cast)]
        let kind = stat.f_type as u64;
        match kind {
            0x6969 => Some("NFS"),
            0x517B => Some("SMB"),
            0xFF53_4D42 => Some("CIFS"),
            0xFE53_4D42 => Some("SMB2"),
            0x0102_1997 => Some("9P"),
            0x5346_414F => Some("AFS"),
            0x7375_7245 => Some("Coda"),
            0x0BD0_0BD0 => Some("Lustre"),
            0x1937_0128 => Some("GlusterFS"),
            _ => None,
        }
    }
}

#[cfg(windows)]
mod native {
    use std::fs::File;
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Component, Path, Prefix};
    use std::time::Duration;

    use medianest_core::FileStamp;
    use winapi_util::HandleRef;

    use super::Opened;

    /// Opens directories as well as files.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    /// Opens a symbolic link or junction itself, not what it points to.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    /// Lets other programs read, write and delete the file while it is open,
    /// so looking at a file never gets in anyone's way.
    const FILE_SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
    /// The file is a reparse point (a symbolic link or junction).
    const FILE_ATTRIBUTE_REPARSE_POINT: u64 = 0x400;

    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;

    /// Seconds between 1601-01-01 (the `FILETIME` epoch) and 1970-01-01.
    const FILETIME_UNIX_OFFSET_S: i64 = 11_644_473_600;

    /// Opens `path` itself, even a link or a folder, only to look at it.
    fn open_for_query(path: &Path) -> io::Result<File> {
        File::options()
            .access_mode(0)
            .share_mode(FILE_SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }

    pub fn stamp(path: &Path) -> io::Result<FileStamp> {
        stamp_of(&open_for_query(path)?)
    }

    /// Windows has no change time. Its file index carries a sequence number
    /// that changes when a file is deleted and its record reused, so a
    /// recreated file still gets a new identity.
    pub fn stamp_of(file: &File) -> io::Result<FileStamp> {
        let info = winapi_util::file::information(HandleRef::from_file(file))?;
        Ok(FileStamp {
            size: info.file_size(),
            mtime_ns: info.last_write_time().map_or(0, unix_ns),
            ctime_ns: None,
            btime_ns: info.creation_time().map(unix_ns),
            device: info.volume_serial_number(),
            inode: info.file_index(),
        })
    }

    pub(crate) fn link_count(file: &File) -> io::Result<u64> {
        Ok(winapi_util::file::information(HandleRef::from_file(file))?.number_of_links())
    }

    /// Nanoseconds since the Unix epoch of a `FILETIME` (100 ns units since 1601).
    fn unix_ns(filetime: u64) -> i64 {
        let ticks = i64::try_from(filetime).unwrap_or(i64::MAX);
        (ticks - FILETIME_UNIX_OFFSET_S * 10_000_000).saturating_mul(100)
    }

    pub(crate) fn open_no_follow(path: &Path) -> io::Result<Opened> {
        let file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_ALL)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let info = winapi_util::file::information(HandleRef::from_file(&file))?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(Opened::Link);
        }
        Ok(Opened::File(file))
    }

    pub(super) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
        super::persist_noclobber(from, to)
    }

    /// NTFS journals its directories itself, and Windows offers no way to
    /// flush one: a rename is durable once the file system has logged it.
    pub(crate) fn sync_dir(_path: &Path) -> io::Result<()> {
        Ok(())
    }

    /// Windows reads back through its cache either way; there is nothing to hint.
    pub(crate) fn drop_cached(_file: &File) {}

    /// Runs `action`, retrying while another program holds the file.
    ///
    /// Antivirus scanners and the search indexer open new files for a moment
    /// right after they are written, which makes renames and deletions fail
    /// with a sharing violation for a fraction of a second. Waiting it out
    /// (about 1.3 seconds at most) is the documented way to handle it.
    pub(crate) fn retry_busy<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        let mut delay = Duration::from_millis(10);
        for _ in 0..7 {
            match action() {
                Err(error) if is_busy(&error) => std::thread::sleep(delay),
                done => return done,
            }
            delay *= 2;
        }
        action()
    }

    fn is_busy(error: &io::Error) -> bool {
        matches!(
            error.raw_os_error(),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
        )
    }

    /// Whether files can be removed from the folder `dir`. Windows ignores the
    /// read-only flag on folders, so only a missing folder says no; a
    /// write-protected card fails at removal and is offered for review.
    pub fn can_remove_from(dir: &Path) -> bool {
        std::fs::metadata(dir).is_ok_and(|meta| meta.is_dir())
    }

    /// Network shares, where SQLite locking and durable writes are unreliable.
    pub fn network_filesystem(path: &Path) -> Option<&'static str> {
        match path.components().next() {
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)) =>
            {
                Some("network share")
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_never_replace() {
        let dir = tempfile::tempdir().expect("tempdir");
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a, b"a").expect("write");
        fs::write(&b, b"b").expect("write");
        let error = rename_no_replace(&a, &b).expect_err("taken");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).expect("read"), b"b");
        let c = dir.path().join("c");
        rename_no_replace(&a, &c).expect("rename");
        assert!(!a.exists() && c.exists());
    }

    #[test]
    fn the_portable_rename_never_replaces_and_keeps_its_source_on_failure() {
        let dir = tempfile::tempdir().expect("tempdir");
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a, b"a").expect("write");
        fs::write(&b, b"b").expect("write");
        let error = persist_noclobber(&a, &b).expect_err("taken");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).expect("read"), b"b");
        assert_eq!(fs::read(&a).expect("the source survives"), b"a");
        let c = dir.path().join("c");
        persist_noclobber(&a, &c).expect("rename");
        assert_eq!(fs::read(&c).expect("read"), b"a");
        assert!(!a.exists());
        assert!(persist_noclobber(&dir.path().join("missing"), &dir.path().join("d")).is_err());
    }

    #[test]
    fn concurrent_renames_to_one_name_have_exactly_one_winner() {
        let rename = rename_no_replace;
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target");
        for round in 0..50 {
            let target = target.with_extension(round.to_string());
            let sources: Vec<_> = (0..8)
                .map(|n| {
                    let path = dir.path().join(format!("src-{round}-{n}"));
                    fs::write(&path, format!("file {n}")).expect("write");
                    path
                })
                .collect();
            let wins: Vec<_> = std::thread::scope(|scope| {
                let handles: Vec<_> = sources
                    .iter()
                    .map(|source| {
                        let target = &target;
                        scope.spawn(move || rename(source, target).is_ok())
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().expect("join"))
                    .collect()
            });
            assert_eq!(wins.iter().filter(|won| **won).count(), 1, "one winner");
            let winner = wins.iter().position(|won| *won).expect("winner");
            assert_eq!(
                fs::read(&target).expect("read"),
                format!("file {winner}").as_bytes()
            );
            for (n, source) in sources.iter().enumerate().filter(|(n, _)| *n != winner) {
                assert_eq!(
                    fs::read(source).expect("loser keeps its file"),
                    format!("file {n}").as_bytes()
                );
            }
        }
    }

    #[test]
    fn stamps_follow_a_file_through_a_rename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a, b"content").expect("write");
        let before = stamp(&a).expect("stamp");
        assert_eq!(before.size, 7);
        assert_eq!(
            stamp_of(&File::open(&a).expect("open")).expect("stamp"),
            before
        );
        fs::rename(&a, &b).expect("rename");
        assert!(before.same_file_renamed(&stamp(&b).expect("stamp")));
        fs::write(&a, b"content").expect("recreate");
        assert!(!before.same_file_unchanged(&stamp(&a).expect("stamp")));
    }

    #[test]
    fn measures_free_space_and_removability() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(available_space(dir.path()).expect("space") > 0);
        assert!(can_remove_from(dir.path()));
        assert!(available_space(&dir.path().join("missing")).is_err());
        assert!(!can_remove_from(&dir.path().join("missing")));
        assert_eq!(network_filesystem(dir.path()), None);
    }
}
