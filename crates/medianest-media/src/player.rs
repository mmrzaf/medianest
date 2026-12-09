//! Video playback: a GStreamer pipeline that decodes a video into frames in
//! memory, for any interface to draw.
//!
//! The player needs no main loop. What it reports arrives on a channel, and
//! only the newest frame is kept: a frame the interface had no time to show is
//! replaced, never queued, so a slow interface never falls behind the sound.
//!
//! Dropping a [`Player`] stops it and releases everything it holds: its
//! file, threads and callbacks.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use gstreamer_video::VideoFrameExt;

/// Longest side of a decoded frame. Larger videos are scaled down inside the
/// pipeline, so a 4K clip is not copied to the GPU at full size every frame.
pub const MAX_EDGE: u32 = 2560;

/// Something the player reports.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The file is open: its first frame is ready and it can be played.
    Prepared(Info),
    /// A new frame waits in [`Player::take_frame`].
    Frame,
    /// A seek finished.
    Seeked,
    /// Playback reached the end.
    Ended,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub duration: Option<Duration>,
    pub seekable: bool,
    pub has_audio: bool,
    pub has_video: bool,
}

/// One decoded picture, upright with square pixels, in NV12: a plane of
/// luma, one byte per pixel, then a plane of half the width and height
/// holding the two chroma bytes of each 2×2 block. The interface turns it
/// into color on the GPU, which is where the work is cheapest.
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// `width × height` bytes.
    pub luma: Vec<u8>,
    /// `chroma_width × chroma_height × 2` bytes.
    pub chroma: Vec<u8>,
    pub colors: Colors,
    /// Where in the video the frame belongs.
    pub position: Option<Duration>,
}

impl Frame {
    #[must_use]
    pub const fn chroma_width(&self) -> u32 {
        self.width.div_ceil(2)
    }

    #[must_use]
    pub const fn chroma_height(&self) -> u32 {
        self.height.div_ceil(2)
    }
}

/// How a frame's luma and chroma become red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    pub matrix: Matrix,
    /// Values use the whole byte, rather than 16–235 as broadcast video does.
    pub full_range: bool,
}

/// The standard a video's colors were encoded with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matrix {
    /// Standard definition.
    Bt601,
    /// High definition, which is what most cameras and phones record.
    Bt709,
    /// Ultra high definition and HDR.
    Bt2020,
}

#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    #[error("video playback is unavailable: {0}")]
    Unavailable(String),
    #[error("could not open the video: {0}")]
    Open(String),
}

/// Frames travel from GStreamer's threads to the interface through here.
#[derive(Default)]
struct Latest {
    frame: Mutex<Option<Frame>>,
    /// Set when [`Event::Frame`] was sent and the frame not yet taken, so
    /// that a stream of frames causes one wake-up, not one per frame.
    announced: AtomicBool,
}

pub struct Player {
    playbin: gst::Element,
    sink: gst_app::AppSink,
    latest: Arc<Latest>,
    events: async_channel::Receiver<Event>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player").finish_non_exhaustive()
    }
}

/// The video sink: scales and converts frames to NV12 with square pixels,
/// turns them upright, then hands them over.
///
/// With a GPU post-processor the decoder's frames stay on the GPU until they
/// are final. That matters: software decoding of a 4K 10-bit HEVC clip runs
/// at about half the speed it needs, the GPU path at several times it. The
/// GPU element must not do the rotation itself: given a rotated phone video
/// it strips the frames' timestamps, so the clip plays several times too fast
/// and its clock never moves.
fn sink_description() -> String {
    const SINK: &str = "appsink name=frames sync=true max-buffers=1 enable-last-sample=false";
    const LIMIT: &str = "capsfilter name=limit caps=video/x-raw,format=NV12,pixel-aspect-ratio=1/1";
    let convert = if gst::ElementFactory::find("vapostproc").is_some() {
        "vapostproc"
    } else {
        "videoconvert ! videoscale"
    };
    format!("{convert} ! {LIMIT} ! videoflip video-direction=auto ! {SINK}")
}

