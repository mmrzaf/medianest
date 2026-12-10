//! Where managed copies go.

use std::ffi::OsStr;
use std::path::Path;

use medianest_core::{AssetMetadata, PathBytes};

/// The folder for unknown or guessed dates.
pub const UNSORTED: &str = "Unsorted";

fn clean_name(name: &[u8]) -> Vec<u8> {
    let trimmed: &[u8] = {
        let start = name
            .iter()
            .position(|byte| *byte != b'.')
            .unwrap_or(name.len());
        &name[start..]
    };
    if trimmed.is_empty() {
        b"unnamed".to_vec()
    } else {
        trimmed.to_vec()
    }
}

/// Destination of a managed copy, relative to `Media/`: `YYYY/MM/DD/name`
/// when the capture date is trustworthy, otherwise `Unsorted/name`.
#[must_use]
pub fn managed_relpath(metadata: &AssetMetadata, file_name: &OsStr) -> PathBytes {
    let name = clean_name(PathBytes::from_path(Path::new(file_name)).as_bytes());
    let folder = match metadata
        .taken
        .local()
        .filter(|_| metadata.taken.is_trustworthy())
    {
        Some(local) => local.format("%Y/%m/%d").to_string(),
        None => UNSORTED.to_owned(),
    };
    let mut bytes = folder.into_bytes();
    bytes.push(b'/');
    bytes.extend_from_slice(&name);
    PathBytes::from_vec(bytes)
}

/// The same path with a short content hash before the extension, used when a
/// different file already has the plain name: `IMG_1.jpg` → `IMG_1~a1b2c3d4.jpg`.
#[must_use]
pub fn with_hash_suffix(relpath: &PathBytes, hash: &[u8; 32]) -> PathBytes {
    let bytes = relpath.as_bytes();
    let (folder, name) = match bytes.iter().rposition(|byte| *byte == b'/') {
        Some(slash) => bytes.split_at(slash + 1),
        None => (&[][..], bytes),
    };
    // Like `Path::file_stem`: a leading dot starts the name, not an extension.
    let (stem, extension) = match name.iter().rposition(|byte| *byte == b'.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, &[][..]),
    };
    let suffix = format!(
        "~{:02x}{:02x}{:02x}{:02x}",
        hash[0], hash[1], hash[2], hash[3]
    );
    PathBytes::from_vec([folder, stem, suffix.as_bytes(), extension].concat())
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDateTime;
    use medianest_core::{CaptureTime, Confidence, DateSource, Format};

    use super::*;

    fn metadata(source: DateSource, confidence: Confidence) -> AssetMetadata {
        let mut meta = AssetMetadata::minimal(Format::Jpeg);
        let local = NaiveDateTime::parse_from_str("2024-05-10 18:00:00", "%Y-%m-%d %H:%M:%S")
            .expect("date");
        meta.taken = CaptureTime::floating(local, source, confidence);
        meta
    }

    #[test]
    fn trustworthy_dates_get_dated_folders() {
        let path = managed_relpath(
            &metadata(DateSource::Exif, Confidence::Medium),
            OsStr::new("DSC04400.JPG"),
        );
        assert_eq!(path.display(), "2024/05/10/DSC04400.JPG");
    }

    #[test]
    fn guessed_dates_go_to_unsorted() {
        let path = managed_relpath(
            &metadata(DateSource::FileModified, Confidence::Low),
            OsStr::new(".hidden.jpg"),
        );
        assert_eq!(path.display(), "Unsorted/hidden.jpg");
    }

    #[test]
    fn collisions_get_a_hash_suffix() {
        let path = PathBytes::from_vec(b"2024/05/10/IMG_1.jpg".to_vec());
        let renamed = with_hash_suffix(&path, &[0xab; 32]);
        assert_eq!(renamed.display(), "2024/05/10/IMG_1~abababab.jpg");
        let hidden = with_hash_suffix(&PathBytes::from_vec(b"Unsorted/.scan".to_vec()), &[1; 32]);
        assert_eq!(hidden.display(), "Unsorted/.scan~01010101");
        let plain = with_hash_suffix(&PathBytes::from_vec(b"scan.tar.gz".to_vec()), &[2; 32]);
        assert_eq!(plain.display(), "scan.tar~02020202.gz");
    }
}
