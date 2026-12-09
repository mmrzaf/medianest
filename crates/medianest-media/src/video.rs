//! Videos: what they record about themselves, and their frames.
//!
//! MP4 and QuickTime movies, which is what cameras and phones write, are read
//! by MediaNest's own parser (`bmff.rs`): length, picture size, rotation,
//! date, place, camera and the Live Photo identifier, without decoding a
//! frame. Other containers are opened with GStreamer for their length and
//! size. Frames always come from GStreamer, which picks a GPU decoder when
//! there is one. GStreamer runs in the media worker (see `worker.rs`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, Local, NaiveDateTime, TimeZone, Utc};
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use image::RgbaImage;
use image::imageops;
use medianest_core::{CaptureTime, Confidence, DateSource, GeoPoint, PathBytes};
use serde::{Deserialize, Serialize};

use crate::bmff::{self, Movie};
use crate::worker::{Isolation, Reply, Request, WorkerError};

/// Time allowed for GStreamer to open a video or reach a frame.
const STEP_TIMEOUT: Duration = Duration::from_secs(20);

/// Seconds between 1904-01-01, the QuickTime epoch, and 1970-01-01.
const QUICKTIME_EPOCH_OFFSET: i64 = 2_082_844_800;

#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error(transparent)]
    Worker(#[from] WorkerError),
    #[error("the media worker answered something unexpected")]
    UnexpectedReply,
}

/// What MediaNest knows about a video.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoInfo {
    pub duration_ms: Option<u64>,
    /// Displayed size, with rotation already applied.
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub taken: Option<CaptureTime>,
    pub location: Option<GeoPoint>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub content_identifier: Option<String>,
}

/// Length and displayed size, as GStreamer reports them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Streams {
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Reads videos and their frames.
#[derive(Clone, Debug)]
pub struct Video {
    isolation: Isolation,
}

impl Video {
    #[must_use]
    pub fn new(isolation: Isolation) -> Self {
        Self { isolation }
    }

    /// Reads a video's length, size, date, place and camera. What the
    /// movie header records is kept even when GStreamer cannot open the
    /// video; a video that neither can read is an error.
    pub fn probe(&self, path: &Path) -> Result<VideoInfo, VideoError> {
        let movie = bmff::movie(path);
        let mut info = movie.as_ref().map(info_from_movie).unwrap_or_default();
        if info.duration_ms.is_some() && info.width.is_some() {
            return Ok(info);
        }
        match self.streams(path) {
            Ok(streams) => {
                info.duration_ms = info.duration_ms.or(streams.duration_ms);
                if info.width.is_none() {
                    info.width = streams.width;
                    info.height = streams.height;
                }
                Ok(info)
            }
            Err(error) if movie.is_some() => {
                tracing::warn!(path = %path.display(), %error, "only the movie header could be read");
                Ok(info)
            }
            Err(error) => Err(error),
        }
    }

    fn streams(&self, path: &Path) -> Result<Streams, VideoError> {
        match self.isolation.run(Request::VideoStreams {
            path: PathBytes::from_path(path),
        })? {
            Reply::Streams(streams) => Ok(streams),
            Reply::Images(_) => Err(VideoError::UnexpectedReply),
        }
    }

    /// The frames at `times_ms`, upright, at most `max_edge` pixels on their
    /// longer side. A time past the end gives the last frame.
    pub fn frames(
        &self,
        path: &Path,
        times_ms: &[u64],
        max_edge: u32,
    ) -> Result<Vec<RgbaImage>, VideoError> {
        match self.isolation.run(Request::VideoFrames {
            path: PathBytes::from_path(path),
            times_ms: times_ms.to_vec(),
            max_edge,
        })? {
            Reply::Images(images) if images.len() == times_ms.len() => Ok(images),
            _ => Err(VideoError::UnexpectedReply),
        }
    }

    /// One frame; see [`Video::frames`].
    pub fn frame(&self, path: &Path, at_ms: u64, max_edge: u32) -> Result<RgbaImage, VideoError> {
        self.frames(path, &[at_ms], max_edge)?
            .pop()
            .ok_or(VideoError::UnexpectedReply)
    }
}

/// Video formats phones and cameras record, by the GStreamer caps their
/// decoders accept.
const COMMON_FORMATS: [(&str, &str); 4] = [
    ("H.264", "video/x-h264"),
    ("HEVC", "video/x-h265"),
    ("VP9", "video/x-vp9"),
    ("AV1", "video/x-av1"),
];

