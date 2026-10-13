//! Whose photo a file is: a camera's, a chat's, a screenshot, a download or
//! a scan.
//!
//! The judgement uses only the original file name and the metadata read from
//! the file, never the folder it sits in. Rules are tried in order and the
//! first that applies wins; anything no rule claims is
//! [`AssetSource::Unknown`].

use medianest_core::{AssetMetadata, AssetSource, DateSource, Format};

/// What the classifier looks at.
#[derive(Clone, Copy, Debug)]
pub struct SourceFacts<'a> {
    /// The original file name, without any folder.
    pub name: &'a str,
    pub format: Format,
    pub camera_make: Option<&'a str>,
    pub camera_model: Option<&'a str>,
    /// The file was recognised as a screenshot.
    pub screenshot: bool,
    /// Where the capture date was read from.
    pub date_source: DateSource,
}

impl<'a> SourceFacts<'a> {
    /// Facts about a file that was just read.
    #[must_use]
    pub fn of(name: &'a str, metadata: &'a AssetMetadata) -> Self {
        Self {
            name,
            format: metadata.format,
            camera_make: metadata.camera_make.as_deref(),
            camera_model: metadata.camera_model.as_deref(),
            screenshot: metadata.is_screenshot,
            date_source: metadata.taken.source,
        }
    }

    /// The camera or the video container recorded when it was taken.
    fn has_recorded_date(&self) -> bool {
        matches!(
            self.date_source,
            DateSource::Exif | DateSource::ExifWithOffset | DateSource::Container
        )
    }

    fn device(&self) -> String {
        let make = self.camera_make.unwrap_or_default().trim();
        let model = self.camera_model.unwrap_or_default().trim();
        format!("{make} {model}").trim().to_lowercase()
    }
}

/// One way to recognise a source.
struct Rule {
    source: AssetSource,
    applies: fn(&SourceFacts<'_>) -> bool,
}

/// The rules, in the order they are tried.
const RULES: &[Rule] = &[
    Rule {
        source: AssetSource::Screenshot,
        applies: is_screenshot,
    },
    Rule {
        source: AssetSource::Chats,
        applies: is_from_chat,
    },
    Rule {
        source: AssetSource::Scan,
        applies: is_scan,
    },
    Rule {
        source: AssetSource::Camera,
        applies: is_from_camera,
    },
    Rule {
        source: AssetSource::Download,
        applies: is_download,
    },
];

/// Names messaging apps give to the files they save. `#` is one digit, `#+`
/// one or more digits and a final `*` anything at all; letters match in any
/// case.
const CHAT_NAMES: &[&str] = &[
    // WhatsApp
    "IMG-########-WA#+*",
    "VID-########-WA#+*",
    // Telegram
    "photo_####-##-##_##-##-##*",
    "video_####-##-##_##-##-##*",
    // Signal
    "signal-####-##-##-*",
];

/// Words in a file name that mean it was scanned.
const SCAN_WORDS: &[&str] = &[
    "scan", "scans", "scanned", "scanner", "scansnap", "canoscan",
];

/// Text in a device's make or model that names a scanner. `scan` also covers
/// Canon CanoScan and Fujitsu ScanSnap.
const SCANNER_DEVICES: &[&str] = &["scan", "epson perfection", "brother", "plustek"];

/// File names start like this when browsers save images without a name.
const DOWNLOAD_PREFIXES: &[&str] = &["download"];

/// Whole file names (before a copy number such as ` (3)`) browsers give to
/// images saved from search results.
const DOWNLOAD_NAMES: &[&str] = &["images"];

/// A run of this many letters and digits looks like a hash or a web token.
const TOKEN_LENGTH: usize = 16;

/// Judges whose photo a file is.
#[must_use]
pub fn classify(facts: &SourceFacts<'_>) -> AssetSource {
    RULES
        .iter()
        .find(|rule| (rule.applies)(facts))
        .map_or(AssetSource::Unknown, |rule| rule.source)
}

fn is_screenshot(facts: &SourceFacts<'_>) -> bool {
    facts.screenshot
}

fn is_from_chat(facts: &SourceFacts<'_>) -> bool {
    CHAT_NAMES
        .iter()
        .any(|pattern| matches_pattern(facts.name.as_bytes(), pattern.as_bytes()))
}

fn is_scan(facts: &SourceFacts<'_>) -> bool {
    let device = facts.device();
    if SCANNER_DEVICES.iter().any(|known| device.contains(known)) {
        return true;
    }
    stem(facts.name)
        .split(|ch: char| !ch.is_alphabetic())
        .any(|word| SCAN_WORDS.contains(&word.to_lowercase().as_str()))
}

fn is_from_camera(facts: &SourceFacts<'_>) -> bool {
    !facts.device().is_empty()
}

fn is_download(facts: &SourceFacts<'_>) -> bool {
    if facts.has_recorded_date() {
        return false;
    }
    matches!(facts.format, Format::Webp | Format::Gif) || has_web_name(facts.name)
}

fn has_web_name(name: &str) -> bool {
    let stem = stem(name).trim().to_lowercase();
    let base = without_copy_number(&stem);
    DOWNLOAD_PREFIXES
        .iter()
        .any(|prefix| base.starts_with(prefix))
        || DOWNLOAD_NAMES.contains(&base)
        || looks_like_token(&stem)
}

/// The name without its extension.
fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

/// `images (3)` → `images`.
fn without_copy_number(stem: &str) -> &str {
    let Some(open) = stem.strip_suffix(')').and_then(|rest| rest.rfind('(')) else {
        return stem;
    };
    let number = &stem[open + 1..stem.len() - 1];
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return stem;
    }
    stem[..open].trim_end()
}