impl Player {
    /// Opens a video, paused on its first frame. Without `audio` the sound
    /// is never decoded, as in tests, which run without a sound card.
    pub fn open(path: &Path, audio: bool) -> Result<Self, PlayerError> {
        crate::video::init().map_err(PlayerError::Unavailable)?;
        let unavailable =
            |error: &dyn std::fmt::Display| PlayerError::Unavailable(error.to_string());
        let uri = gst::glib::filename_to_uri(path, None)
            .map_err(|error| PlayerError::Open(error.to_string()))?;
        let bin = gst::parse::bin_from_description(&sink_description(), true)
            .map_err(|error| unavailable(&error))?;
        let limit = bin
            .by_name("limit")
            .ok_or_else(|| unavailable(&"no size limit in the video sink"))?;
        let sink = bin
            .by_name("frames")
            .and_downcast::<gst_app::AppSink>()
            .ok_or_else(|| unavailable(&"no frame sink in the video sink"))?;
        let playbin = gst::ElementFactory::make("playbin")
            .property("uri", uri.as_str())
            .property("video-sink", &bin)
            .build()
            .map_err(|error| unavailable(&error))?;
        if !audio {
            playbin.set_property_from_str("flags", "video+soft-volume");
        }

        let (sender, events) = async_channel::unbounded();
        let latest = Arc::new(Latest::default());
        let publish = {
            let latest = Arc::clone(&latest);
            let sender = sender.clone();
            Arc::new(move |sample: &gst::Sample| {
                let Some(frame) = frame_from(sample) else {
                    return;
                };
                *latest.frame.lock().unwrap_or_else(PoisonError::into_inner) = Some(frame);
                if !latest.announced.swap(true, Ordering::AcqRel) {
                    // The interface may be gone; then nobody needs the frame.
                    let _ = sender.try_send(Event::Frame);
                }
            })
        };
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample({
                    let publish = Arc::clone(&publish);
                    move |sink| {
                        let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                        publish(&sample);
                        Ok(gst::FlowSuccess::Ok)
                    }
                })
                .new_preroll(move |sink| {
                    let sample = sink.pull_preroll().map_err(|_| gst::FlowError::Eos)?;
                    publish(&sample);
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );

        let bus = playbin
            .bus()
            .ok_or_else(|| unavailable(&"the pipeline has no message bus"))?;
        let prepared = AtomicBool::new(false);
        let weak = playbin.downgrade();
        bus.set_sync_handler(move |_, message| {
            use gst::MessageView;
            let event = match message.view() {
                // The first one is the file opening; later ones are seeks.
                MessageView::AsyncDone(_) if !prepared.swap(true, Ordering::AcqRel) => {
                    limit_size(&limit);
                    weak.upgrade()
                        .map(|playbin| Event::Prepared(info(&playbin)))
                }
                MessageView::AsyncDone(_) => Some(Event::Seeked),
                MessageView::Eos(_) => Some(Event::Ended),
                MessageView::Error(error) => Some(Event::Failed(error.error().to_string())),
                _ => None,
            };
            if let Some(event) = event {
                let _ = sender.try_send(event);
            }
            gst::BusSyncReply::Drop
        });

        let player = Self {
            playbin,
            sink,
            latest,
            events,
        };
        player
            .playbin
            .set_state(gst::State::Paused)
            .map_err(|error| PlayerError::Open(error.to_string()))?;
        Ok(player)
    }

    /// What the player reports, in order.
    #[must_use]
    pub fn events(&self) -> async_channel::Receiver<Event> {
        self.events.clone()
    }

    /// The newest frame, once: later calls return `None` until another
    /// frame is decoded.
    #[must_use]
    pub fn take_frame(&self) -> Option<Frame> {
        let frame = self
            .latest
            .frame
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.latest.announced.store(false, Ordering::Release);
        frame
    }

    pub fn play(&self) -> bool {
        self.playbin.set_state(gst::State::Playing).is_ok()
    }

    pub fn pause(&self) -> bool {
        self.playbin.set_state(gst::State::Paused).is_ok()
    }

    /// Seeks to `position`. [`Event::Seeked`] follows.
    pub fn seek(&self, position: Duration) -> bool {
        let target =
            gst::ClockTime::from_nseconds(u64::try_from(position.as_nanos()).unwrap_or(u64::MAX));
        self.playbin
            .seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, target)
            .is_ok()
    }

    /// Where playback is.
    #[must_use]
    pub fn position(&self) -> Option<Duration> {
        self.playbin
            .query_position::<gst::ClockTime>()
            .map(|time| Duration::from_nanos(time.nseconds()))
    }

    pub fn set_audio(&self, muted: bool, volume: f64) {
        self.playbin.set_property("mute", muted);
        self.playbin.set_property("volume", volume.clamp(0.0, 1.0));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Err(error) = self.playbin.set_state(gst::State::Null) {
            tracing::warn!(%error, "could not stop a video");
        }
        if let Some(bus) = self.playbin.bus() {
            bus.unset_sync_handler();
        }
        self.sink
            .set_callbacks(gst_app::AppSinkCallbacks::builder().build());
        self.events.close();
    }
}

