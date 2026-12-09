//! Thumbnails in memory, ready to draw, and the hover filmstrips of videos.
//!
//! Decoding happens on worker threads. The queue holds only what is wanted
//! now, the tiles on screen, so fast scrolling never builds a backlog.
//! Thumbnails are decoded at the size they are drawn: a JPEG decodes at a
//! half, a quarter or an eighth of its size for almost nothing, and small
//! tiles then take a fraction of the memory. Decoded thumbnails are kept up
//! to a memory budget; the least recently drawn go first. Thumbnails not
//! made yet are asked of the library, which announces them when written.
//!
//! A filmstrip is a few frames of a video, shown as the pointer moves across
//! its tile. One is fetched at a time, for the tile the pointer is on, so
//! sweeping across the grid never queues work behind the library's other
//! tasks.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::BufReader;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use iced::Task;
use iced::widget::image::Handle;
use iced_runtime::image::{Allocation, allocate};
use medianest_service::Library;
use medianest_service::core::{AssetId, AssetUuid};
use medianest_service::media::FILMSTRIP_FRAMES;

const WORKERS: usize = 3;
/// For [`Thumbnails::want`]: the whole thumbnail, as the viewer shows it
/// while the preview loads.
pub const WHOLE: f32 = f32::INFINITY;
/// A picture cropped to fill a box needs its longer side up to this many
/// times the box's: the shape of the widest common photo, 16:9.
pub const WIDEST: f32 = 16.0 / 9.0;
const BUDGET_BYTES: usize = 160 * 1024 * 1024;
/// Filmstrips kept decoded. Each is eight frames, up to about 8 MB; the
/// rest come back from the cache on disk in a few milliseconds.
const STRIPS_KEPT: usize = 3;
/// How long a video whose strip failed is left alone, so an unplugged drive
/// or a busy moment does not keep it out all session.
const STRIP_RETRY: Duration = Duration::from_secs(60);

/// Decoded pixels, packed RGBA.
#[derive(Clone, Debug)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    #[must_use]
    pub fn handle(self) -> Handle {
        Handle::from_rgba(self.width, self.height, self.rgba)
    }
}

/// Uploads a decoded picture before it is shown. iced uploads large images
/// in the background and draws nothing until they arrive; a picture made
/// ready first is whole on its first frame, and stays on the GPU while the
/// allocation is held.
pub fn ready_to_draw(decoded: Task<Result<Handle, String>>) -> Task<Result<Allocation, String>> {
    decoded.then(|decoded| match decoded {
        Ok(handle) => {
            allocate(handle).map(|allocated| allocated.map_err(|error| error.to_string()))
        }
        Err(error) => Task::done(Err(error)),
    })
}

/// Decodes a JPEG written by the thumbnail cache.
pub fn decode_jpeg(path: &Path) -> std::io::Result<Pixels> {
    decode_scaled(path, u32::MAX).map(|(pixels, _)| pixels)
}

/// Decodes a JPEG at the smallest of its whole, half, quarter or eighth
/// size whose longer side is at least `edge` pixels. Also says whether it
/// was decoded whole, which no larger `edge` can improve on.
fn decode_scaled(path: &Path, edge: u32) -> std::io::Result<(Pixels, bool)> {
    let file = std::fs::File::open(path)?;
    let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(file));
    decoder.read_info().map_err(std::io::Error::other)?;
    let header = decoder
        .info()
        .ok_or_else(|| std::io::Error::other("no image information"))?;
    let (width, height) = (u32::from(header.width), u32::from(header.height));
    let divisor = [8, 4, 2]
        .into_iter()
        .find(|divisor| width.max(height).div_ceil(*divisor) >= edge)
        .unwrap_or(1);
    let whole = divisor == 1;
    if !whole {
        let side = |length: u32| u16::try_from(length.div_ceil(divisor)).unwrap_or(u16::MAX);
        decoder
            .scale(side(width), side(height))
            .map_err(std::io::Error::other)?;
    }
    let data = decoder.decode().map_err(std::io::Error::other)?;
    let info = decoder
        .info()
        .ok_or_else(|| std::io::Error::other("no image information"))?;
    let rgba = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        jpeg_decoder::PixelFormat::L8 => data.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        jpeg_decoder::PixelFormat::L16 => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[high, _]| [high, high, high, 255])
            .collect(),
        jpeg_decoder::PixelFormat::CMYK32 => data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[c, m, y, k]| {
                let k = 255 - u16::from(k);
                let channel = |v: u8| u8::try_from((255 - u16::from(v)) * k / 255).unwrap_or(0);
                [channel(c), channel(m), channel(y), 255]
            })
            .collect(),
    };
    Ok((
        Pixels {
            width: u32::from(info.width),
            height: u32::from(info.height),
            rgba,
        },
        whole,
    ))
}

