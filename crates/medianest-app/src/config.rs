//! Preferences of the application itself, as opposed to a library's settings.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_RECENT: usize = 8;

/// Light, dark, or whatever the system uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

/// One preference, as the Preferences page changes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Setting {
    Appearance(Appearance),
    OpenLast(bool),
    SquareTiles(bool),
    StartMuted(bool),
    SlideshowSeconds(u32),
    OnlineMaps(bool),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Libraries opened before, most recent first.
    pub recent: Vec<PathBuf>,
    /// Reopen the most recent library on start.
    pub open_last: bool,
    pub window_width: f32,
    pub window_height: f32,
    pub window_maximized: bool,
    pub appearance: Appearance,
    /// Index into the grid's zoom levels.
    pub zoom: usize,
    /// Square tiles instead of the photos' own shapes.
    pub square_tiles: bool,
    /// Download map tiles from OpenStreetMap for the Places page.
    pub online_maps: bool,
    /// Play videos and Live Photos without sound until unmuted.
    pub start_muted: bool,
    /// Seconds per photo in slideshows.
    pub slideshow_seconds: u32,
    /// The download of the recognition model was offered once, so it is not
    /// offered again unasked.
    pub model_offered: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            recent: Vec::new(),
            open_last: true,
            window_width: 1200.0,
            window_height: 800.0,
            window_maximized: false,
            appearance: Appearance::System,
            zoom: 2,
            square_tiles: false,
            online_maps: true,
            start_muted: false,
            slideshow_seconds: 4,
            model_offered: false,
        }
    }
}

fn config_path() -> PathBuf {
    medianest_service::media::folders::config().join("config.json")
}

impl Config {
    #[must_use]
    pub fn load() -> Self {
        let path = config_path();
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                tracing::warn!(%error, path = %path.display(), "ignoring unreadable settings");
                Self::default()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "could not read settings");
                Self::default()
            }
        }
    }

    /// Writes the configuration whole: a crash never leaves half a file.
    pub fn save(&self) {
        let path = config_path();
        let result = (|| -> std::io::Result<()> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
            let temp = path.with_extension("json.tmp");
            std::fs::write(&temp, json)?;
            std::fs::rename(&temp, &path)
        })();
        if let Err(error) = result {
            tracing::warn!(%error, "could not save settings");
        }
    }

    /// Changes one preference and saves them all.
    pub fn set(&mut self, setting: Setting) {
        match setting {
            Setting::Appearance(appearance) => self.appearance = appearance,
            Setting::OpenLast(on) => self.open_last = on,
            Setting::SquareTiles(on) => self.square_tiles = on,
            Setting::StartMuted(on) => self.start_muted = on,
            Setting::SlideshowSeconds(seconds) => self.slideshow_seconds = seconds,
            Setting::OnlineMaps(on) => self.online_maps = on,
        }
        self.save();
    }

    pub fn remember(&mut self, library: &Path) {
        self.recent.retain(|path| path != library);
        self.recent.insert(0, library.to_path_buf());
        self.recent.truncate(MAX_RECENT);
    }

    pub fn forget(&mut self, library: &Path) {
        self.recent.retain(|path| path != library);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_libraries_are_unique_and_bounded() {
        let mut config = Config::default();
        for index in 0..10 {
            config.remember(Path::new(&format!("/libraries/{index}")));
        }
        config.remember(Path::new("/libraries/5"));
        assert_eq!(config.recent.len(), MAX_RECENT);
        assert_eq!(config.recent[0], Path::new("/libraries/5"));
        assert_eq!(
            config
                .recent
                .iter()
                .filter(|path| path.ends_with("5"))
                .count(),
            1
        );
    }

    #[test]
    fn older_settings_files_keep_what_they_know() {
        let config: Config =
            serde_json::from_str(r#"{"zoom": 4, "unknown": true}"#).expect("parse");
        assert_eq!(config.zoom, 4);
        assert!(config.open_last);
    }
}