fn info(playbin: &gst::Element) -> Info {
    let mut seeking = gst::query::Seeking::new(gst::Format::Time);
    let seekable = playbin.query(&mut seeking) && seeking.result().0;
    let streams = |name: &str| playbin.property::<i32>(name) > 0;
    Info {
        duration: playbin
            .query_duration::<gst::ClockTime>()
            .map(|time| Duration::from_nanos(time.nseconds())),
        seekable,
        has_audio: streams("n-audio"),
        has_video: streams("n-video"),
    }
}

/// Scales oversized videos down, now that their real size is known. The size
/// is read where it is limited, before any rotation.
fn limit_size(limit: &gst::Element) {
    let Some(caps) = limit.static_pad("src").and_then(|pad| pad.current_caps()) else {
        return;
    };
    let Ok(video) = gst_video::VideoInfo::from_caps(&caps) else {
        return;
    };
    let Some((width, height)) = limited_size(video.width(), video.height(), MAX_EDGE) else {
        return;
    };
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "NV12")
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
        .field("width", i32::try_from(width).unwrap_or(i32::MAX))
        .field("height", i32::try_from(height).unwrap_or(i32::MAX))
        .build();
    limit.set_property("caps", &caps);
}

/// The size to scale a frame to so its longer side is at most `max`, with
/// even sides, or `None` when it already fits.
fn limited_size(width: u32, height: u32, max: u32) -> Option<(u32, u32)> {
    if width.max(height) <= max {
        return None;
    }
    let scale = f64::from(max) / f64::from(width.max(height));
    let even = |side: u32| {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let scaled = (f64::from(side) * scale / 2.0).round() as u32 * 2;
        scaled.max(2)
    };
    Some((even(width), even(height)))
}

fn frame_from(sample: &gst::Sample) -> Option<Frame> {
    let video = gst_video::VideoInfo::from_caps(sample.caps()?).ok()?;
    let buffer = sample.buffer()?;
    let frame = gst_video::VideoFrameRef::from_buffer_ref_readable(buffer, &video).ok()?;
    let (width, height) = (video.width(), video.height());
    let luma = packed_plane(&frame, 0, width as usize, height as usize)?;
    let chroma = packed_plane(
        &frame,
        1,
        width.div_ceil(2) as usize * 2,
        height.div_ceil(2) as usize,
    )?;
    let colorimetry = video.colorimetry();
    let matrix = match colorimetry.matrix() {
        gst_video::VideoColorMatrix::Bt601 | gst_video::VideoColorMatrix::Smpte240m => {
            Matrix::Bt601
        }
        gst_video::VideoColorMatrix::Bt2020 => Matrix::Bt2020,
        // Unknown in a stream this size means what such streams use.
        gst_video::VideoColorMatrix::Unknown if height < 720 => Matrix::Bt601,
        _ => Matrix::Bt709,
    };
    Some(Frame {
        width,
        height,
        luma,
        chroma,
        colors: Colors {
            matrix,
            full_range: colorimetry.range() == gst_video::VideoColorRange::Range0_255,
        },
        position: buffer
            .pts()
            .map(|time| Duration::from_nanos(time.nseconds())),
    })
}