/// A finished decode, from a worker.
#[derive(Clone, Debug)]
pub enum Loaded {
    /// Decoded, and whether whole: see [`decode_scaled`].
    Ready(AssetUuid, Pixels, bool),
    /// The library has no thumbnail for it yet and was asked for one.
    Requested(AssetId, AssetUuid),
    /// A video's filmstrip, as frames in playback order.
    Strip(AssetUuid, Result<Vec<Pixels>, String>),
}

#[derive(Debug, Default)]
struct Strips {
    /// Least recently drawn first.
    kept: VecDeque<(AssetUuid, Vec<Handle>)>,
    fetching: Option<AssetUuid>,
    /// Wanted while another was being fetched.
    next: Option<(AssetId, AssetUuid)>,
    failed: HashMap<AssetUuid, Instant>,
}

#[derive(Debug, Default)]
struct Queue {
    wanted: VecDeque<Wanted>,
    closed: bool,
}

/// A thumbnail to decode with its longer side at least `edge` pixels.
#[derive(Clone, Copy, Debug)]
struct Wanted {
    id: AssetId,
    uuid: AssetUuid,
    edge: u32,
}

#[derive(Debug, Default)]
struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
}

#[derive(Debug)]
struct Entry {
    handle: Handle,
    bytes: usize,
    used: Cell<u64>,
    /// The longer side as decoded, and whether it is the whole thumbnail.
    edge: u32,
    whole: bool,
}

impl Entry {
    fn covers(&self, edge: u32) -> bool {
        self.whole || self.edge >= edge
    }
}

/// The thumbnails of one library.
#[derive(Debug)]
pub struct Thumbnails {
    shared: Arc<Shared>,
    loaded: async_channel::Receiver<Loaded>,
    entries: HashMap<AssetUuid, Entry>,
    bytes: usize,
    clock: Cell<u64>,
    /// Asked for and not back yet, so they are not asked for again.
    pending: RefCell<HashSet<AssetUuid>>,
    /// Asked of the library, which names them by id when it gives up.
    requested: HashMap<AssetId, AssetUuid>,
    failed: HashSet<AssetUuid>,
    /// Rewritten by the library since they were decoded: shown until the
    /// new one is ready, so a tile never goes blank in between.
    stale: RefCell<HashSet<AssetUuid>>,
    /// Device pixels per logical pixel of the window.
    scale: f32,
    threads: Vec<std::thread::JoinHandle<()>>,
    library: Library,
    sender: async_channel::Sender<Loaded>,
    strips: RefCell<Strips>,
}

impl Thumbnails {
    #[must_use]
    pub fn new(library: &Library) -> Self {
        let shared = Arc::new(Shared::default());
        let (sender, loaded) = async_channel::unbounded();
        let threads = (0..WORKERS)
            .filter_map(|index| {
                let shared = Arc::clone(&shared);
                let sender = sender.clone();
                let library = library.clone();
                std::thread::Builder::new()
                    .name(format!("thumbnails-{index}"))
                    .spawn(move || worker(&shared, &library, &sender))
                    .inspect_err(
                        |error| tracing::error!(%error, "could not start a thumbnail worker"),
                    )
                    .ok()
            })
            .collect();
        Self {
            shared,
            loaded,
            entries: HashMap::new(),
            bytes: 0,
            clock: Cell::new(0),
            pending: RefCell::default(),
            requested: HashMap::new(),
            failed: HashSet::new(),
            stale: RefCell::default(),
            scale: 1.0,
            threads,
            library: library.clone(),
            sender,
            strips: RefCell::default(),
        }
    }

