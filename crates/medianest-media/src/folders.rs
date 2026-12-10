//! Where MediaNest keeps its own files on this computer, outside libraries.
//!
//! Linux follows the XDG base directories (`~/.cache/medianest`,
//! `~/.local/share/medianest`, `~/.config/medianest`). Windows keeps the cache
//! and data under `%LOCALAPPDATA%\MediaNest` and settings, which roam with the
//! user, under `%APPDATA%\MediaNest`.

use std::path::PathBuf;

#[cfg(unix)]
const NAME: &str = "medianest";
#[cfg(windows)]
const NAME: &str = "MediaNest";

/// Thumbnails, previews and other files that can be made again.
#[must_use]
pub fn cache() -> PathBuf {
    let base = base(dirs::cache_dir());
    if cfg!(windows) {
        base.join("Cache")
    } else {
        base
    }
}

/// Downloaded recognition models.
#[must_use]
pub fn data() -> PathBuf {
    let base = base(dirs::data_local_dir());
    if cfg!(windows) {
        base.join("Data")
    } else {
        base
    }
}

/// Settings of the application itself, such as the libraries it knows.
#[must_use]
pub fn config() -> PathBuf {
    base(dirs::config_dir())
}

/// A system without a home folder still gets somewhere to write.
fn base(folder: Option<PathBuf>) -> PathBuf {
    folder.unwrap_or_else(std::env::temp_dir).join(NAME)
}