/// A long unbroken run of letters and digits, with at least one digit, such
/// as a content hash or a base64 token.
fn looks_like_token(stem: &str) -> bool {
    stem.split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|run| run.len() >= TOKEN_LENGTH && run.bytes().any(|byte| byte.is_ascii_digit()))
}

/// Matches `name` against a [`CHAT_NAMES`] pattern.
fn matches_pattern(name: &[u8], pattern: &[u8]) -> bool {
    match pattern {
        [] => name.is_empty(),
        [b'*', ..] => true,
        [b'#', b'+', rest @ ..] => {
            let digits = name.iter().take_while(|byte| byte.is_ascii_digit()).count();
            (1..=digits).any(|taken| matches_pattern(&name[taken..], rest))
        }
        [b'#', rest @ ..] => {
            name.first().is_some_and(u8::is_ascii_digit) && matches_pattern(&name[1..], rest)
        }
        [literal, rest @ ..] => {
            name.first()
                .is_some_and(|byte| byte.eq_ignore_ascii_case(literal))
                && matches_pattern(&name[1..], rest)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(name: &str) -> SourceFacts<'_> {
        SourceFacts {
            name,
            format: Format::from_extension(name.rsplit('.').next().unwrap_or_default())
                .unwrap_or(Format::Jpeg),
            camera_make: None,
            camera_model: None,
            screenshot: false,
            date_source: DateSource::FileModified,
        }
    }

    fn with_camera<'a>(name: &'a str, make: &'a str, model: &'a str) -> SourceFacts<'a> {
        SourceFacts {
            camera_make: Some(make),
            camera_model: Some(model),
            date_source: DateSource::Exif,
            ..facts(name)
        }
    }

    #[test]
    fn screenshots_come_first() {
        let shot = SourceFacts {
            screenshot: true,
            ..with_camera("IMG-20230701-WA0001.jpg", "Apple", "iPhone 14")
        };
        assert_eq!(classify(&shot), AssetSource::Screenshot);
    }

    #[test]
    fn chat_apps_are_recognised_by_name() {
        for name in [
            "IMG-20230701-WA0001.jpg",
            "img-20230701-wa12.JPEG",
            "VID-20221224-WA0042.mp4",
            "IMG-20230701-WA0001 (1).jpg",
            "photo_2023-07-01_10-15-00.jpg",
            "video_2023-07-01_10-15-00.mp4",
            "signal-2023-07-01-101500.jpg",
            "Signal-2023-07-01-10-15-00-123.jpeg",
        ] {
            assert_eq!(classify(&facts(name)), AssetSource::Chats, "{name}");
        }
        // A camera's make does not outrank the chat app's name.
        let forwarded = with_camera("IMG-20230701-WA0001.jpg", "Apple", "iPhone 14");
        assert_eq!(classify(&forwarded), AssetSource::Chats);
    }

    #[test]
    fn camera_style_names_are_not_chats() {
        for name in [
            "IMG_1234.JPG",
            "IMG-20230701-0001.jpg",
            "IMG-2023071-WA0001.jpg",
            "IMG-20230701-WA.jpg",
            "photo_2023-07-01.jpg",
            "signal.jpg",
        ] {
            assert_ne!(classify(&facts(name)), AssetSource::Chats, "{name}");
        }
        assert_eq!(classify(&facts("IMG_1234.JPG")), AssetSource::Unknown);
    }

    #[test]
    fn scanners_are_recognised_by_device_or_name() {
        let epson = with_camera("img001.jpg", "EPSON", "Perfection V600");
        assert_eq!(classify(&epson), AssetSource::Scan);
        let canon = with_camera("img001.jpg", "Canon", "CanoScan LiDE 400");
        assert_eq!(classify(&canon), AssetSource::Scan);
        let fujitsu = with_camera("img001.jpg", "Fujitsu", "ScanSnap iX1600");
        assert_eq!(classify(&fujitsu), AssetSource::Scan);
        let brother = with_camera("img001.jpg", "Brother", "MFC-L2710DW");
        assert_eq!(classify(&brother), AssetSource::Scan);
        for name in [
            "scan0001.jpg",
            "Scanned Document.png",
            "grandma_scan_1972.tif",
        ] {
            assert_eq!(classify(&facts(name)), AssetSource::Scan, "{name}");
        }
    }

    #[test]
    fn scan_must_be_a_word_of_its_own() {
        assert_eq!(
            classify(&facts("Scandinavia 2019.jpg")),
            AssetSource::Unknown
        );
        let canon = with_camera("Scandinavia.jpg", "Canon", "EOS R6");
        assert_eq!(classify(&canon), AssetSource::Camera);
    }

    #[test]
    fn a_make_or_model_means_a_camera() {
        assert_eq!(
            classify(&with_camera("IMG_1234.JPG", "Apple", "iPhone 14")),
            AssetSource::Camera
        );
        let model_only = SourceFacts {
            camera_model: Some("Pixel 7"),
            ..facts("PXL_20230701_101500.jpg")
        };
        assert_eq!(classify(&model_only), AssetSource::Camera);
        let blank = SourceFacts {
            camera_make: Some("  "),
            ..facts("IMG_1234.JPG")
        };
        assert_eq!(classify(&blank), AssetSource::Unknown);
    }

    #[test]
    fn downloads_have_no_date_and_a_web_name_or_format() {
        for name in [
            "images (3).jpg",
            "images.jpeg",
            "download.png",
            "Download (1).jpg",
            "3f9a2c1b4d5e6f70a1b2.jpg",
            "123456789_1234567890123456_n.jpg",
            "funny.gif",
            "sticker.webp",
        ] {
            assert_eq!(classify(&facts(name)), AssetSource::Download, "{name}");
        }
    }

    #[test]
    fn a_recorded_date_is_not_a_download() {
        let dated = SourceFacts {
            date_source: DateSource::Exif,
            ..facts("images (3).jpg")
        };
        assert_eq!(classify(&dated), AssetSource::Unknown);
        let video = SourceFacts {
            date_source: DateSource::Container,
            ..facts("download.mp4")
        };
        assert_eq!(classify(&video), AssetSource::Unknown);
    }

    #[test]
    fn ordinary_names_are_not_downloads() {
        for name in [
            "IMG_20230701_101500.jpg",
            "christmasmorning.jpg",
            "my images.jpg",
            "holiday (2).jpg",
            "2023-07-01 10.15.00.jpg",
        ] {
            assert_eq!(classify(&facts(name)), AssetSource::Unknown, "{name}");
        }
    }

    #[test]
    fn facts_come_from_probed_metadata() {
        let mut metadata = AssetMetadata::minimal(Format::Jpeg);
        metadata.camera_make = Some("Google".into());
        let facts = SourceFacts::of("PXL_1.jpg", &metadata);
        assert_eq!(classify(&facts), AssetSource::Camera);
    }
}