    /// Frame `frame` of a video's filmstrip, if decoded; otherwise the strip
    /// is fetched, and the grid drawn again when it arrives.
    #[must_use]
    pub fn filmstrip_frame(&self, id: AssetId, uuid: AssetUuid, frame: usize) -> Option<Handle> {
        let mut strips = self.strips.borrow_mut();
        if let Some(position) = strips.kept.iter().position(|(kept, _)| *kept == uuid) {
            let strip = strips.kept.remove(position)?;
            let handle = strip
                .1
                .get(frame.min(strip.1.len().saturating_sub(1)))
                .cloned();
            strips.kept.push_back(strip);
            return handle;
        }
        if strips
            .failed
            .get(&uuid)
            .is_some_and(|at| at.elapsed() < STRIP_RETRY)
        {
            return None;
        }
        match strips.fetching {
            None => fetch_strip(&self.library, &self.sender, &mut strips, id, uuid),
            Some(fetching) if fetching != uuid => strips.next = Some((id, uuid)),
            Some(_) => {}
        }
        None
    }

    /// Finished decodes, for the application to receive.
    #[must_use]
    pub fn loaded(&self) -> async_channel::Receiver<Loaded> {
        self.loaded.clone()
    }

    fn tick(&self) -> u64 {
        let now = self.clock.get() + 1;
        self.clock.set(now);
        now
    }

    /// The thumbnail, if decoded; drawing it keeps it in memory.
    #[must_use]
    pub fn get(&self, uuid: AssetUuid) -> Option<&Handle> {
        let entry = self.entries.get(&uuid)?;
        entry.used.set(self.tick());
        Some(&entry.handle)
    }

    #[must_use]
    pub fn is_failed(&self, uuid: AssetUuid) -> bool {
        self.failed.contains(&uuid)
    }

    /// The window's device pixels per logical pixel, so thumbnails are
    /// decoded sharp on every screen.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale.max(1.0);
    }

    /// Replaces what is wanted with these items, nearest first, to be drawn
    /// with their longer side at most `edge` logical pixels. Items already
    /// decoded at that size or on their way are skipped.
    pub fn want(&self, edge: f32, items: impl IntoIterator<Item = (AssetId, AssetUuid)>) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let edge = (edge * self.scale).ceil().max(1.0) as u32;
        let pending = self.pending.borrow();
        let stale = self.stale.borrow();
        let wanted: VecDeque<Wanted> = items
            .into_iter()
            .filter(|(_, uuid)| {
                self.entries
                    .get(uuid)
                    .is_none_or(|entry| !entry.covers(edge) || stale.contains(uuid))
                    && !self.failed.contains(uuid)
                    && !pending.contains(uuid)
            })
            .map(|(id, uuid)| Wanted { id, uuid, edge })
            .collect();
        drop((pending, stale));
        if wanted.is_empty() {
            return;
        }
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // What was wanted before and not started is no longer on screen.
        for wanted in queue.wanted.drain(..) {
            self.pending.borrow_mut().remove(&wanted.uuid);
        }
        self.pending
            .borrow_mut()
            .extend(wanted.iter().map(|wanted| wanted.uuid));
        queue.wanted = wanted;
        self.shared.ready.notify_all();
    }

    /// Takes in a finished decode.
    pub fn receive(&mut self, loaded: Loaded) {
        match loaded {
            Loaded::Ready(uuid, pixels, whole) => {
                self.pending.get_mut().remove(&uuid);
                self.stale.get_mut().remove(&uuid);
                let bytes = pixels.rgba.len();
                let entry = Entry {
                    edge: pixels.width.max(pixels.height),
                    whole,
                    handle: pixels.handle(),
                    bytes,
                    used: Cell::new(self.tick()),
                };
                if let Some(old) = self.entries.insert(uuid, entry) {
                    self.bytes -= old.bytes;
                }
                self.bytes += bytes;
                self.trim();
            }
            // Still pending: the library announces the thumbnail when made.
            Loaded::Requested(id, uuid) => {
                self.requested.insert(id, uuid);
            }
            Loaded::Strip(uuid, frames) => {
                let strips = self.strips.get_mut();
                strips.fetching = None;
                match frames {
                    Ok(frames) => {
                        strips.kept.retain(|(kept, _)| *kept != uuid);
                        strips
                            .kept
                            .push_back((uuid, frames.into_iter().map(Pixels::handle).collect()));
                        while strips.kept.len() > STRIPS_KEPT {
                            strips.kept.pop_front();
                        }
                    }
                    Err(error) => {
                        tracing::debug!(%error, "no filmstrip");
                        strips.failed.insert(uuid, Instant::now());
                    }
                }
                if let Some((id, next)) = strips.next.take()
                    && next != uuid
                {
                    fetch_strip(&self.library, &self.sender, strips, id, next);
                }
            }
        }
    }

    fn trim(&mut self) {
        if self.bytes <= BUDGET_BYTES {
            return;
        }
        let mut by_age: Vec<(u64, AssetUuid)> = self
            .entries
            .iter()
            .map(|(uuid, entry)| (entry.used.get(), *uuid))
            .collect();
        by_age.sort_unstable();
        for (_, uuid) in by_age {
            if self.bytes <= BUDGET_BYTES * 3 / 4 {
                break;
            }
            if let Some(entry) = self.entries.remove(&uuid) {
                self.bytes -= entry.bytes;
                self.stale.get_mut().remove(&uuid);
            }
        }
    }

    /// The library wrote this thumbnail: decode it when next wanted.
    pub fn thumbnail_ready(&mut self, uuid: AssetUuid) {
        self.requested.retain(|_, requested| *requested != uuid);
        self.pending.get_mut().remove(&uuid);
        self.failed.remove(&uuid);
        if self.entries.contains_key(&uuid) {
            self.stale.get_mut().insert(uuid);
        }
    }

    /// The library could not make a thumbnail for this asset.
    pub fn thumbnail_failed(&mut self, id: AssetId) {
        if let Some(uuid) = self.requested.remove(&id) {
            self.pending.get_mut().remove(&uuid);
            self.failed.insert(uuid);
        }
    }
}