/// Common video formats this computer has no decoder for. Such videos are
/// kept and listed but show no picture.
#[must_use]
pub fn missing_decoders() -> Vec<&'static str> {
    if let Err(error) = init() {
        tracing::warn!(%error, "GStreamer could not start");
        return COMMON_FORMATS.iter().map(|(name, _)| *name).collect();
    }
    let decoders = gst::ElementFactory::factories_with_type(
        gst::ElementFactoryType::DECODER | gst::ElementFactoryType::MEDIA_VIDEO,
        gst::Rank::MARGINAL,
    );
    COMMON_FORMATS
        .iter()
        .filter(|(_, caps)| {
            let caps = gst::Caps::builder(*caps).build();
            !decoders
                .iter()
                .any(|decoder| decoder.can_sink_any_caps(&caps))
        })
        .map(|(name, _)| *name)
        .collect()
}

/// Copies the last `length` bytes of `source` into a new file: the video a
/// motion photo carries after its picture.
pub fn extract_tail(source: &Path, length: u64, destination: &Path) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut input = std::fs::File::open(source)?;
    let size = input.metadata()?.len();
    let start = size.checked_sub(length).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the embedded video is larger than the file",
        )
    })?;
    input.seek(SeekFrom::Start(start))?;
    let mut output = std::fs::File::create(destination)?;
    std::io::copy(&mut input.take(length), &mut output)?;
    output.sync_all()
}

// ----- what a movie records -------------------------------------------------

fn info_from_movie(movie: &Movie) -> VideoInfo {
    let tags = &movie.tags;
    VideoInfo {
        duration_ms: movie.duration_ms,
        width: movie.width,
        height: movie.height,
        taken: capture_time(tags, movie.created_1904),
        location: tag(
            tags,
            &["com.apple.quicktime.location.ISO6709", "©xyz", "loci"],
        )
        .and_then(parse_iso6709),
        make: tag(
            tags,
            &[
                "com.apple.quicktime.make",
                "com.android.manufacturer",
                "©mak",
            ],
        )
        .map(str::to_owned),
        model: tag(
            tags,
            &["com.apple.quicktime.model", "com.android.model", "©mod"],
        )
        .map(str::to_owned),
        content_identifier: tag(tags, &["com.apple.quicktime.content.identifier"])
            .map(str::to_owned),
    }
}

fn tag<'a>(tags: &'a HashMap<String, String>, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| {
        tags.get(*name)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    })
}

/// Apple records the local time with its offset, which is preferred. The
/// movie header records UTC only, shown in this computer's time zone.
fn capture_time(tags: &HashMap<String, String>, created_1904: Option<u64>) -> Option<CaptureTime> {
    if let Some(value) = tag(tags, &["com.apple.quicktime.creationdate"])
        && let Some(parsed) = parse_apple_date(value)
    {
        return Some(CaptureTime::from_instant(
            parsed,
            DateSource::Container,
            Confidence::High,
        ));
    }
    let seconds = i64::try_from(created_1904?).ok()? - QUICKTIME_EPOCH_OFFSET;
    // Many devices write 1904 or 1970 when their clock is unset.
    if seconds < 315_532_800 {
        return None;
    }
    let instant = Utc.timestamp_opt(seconds, 0).single()?;
    Some(CaptureTime::from_instant(
        instant.with_timezone(&Local),
        DateSource::Container,
        Confidence::Medium,
    ))
}

/// Parses `2023-07-01T10:15:00+0200`, Apple's form of RFC 3339.
fn parse_apple_date(value: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%z")
        .or_else(|_| DateTime::parse_from_rfc3339(value))
        .ok()
        .or_else(|| {
            NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S")
                .ok()
                .map(|naive| naive.and_utc().fixed_offset())
        })
}

/// Parses an ISO 6709 location such as `+37.7858-122.4064+010.000/`.
#[must_use]
pub fn parse_iso6709(value: &str) -> Option<GeoPoint> {
    let value = value.trim().trim_end_matches('/');
    let mut numbers = Vec::new();
    let mut current = String::new();
    for ch in value.chars() {
        if (ch == '+' || ch == '-') && !current.is_empty() {
            numbers.push(std::mem::take(&mut current));
        }
        current.push(ch);
    }
    if !current.is_empty() {
        numbers.push(current);
    }
    let latitude: f64 = numbers.first()?.parse().ok()?;
    let longitude: f64 = numbers.get(1)?.parse().ok()?;
    let altitude = numbers.get(2).and_then(|text| text.parse().ok());
    GeoPoint::new(latitude, longitude, altitude)
}

