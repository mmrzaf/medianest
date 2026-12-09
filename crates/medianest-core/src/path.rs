use std::borrow::Cow;
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A filesystem path stored as bytes that find the same file again exactly.
///
/// On Linux these are the name's raw bytes, which need not be valid UTF-8. On
/// Windows they are the name's UTF-16 code units in WTF-8 (UTF-8 that also
/// carries unpaired surrogates), with `/` as the separator, so relative paths
/// compare and sort the same way on both systems. A library belongs to one
/// operating system, so the two forms never meet. Use [`PathBytes::display`]
/// for presentation only.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PathBytes(Vec<u8>);

impl PathBytes {
    #[must_use]
    pub fn from_path(path: &Path) -> Self {
        Self(native::encode(path.as_os_str()))
    }

    #[must_use]
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }

    /// The path, borrowed whenever the stored bytes are already the native form.
    #[must_use]
    pub fn as_path(&self) -> Cow<'_, Path> {
        native::decode(&self.0)
    }

    #[must_use]
    pub fn to_path_buf(&self) -> PathBuf {
        self.as_path().into_owned()
    }

    /// Lossy UTF-8 rendering for display. Never use the result to open files.
    #[must_use]
    pub fn display(&self) -> String {
        String::from_utf8_lossy(&self.0).into_owned()
    }

    /// The final component, rendered lossily.
    #[must_use]
    pub fn file_name_lossy(&self) -> String {
        self.as_path().file_name().map_or_else(
            || self.display(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    /// Lowercased extension, if it is valid UTF-8.
    #[must_use]
    pub fn extension(&self) -> Option<String> {
        self.as_path()
            .extension()
            .and_then(OsStr::to_str)
            .map(str::to_ascii_lowercase)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for PathBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.as_path())
    }
}

impl From<&Path> for PathBytes {
    fn from(path: &Path) -> Self {
        Self::from_path(path)
    }
}

impl From<PathBuf> for PathBytes {
    fn from(path: PathBuf) -> Self {
        Self::from_path(&path)
    }
}

#[cfg(unix)]
mod native {
    use std::borrow::Cow;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    pub(super) fn encode(name: &OsStr) -> Vec<u8> {
        name.as_bytes().to_vec()
    }

    pub(super) fn decode(bytes: &[u8]) -> Cow<'_, Path> {
        Cow::Borrowed(Path::new(OsStr::from_bytes(bytes)))
    }
}

#[cfg(windows)]
mod native {
    use std::borrow::Cow;
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use super::wtf8;

    /// Verbatim paths (`\\?\C:\...`) treat `/` as an ordinary character, so
    /// their separators are kept as they are.
    const VERBATIM: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];

    pub(super) fn encode(name: &OsStr) -> Vec<u8> {
        let units: Vec<u16> = name.encode_wide().collect();
        let verbatim = units.starts_with(&VERBATIM);
        let units = units.into_iter().map(|unit| match unit {
            0x5C if !verbatim => u16::from(b'/'),
            other => other,
        });
        wtf8::encode(units)
    }

    pub(super) fn decode(bytes: &[u8]) -> Cow<'_, Path> {
        match std::str::from_utf8(bytes) {
            Ok(text) => Cow::Borrowed(Path::new(text)),
            Err(_) => Cow::Owned(PathBuf::from(OsString::from_wide(&wtf8::decode(bytes)))),
        }
    }
}