/// Copies one plane of `row` bytes by `rows`, dropping the padding the
/// decoder may leave at the end of each row.
fn packed_plane(
    frame: &gst_video::VideoFrameRef<&gst::BufferRef>,
    plane: u32,
    row: usize,
    rows: usize,
) -> Option<Vec<u8>> {
    let stride = usize::try_from(*frame.plane_stride().get(plane as usize)?).ok()?;
    let data = frame.plane_data(plane).ok()?;
    if stride == row {
        return data.get(..row * rows).map(<[u8]>::to_vec);
    }
    let mut packed = Vec::with_capacity(row * rows);
    for line in data.chunks(stride).take(rows) {
        packed.extend_from_slice(line.get(..row)?);
    }
    (packed.len() == row * rows).then_some(packed)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Instant;

    use super::*;

    /// Tests count the process's descriptors, so they run one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    /// Collects events until `done` holds, or fails after ten seconds.
    fn wait(player: &Player, seen: &mut Vec<Event>, done: impl Fn(&[Event]) -> bool) -> bool {
        let events = player.events();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(seen) {
            if Instant::now() > deadline {
                return false;
            }
            match events.try_recv() {
                Ok(event) => seen.push(event),
                Err(_) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        true
    }

    fn prepared(seen: &[Event]) -> Option<Info> {
        seen.iter().find_map(|event| match event {
            Event::Prepared(info) => Some(*info),
            _ => None,
        })
    }

    #[cfg(target_os = "linux")]
    fn descriptors() -> usize {
        std::fs::read_dir("/proc/self/fd").map_or(0, Iterator::count)
    }

    /// Opens the clip, plays a few frames, then drops the player.
    #[cfg(target_os = "linux")]
    fn play_once() {
        let player = Player::open(&fixture("clip.mp4"), false).expect("open");
        let mut seen = Vec::new();
        assert!(
            wait(&player, &mut seen, |seen| prepared(seen).is_some()),
            "the clip never became ready"
        );
        assert!(player.play());
        let mut frames = 0;
        let deadline = Instant::now() + Duration::from_secs(10);
        while frames < 3 && Instant::now() < deadline {
            if let Some(frame) = player.take_frame() {
                assert_eq!(frame.luma.len(), (frame.width * frame.height) as usize);
                assert_eq!(
                    frame.chroma.len(),
                    (frame.chroma_width() * frame.chroma_height() * 2) as usize
                );
                frames += 1;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(frames >= 3, "no frames arrived");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn playing_and_dropping_videos_does_not_leak_descriptors() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        // Warm up lazily created process-wide resources first.
        for _ in 0..3 {
            play_once();
        }
        std::thread::sleep(Duration::from_millis(150));
        let before = descriptors();
        for _ in 0..12 {
            play_once();
        }
        std::thread::sleep(Duration::from_millis(150));
        let after = descriptors();
        assert!(
            after <= before + 2,
            "descriptors grew from {before} to {after} over 12 videos"
        );
    }

    /// Rotated phone videos once played several times too fast with their
    /// clock stuck at zero, because their frames lost their timestamps.
    #[test]
    fn rotated_videos_play_upright_in_real_time() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let player = Player::open(&fixture("rotated.mp4"), false).expect("open");
        let mut seen = Vec::new();
        assert!(wait(&player, &mut seen, |seen| prepared(seen).is_some()));
        assert!(player.play());
        let events = player.events();
        let mut frames: Vec<(Instant, Duration, u32, u32)> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(frame) = player.take_frame() {
                let position = frame.position.expect("a frame without a timestamp");
                frames.push((Instant::now(), position, frame.width, frame.height));
            }
            if events.try_recv() == Ok(Event::Ended) || Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(frames.len() >= 5, "only {} frames", frames.len());
        assert!(frames.windows(2).all(|pair| pair[0].1 <= pair[1].1));
        let (_, _, width, height) = *frames.last().expect("frames");
        assert_eq!((width, height), (90, 160), "upright");
        // The video's own time and the clock agree.
        let first = frames.first().expect("frames");
        let last = frames.last().expect("frames");
        let shown = last.0.duration_since(first.0).as_secs_f64();
        let played = (last.1 - first.1).as_secs_f64();
        assert!(played > 0.5, "the clock did not move: {played} s");
        assert!(
            (0.7..1.5).contains(&(shown / played)),
            "{played} s of video took {shown} s"
        );
    }

    #[test]
    fn seeking_reports_when_it_finishes() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let player = Player::open(&fixture("clip.mp4"), false).expect("open");
        let mut seen = Vec::new();
        assert!(wait(&player, &mut seen, |seen| prepared(seen).is_some()));
        let info = prepared(&seen).expect("info");
        assert!(info.seekable && info.has_video);
        assert!(
            info.duration
                .is_some_and(|d| d > Duration::from_millis(1500))
        );
        assert!(player.seek(Duration::from_secs(1)));
        assert!(wait(&player, &mut seen, |seen| seen.contains(&Event::Seeked)));
    }

    #[test]
    fn large_frames_are_limited_with_even_sides_and_their_shape() {
        assert_eq!(limited_size(1920, 1080, 2560), None);
        assert_eq!(limited_size(2560, 1440, 2560), None);
        assert_eq!(limited_size(3840, 2160, 2560), Some((2560, 1440)));
        assert_eq!(limited_size(2160, 3840, 2560), Some((1440, 2560)));
        let (width, height) = limited_size(4001, 3001, 2560).expect("limited");
        assert!(width % 2 == 0 && height % 2 == 0);
        assert!(width.max(height) <= 2560);
    }
}