// ----- GStreamer, in the media worker ----------------------------------------

/// Starts GStreamer once for the process.
pub(crate) fn init() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        gst::init().map_err(|error| error.to_string())?;
        add_bundled_plugins();
        Ok(())
    })
    .clone()
}

/// On Windows the release archive keeps its plugins in `lib\gstreamer-1.0`
/// beside the program. GStreamer finds them there itself; scanning makes
/// sure, whatever the layout of the DLLs.
#[cfg(windows)]
fn add_bundled_plugins() {
    let Some(folder) = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("lib").join("gstreamer-1.0")))
        .filter(|folder| folder.is_dir())
    else {
        return;
    };
    gst::Registry::get().scan_path(&folder);
}

/// On Linux the archive's launcher points GStreamer at its plugins.
#[cfg(not(windows))]
fn add_bundled_plugins() {}

/// A paused pipeline that decodes a video's picture into RGBA, upright and
/// with square pixels. Stops everything when dropped.
struct Frames {
    playbin: gst::Element,
    sink: gst_app::AppSink,
}

impl Frames {
    fn open(path: &Path) -> Result<Self, String> {
        init()?;
        let uri = gst::glib::filename_to_uri(path, None).map_err(|error| error.to_string())?;
        let bin = gst::parse::bin_from_description(
            "videoconvert ! videoscale ! \
             capsfilter caps=video/x-raw,format=RGBA,pixel-aspect-ratio=1/1 ! \
             videoflip video-direction=auto ! \
             appsink name=frames sync=false max-buffers=1 enable-last-sample=false",
            true,
        )
        .map_err(|error| error.to_string())?;
        let sink = bin
            .by_name("frames")
            .and_downcast::<gst_app::AppSink>()
            .ok_or("the frame sink is missing")?;
        let playbin = gst::ElementFactory::make("playbin")
            .property("uri", uri.as_str())
            .property("video-sink", &bin)
            .build()
            .map_err(|error| error.to_string())?;
        // Pictures only: no sound, no subtitles.
        playbin.set_property_from_str("flags", "video");
        let frames = Self { playbin, sink };
        frames
            .playbin
            .set_state(gst::State::Paused)
            .map_err(|_| "the video could not be opened".to_owned())?;
        frames.settle()?;
        Ok(frames)
    }

    /// Waits until the pipeline has a frame ready, or fails.
    fn settle(&self) -> Result<(), String> {
        let bus = self.playbin.bus().ok_or("the pipeline has no bus")?;
        let timeout = gst::ClockTime::from_nseconds(
            u64::try_from(STEP_TIMEOUT.as_nanos()).unwrap_or(u64::MAX),
        );
        let message = bus
            .timed_pop_filtered(
                timeout,
                &[gst::MessageType::AsyncDone, gst::MessageType::Error],
            )
            .ok_or("the video took too long to open")?;
        match message.view() {
            gst::MessageView::Error(error) => Err(error.error().to_string()),
            _ => Ok(()),
        }
    }

    fn duration_ms(&self) -> Option<u64> {
        self.playbin
            .query_duration::<gst::ClockTime>()
            .map(gst::ClockTime::mseconds)
            .filter(|&ms| ms > 0)
    }

    /// Moves to the key frame at or before `at_ms`.
    fn seek(&self, at_ms: u64) -> Result<(), String> {
        self.playbin
            .seek_simple(
                gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT | gst::SeekFlags::SNAP_BEFORE,
                gst::ClockTime::from_mseconds(at_ms),
            )
            .map_err(|_| "the video cannot be searched".to_owned())?;
        self.settle()
    }

    fn current(&self) -> Result<RgbaImage, String> {
        let sample = self
            .sink
            .pull_preroll()
            .map_err(|_| "no frame was decoded".to_owned())?;
        let structure = sample
            .caps()
            .and_then(|caps| caps.structure(0))
            .ok_or("the frame has no format")?;
        let width = structure.get::<i32>("width").map_err(|e| e.to_string())?;
        let height = structure.get::<i32>("height").map_err(|e| e.to_string())?;
        let (width, height) = (
            u32::try_from(width).map_err(|e| e.to_string())?,
            u32::try_from(height).map_err(|e| e.to_string())?,
        );
        let buffer = sample.buffer().ok_or("the frame is empty")?;
        let map = buffer.map_readable().map_err(|e| e.to_string())?;
        // RGBA rows are a multiple of four bytes, so they carry no padding.
        let length =
            usize::try_from(u64::from(width) * u64::from(height) * 4).map_err(|e| e.to_string())?;
        let pixels = map.get(..length).ok_or("the frame is truncated")?;
        RgbaImage::from_raw(width, height, pixels.to_vec()).ok_or_else(|| "bad frame size".into())
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        if let Err(error) = self.playbin.set_state(gst::State::Null) {
            tracing::warn!(%error, "could not stop a video pipeline");
        }
    }
}