/// WTF-8: UTF-8 extended to carry unpaired UTF-16 surrogates, which Windows
/// file names may contain. Valid UTF-16 encodes to plain UTF-8.
#[cfg_attr(unix, allow(dead_code))]
mod wtf8 {
    pub(super) fn encode(units: impl IntoIterator<Item = u16>) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 4];
        for decoded in char::decode_utf16(units) {
            match decoded {
                Ok(character) => {
                    bytes.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
                }
                Err(unpaired) => {
                    // An unpaired surrogate is written as its three-byte form,
                    // exactly as UTF-8 would write any other code point there.
                    let unit = unpaired.unpaired_surrogate();
                    bytes.extend_from_slice(&[
                        0xE0 | (unit >> 12) as u8,
                        0x80 | ((unit >> 6) & 0x3F) as u8,
                        0x80 | (unit & 0x3F) as u8,
                    ]);
                }
            }
        }
        bytes
    }

    /// Decodes WTF-8 back to UTF-16 code units. Bytes that are not WTF-8 (never
    /// written by [`encode`]) become U+FFFD, so a damaged catalog cannot name
    /// an unrelated file.
    pub(super) fn decode(bytes: &[u8]) -> Vec<u16> {
        let mut units = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            let (code_point, length) = next(&bytes[index..]).unwrap_or((0xFFFD, 1));
            index += length;
            match u16::try_from(code_point) {
                Ok(unit) => units.push(unit),
                Err(_) => {
                    let offset = code_point - 0x1_0000;
                    units.push(0xD800 | (offset >> 10) as u16);
                    units.push(0xDC00 | (offset & 0x3FF) as u16);
                }
            }
        }
        units
    }

    /// The code point that starts `bytes` and its encoded length.
    fn next(bytes: &[u8]) -> Option<(u32, usize)> {
        let first = *bytes.first()?;
        let (length, initial) = match first {
            0x00..=0x7F => return Some((u32::from(first), 1)),
            0xC2..=0xDF => (2, u32::from(first & 0x1F)),
            0xE0..=0xEF => (3, u32::from(first & 0x0F)),
            0xF0..=0xF4 => (4, u32::from(first & 0x07)),
            _ => return None,
        };
        let continuation = bytes.get(1..length)?;
        let mut code_point = initial;
        for &byte in continuation {
            if byte & 0xC0 != 0x80 {
                return None;
            }
            code_point = (code_point << 6) | u32::from(byte & 0x3F);
        }
        let shortest = match length {
            2 => code_point >= 0x80,
            3 => code_point >= 0x800,
            _ => (0x1_0000..=0x10_FFFF).contains(&code_point),
        };
        shortest.then_some((code_point, length))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn round_trips_valid_and_unpaired_surrogates() {
            let samples: [&[u16]; 4] = [
                &[0x0049, 0x004D, 0x0047],
                &[0x00E9, 0x4E2D, 0xD83D, 0xDCF7],
                &[0x0061, 0xD800, 0x0062],
                &[0xDC00, 0xD83D],
            ];
            for units in samples {
                assert_eq!(decode(&encode(units.iter().copied())), units);
            }
            assert_eq!(encode("café".encode_utf16()), "café".as_bytes());
        }

        #[test]
        fn foreign_bytes_never_decode_to_a_real_name() {
            assert_eq!(decode(&[0x61, 0xFF, 0x62]), [0x61, 0xFFFD, 0x62]);
            assert_eq!(decode(&[0xC0, 0x80]), [0xFFFD, 0xFFFD]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn non_utf8_names_round_trip_exactly() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let raw = b"/tmp/caf\xe9/IMG_\xff.JPG".to_vec();
        let path = PathBuf::from(OsString::from_vec(raw.clone()));
        let stored = PathBytes::from_path(&path);
        assert_eq!(stored.as_bytes(), raw.as_slice());
        assert_eq!(stored.to_path_buf(), path);
        assert_eq!(stored.extension().as_deref(), Some("jpg"));
        assert!(stored.display().contains('\u{fffd}'));
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_round_trip_with_forward_slashes() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;

        let stored = PathBytes::from_path(Path::new(r"2023\07\14\IMG_1.JPG"));
        assert_eq!(stored.as_bytes(), b"2023/07/14/IMG_1.JPG");
        assert_eq!(stored.extension().as_deref(), Some("jpg"));

        let unpaired = OsString::from_wide(&[0x0061, 0xD800, 0x002E, 0x006A, 0x0070, 0x0067]);
        let stored = PathBytes::from_path(Path::new(&unpaired));
        assert_eq!(stored.to_path_buf(), PathBuf::from(unpaired));

        let verbatim = Path::new(r"\\?\C:\Photos\a.jpg");
        assert_eq!(PathBytes::from_path(verbatim).to_path_buf(), verbatim);
    }

    #[test]
    fn relative_paths_join_onto_folders() {
        let stored = PathBytes::from_vec(b"2023/07/14/IMG_1.jpg".to_vec());
        let joined = Path::new("Media").join(stored.as_path());
        assert_eq!(
            joined.file_name().and_then(OsStr::to_str),
            Some("IMG_1.jpg")
        );
        assert_eq!(stored.file_name_lossy(), "IMG_1.jpg");
    }
}