/// Starts fetching a video's filmstrip on the library's pool.
fn fetch_strip(
    library: &Library,
    sender: &async_channel::Sender<Loaded>,
    strips: &mut Strips,
    id: AssetId,
    uuid: AssetUuid,
) {
    strips.fetching = Some(uuid);
    let sender = sender.clone();
    // The pool runs it whether or not anyone waits for the answer.
    drop(library.run(move |library| {
        let frames = library
            .filmstrip(id)
            .map_err(|error| error.to_string())
            .and_then(|path| decode_jpeg(&path).map_err(|error| error.to_string()))
            .map(|strip| split_frames(&strip, FILMSTRIP_FRAMES));
        // The thumbnails may be gone; the strip is then moot.
        let _ = sender.send_blocking(Loaded::Strip(uuid, frames));
    }));
}

/// Cuts a strip of `count` frames side by side into the frames.
fn split_frames(strip: &Pixels, count: u32) -> Vec<Pixels> {
    let count = count.max(1);
    let width = strip.width / count;
    let row = strip.width as usize * 4;
    (0..count)
        .map(|index| {
            let start = (index * width) as usize * 4;
            let span = width as usize * 4;
            let rgba = strip
                .rgba
                .chunks_exact(row)
                .flat_map(|line| &line[start..start + span])
                .copied()
                .collect();
            Pixels {
                width,
                height: strip.height,
                rgba,
            }
        })
        .collect()
}

impl Drop for Thumbnails {
    fn drop(&mut self) {
        {
            let mut queue = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            queue.closed = true;
            queue.wanted.clear();
        }
        self.shared.ready.notify_all();
        for thread in self.threads.drain(..) {
            if thread.join().is_err() {
                tracing::error!("a thumbnail worker panicked");
            }
        }
    }
}

fn worker(shared: &Shared, library: &Library, sender: &async_channel::Sender<Loaded>) {
    loop {
        let Wanted { id, uuid, edge } = {
            let mut queue = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if queue.closed {
                    return;
                }
                if let Some(next) = queue.wanted.pop_front() {
                    break next;
                }
                queue = shared
                    .ready
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let path = library.thumbnail_path(uuid);
        let loaded = match decode_scaled(&path, edge) {
            Ok((pixels, whole)) => Loaded::Ready(uuid, pixels, whole),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::debug!(%error, path = %path.display(), "unreadable thumbnail");
                }
                library.request_thumbnails(&[id]);
                Loaded::Requested(id, uuid)
            }
        };
        if sender.send_blocking(loaded).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_splits_into_its_frames_in_order() {
        // Two frames of 2×1 pixels: red then blue.
        let strip = Pixels {
            width: 4,
            height: 1,
            rgba: vec![
                255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255,
            ],
        };
        let frames = split_frames(&strip, 2);
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0].width, frames[0].height), (2, 1));
        assert_eq!(frames[0].rgba, [255, 0, 0, 255, 255, 0, 0, 255]);
        assert_eq!(frames[1].rgba, [0, 0, 255, 255, 0, 0, 255, 255]);
    }
}
