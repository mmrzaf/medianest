//! Handing files to the rest of the computer: opening them in their usual
//! app, showing them in the file manager, and copying them.

use std::path::{Path, PathBuf};

use smol::process::Command;

/// What to do with an item's original file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileUse {
    /// Show it in the file manager.
    Reveal,
    /// Open it in the app the system uses for it.
    Open,
}

impl FileUse {
    /// What failed, for an error message.
    #[must_use]
    pub fn failure(self) -> &'static str {
        match self {
            Self::Reveal => "Could not show the file",
            Self::Open => "Could not open the file",
        }
    }
}

/// Opens `path` in the app the system uses for it.
pub async fn open(path: PathBuf) -> Result<(), String> {
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new("explorer.exe");
        command.arg(&path);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(&path);
        command
    };
    run(&mut command, &path).await
}

/// Shows `path` in the file manager, selected where the file manager can.
pub async fn reveal(path: PathBuf) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // Explorer wants the path quoted right after the comma.
        let mut inner = std::process::Command::new("explorer.exe");
        inner.raw_arg(format!("/select,\"{}\"", path.display()));
        let mut command = Command::from(inner);
        run(&mut command, &path).await
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "linux")]
        if show_items(&path).await.is_ok() {
            return Ok(());
        }
        // Without a file manager that selects files, open the folder.
        let folder = if path.is_dir() {
            path.clone()
        } else {
            path.parent()
                .map_or_else(|| path.clone(), Path::to_path_buf)
        };
        open(folder).await
    }
}

/// Asks the file manager over the session bus to show and select the file.
#[cfg(target_os = "linux")]
async fn show_items(path: &Path) -> zbus::Result<()> {
    let uri = file_uri(path);
    let connection = zbus::Connection::session().await?;
    connection
        .call_method(
            Some("org.freedesktop.FileManager1"),
            "/org/freedesktop/FileManager1",
            Some("org.freedesktop.FileManager1"),
            "ShowItems",
            &(vec![uri.as_str()], ""),
        )
        .await?;
    Ok(())
}

/// A `file://` URI for `path`, with every byte outside the unreserved set
/// escaped.
#[cfg(target_os = "linux")]
fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;
    let mut uri = String::from("file://");
    for byte in path.as_os_str().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                uri.push(char::from(*byte));
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// The system clipboard, kept open with the library. On X11 this process
/// hands the copied files out until something else is copied; closing it
/// passes them to a clipboard manager, where there is one.
#[derive(Default)]
pub struct Clipboard(Option<arboard::Clipboard>);

impl Clipboard {
    /// Puts `paths` on the clipboard as files, to paste into a file manager
    /// or another app.
    pub fn copy_files(&mut self, paths: &[PathBuf]) -> Result<(), String> {
        let mut clipboard = match self.0.take() {
            Some(clipboard) => clipboard,
            None => arboard::Clipboard::new().map_err(|error| error.to_string())?,
        };
        let copied = clipboard
            .set()
            .file_list(paths)
            .map_err(|error| error.to_string());
        self.0 = Some(clipboard);
        copied
    }
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("Clipboard")
            .field(&self.0.is_some())
            .finish()
    }
}

/// Variables the Linux archive's launcher sets so GStreamer uses the plugins
/// that come with MediaNest. Other programs must find their own.
const BUNDLE_VARIABLES: [&str; 4] = [
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_PATH",
    "GST_REGISTRY",
    "GST_REGISTRY_FORK",
];

async fn run(command: &mut Command, path: &Path) -> Result<(), String> {
    for variable in BUNDLE_VARIABLES {
        command.env_remove(variable);
    }
    // The opener's exit status says little (Explorer exits with 1 when it
    // worked), so only failing to start it counts.
    command
        .status()
        .await
        .map(drop)
        .map_err(|error| format!("could not open {}: {error}", path.display()))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn file_uris_escape_spaces_and_non_ascii() {
        assert_eq!(
            file_uri(Path::new("/home/someone/Trip 2024/café.jpg")),
            "file:///home/someone/Trip%202024/caf%C3%A9.jpg"
        );
    }
}