/// Opens a video with GStreamer for its length and displayed size.
pub(crate) fn streams(path: &Path) -> Result<Streams, String> {
    let frames = Frames::open(path)?;
    let first = frames.current()?;
    Ok(Streams {
        duration_ms: frames.duration_ms(),
        width: Some(first.width()),
        height: Some(first.height()),
    })
}

/// Decodes the frames at `times_ms`; see [`Video::frames`].
pub(crate) fn frames(
    path: &Path,
    times_ms: &[u64],
    max_edge: u32,
) -> Result<Vec<RgbaImage>, String> {
    let frames = Frames::open(path)?;
    let mut images: Vec<RgbaImage> = Vec::with_capacity(times_ms.len());
    for &at_ms in times_ms {
        let image = if at_ms == 0 {
            frames.current()
        } else {
            frames.seek(at_ms).and_then(|()| frames.current())
        };
        match (image, images.last()) {
            (Ok(image), _) => images.push(fit_edge(&image, max_edge)),
            // A length that overstates the video leaves its last moments
            // unreachable: they show the nearest frame that exists.
            (Err(_), Some(previous)) => images.push(previous.clone()),
            (Err(error), None) => return Err(error),
        }
    }
    Ok(images)
}

fn fit_edge(image: &RgbaImage, max_edge: u32) -> RgbaImage {
    let (width, height) = image.dimensions();
    let longest = width.max(height);
    if longest <= max_edge {
        return image.clone();
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let size = |value: u32| ((f64::from(value) * scale).round() as u32).max(1);
    imageops::thumbnail(image, size(width), size(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso6709() {
        let point = parse_iso6709("+37.7858-122.4064+010.000/").expect("point");
        assert!((point.latitude - 37.7858).abs() < 1e-9);
        assert!((point.longitude + 122.4064).abs() < 1e-9);
        assert_eq!(point.altitude, Some(10.0));
        assert!(parse_iso6709("nonsense").is_none());
    }

    #[test]
    fn apple_dates_keep_their_offset() {
        let tags = HashMap::from([(
            "com.apple.quicktime.creationdate".to_owned(),
            "2023-07-01T10:15:00+0200".to_owned(),
        )]);
        let taken = capture_time(&tags, None).expect("taken");
        assert_eq!(taken.offset_minutes, Some(120));
        assert_eq!(taken.confidence, Confidence::High);
        assert_eq!(
            taken
                .local()
                .map(|t| t.format("%H:%M").to_string())
                .as_deref(),
            Some("10:15")
        );
    }

    #[test]
    fn header_dates_are_used_unless_unset() {
        let none = HashMap::new();
        let july_2023 = u64::try_from(1_688_198_100 + QUICKTIME_EPOCH_OFFSET).expect("time");
        let taken = capture_time(&none, Some(july_2023)).expect("taken");
        assert_eq!(taken.confidence, Confidence::Medium);
        assert_eq!(capture_time(&none, Some(0)), None);
        assert_eq!(
            capture_time(
                &none,
                Some(u64::try_from(QUICKTIME_EPOCH_OFFSET).expect("time"))
            ),
            None,
            "1970 means an unset clock"
        );
    }

    #[test]
    fn movies_name_their_camera_and_place() {
        let movie = Movie {
            duration_ms: Some(12_345),
            width: Some(1080),
            height: Some(1920),
            rotation: 90,
            created_1904: None,
            tags: HashMap::from([
                ("©xyz".to_owned(), "+48.8584+002.2945/".to_owned()),
                ("com.android.manufacturer".to_owned(), "Google".to_owned()),
                ("com.android.model".to_owned(), "Pixel 8".to_owned()),
            ]),
        };
        let info = info_from_movie(&movie);
        assert_eq!(info.make.as_deref(), Some("Google"));
        assert_eq!(info.model.as_deref(), Some("Pixel 8"));
        assert!(info.location.is_some());
        assert_eq!((info.width, info.height), (Some(1080), Some(1920)));
    }
}
