//! Thumbnails in memory, ready to draw, and the hover filmstrips of videos.
//!
//! A page says what it shows with [`Thumbnails::want`], nearest first, and
//! that is the whole of its interest: each call replaces the last. The cache
//! reconciles it with what it has. What is on screen is protected from
//! eviction, so a picture in view is never decoded twice; what is queued and
//! no longer shown is dropped, so fast scrolling never builds a backlog; and
//! a demand larger than the memory budget is cut short at the budget, the
//! farthest items first, instead of evicting what the same screen draws.
//!
//! Thumbnails are decoded at the size they are drawn: a JPEG decodes at a
//! half, a quarter or an eighth of its size for almost nothing. A decoded
//! picture is uploaded to the graphics card before it is shown, and while it
//! is on screen that upload is held. iced otherwise forgets every image not
//! drawn in the last frame and uploads large ones in the background, drawing
//! nothing until they arrive. A replacement is likewise decoded and uploaded
//! first and takes the old picture's place in one step, so a tile never goes
//! blank in between.
//!
//! Thumbnails not made yet are asked of the library, which announces them
//! when written.
//!
//! A filmstrip is a few frames of a video, shown as the pointer moves across
//! its tile. One is fetched at a time, for the tile the pointer is on, so
//! sweeping across the grid never queues work behind the library's other
//! tasks.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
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
/// How long a thumbnail the library could not make is left alone.
const RETRY_AFTER: Duration = Duration::from_secs(300);
/// For [`Thumbnails::want`]: the whole thumbnail, as the viewer shows it
/// while the preview loads.
pub const WHOLE: f32 = f32::INFINITY;
/// A picture cropped to fill a box needs its longer side up to this many
/// times the box's: the shape of the widest common photo, 16:9.
pub const WIDEST: f32 = 16.0 / 9.0;
/// What the decoded pictures may take, in the application's memory. What is
/// on screen counts against it too, and is the last to go.
const BUDGET_BYTES: usize = 160 * 1024 * 1024;
/// The longer side of a typical stored thumbnail, to guess what a picture
/// not decoded yet will take.
const TYPICAL_EDGE: u32 = 640;
/// The most pictures one demand may name.
const MAX_DEMAND: usize = 600;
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
    /// Decoded at the given revision of the thumbnail, and whether whole:
    /// see [`decode_scaled`].
    Ready(AssetUuid, u32, Pixels, bool),
    /// The library has no thumbnail for it yet and was asked for one.
    /// The library was asked for this thumbnail, which was `version` when
    /// the worker looked.
    Requested(AssetId, AssetUuid, u32),
    /// A video's filmstrip, as frames in playback order.
    Strip(AssetUuid, Result<Vec<Pixels>, String>),
}

/// A decoded thumbnail that has been uploaded and is ready to be shown. Give
/// it to [`Thumbnails::install`].
#[derive(Clone, Debug)]
pub struct Prepared {
    uuid: AssetUuid,
    version: u32,
    edge: u32,
    whole: bool,
    bytes: usize,
    handle: Handle,
    /// `None` when the upload failed; the picture is then drawn from memory,
    /// as iced uploads it on first use.
    allocation: Option<Allocation>,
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

/// What the workers share: what is waiting to be decoded, and what a worker
/// has taken and not yet handed back.
#[derive(Debug, Default)]
struct Queue {
    wanted: VecDeque<Wanted>,
    decoding: HashMap<AssetUuid, AssetId>,
    closed: bool,
}

/// A thumbnail to decode with its longer side at least `edge` pixels.
#[derive(Clone, Copy, Debug)]
struct Wanted {
    id: AssetId,
    uuid: AssetUuid,
    edge: u32,
    /// Which write of the thumbnail this is for.
    version: u32,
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
    /// The longer side as decoded, and whether it is the whole thumbnail.
    edge: u32,
    whole: bool,
    /// The write of the thumbnail it was decoded from.
    version: u32,
}

impl Entry {
    fn covers(&self, edge: u32) -> bool {
        self.whole || self.edge >= edge
    }
}

/// Least recently wanted first, in logarithmic time per use.
#[derive(Debug, Default)]
struct Recency {
    clock: u64,
    at: HashMap<AssetUuid, u64>,
    order: BTreeMap<u64, AssetUuid>,
}

impl Recency {
    fn touch(&mut self, uuid: AssetUuid) {
        self.clock += 1;
        if let Some(before) = self.at.insert(uuid, self.clock) {
            self.order.remove(&before);
        }
        self.order.insert(self.clock, uuid);
    }

    fn forget(&mut self, uuid: AssetUuid) {
        if let Some(before) = self.at.remove(&uuid) {
            self.order.remove(&before);
        }
    }

    /// The least recently wanted picture that is not `protected`.
    fn oldest_unprotected(&self, protected: &HashSet<AssetUuid>) -> Option<AssetUuid> {
        self.order
            .values()
            .find(|uuid| !protected.contains(uuid))
            .copied()
    }
}

/// What a page asks for changes with every frame; this is what the cache
/// keeps of it between calls.
#[derive(Debug, Default)]
struct Demand {
    /// On screen now: kept in memory and uploaded.
    protected: HashSet<AssetUuid>,
    /// Decoded and being uploaded, so not asked for again meanwhile.
    preparing: HashSet<AssetUuid>,
    recency: Recency,
}

/// What the cache has done, for the diagnostics.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub decoded: u64,
    pub evicted: u64,
    /// Results dropped because the thumbnail was rewritten meanwhile.
    pub outdated: u64,
    pub upload_failures: u64,
    pub cached: usize,
    pub cached_bytes: usize,
    /// Pictures held on the graphics card.
    pub uploaded: usize,
    pub queued: usize,
}

/// The thumbnails of one library.
#[derive(Debug)]
pub struct Thumbnails {
    shared: Arc<Shared>,
    loaded: async_channel::Receiver<Loaded>,
    entries: HashMap<AssetUuid, Entry>,
    bytes: usize,
    demand: RefCell<Demand>,
    /// The uploads of the pictures on screen. Holding one keeps the picture
    /// on the graphics card; letting go frees it.
    held: RefCell<HashMap<AssetUuid, Allocation>>,
    /// Asked of the library, which names them by id when it gives up or when
    /// the thumbnail is written.
    awaiting: HashMap<AssetUuid, AssetId>,
    /// When the library gave up on each. They are asked for again after
    /// [`RETRY_AFTER`], in case what stopped it was temporary.
    failed: HashMap<AssetUuid, Instant>,
    /// Failures the library reported while a worker still had the asset, that
    /// is before the answer to its request arrived.
    failed_early: HashSet<AssetId>,
    /// How many times the library has written each thumbnail. A decode of an
    /// older write is dropped, and a picture decoded from one is replaced.
    versions: HashMap<AssetUuid, u32>,
    /// Device pixels per logical pixel of the window.
    scale: f32,
    library: Library,
    sender: async_channel::Sender<Loaded>,
    strips: RefCell<Strips>,
    stats: Stats,
}

impl Thumbnails {
    #[must_use]
    pub fn new(library: &Library) -> Self {
        Self::with_workers(library, WORKERS)
    }

    fn with_workers(library: &Library, workers: usize) -> Self {
        let shared = Arc::new(Shared::default());
        // Bounded, so that a window slow to take pictures in holds the workers
        // back instead of piling decoded pictures up in the channel.
        let (sender, loaded) = async_channel::bounded(workers.max(1) * 2);
        for index in 0..workers {
            let shared = Arc::clone(&shared);
            let sender = sender.clone();
            let library = library.clone();
            // The workers end on their own when the queue is closed, and are
            // not waited for: closing a library never waits on a decode.
            if let Err(error) = std::thread::Builder::new()
                .name(format!("thumbnails-{index}"))
                .spawn(move || worker(&shared, &library, &sender))
            {
                tracing::error!(%error, "could not start a thumbnail worker");
            }
        }
        Self {
            shared,
            loaded,
            entries: HashMap::new(),
            bytes: 0,
            demand: RefCell::default(),
            held: RefCell::default(),
            awaiting: HashMap::new(),
            failed: HashMap::new(),
            failed_early: HashSet::new(),
            versions: HashMap::new(),
            scale: 1.0,
            library: library.clone(),
            sender,
            strips: RefCell::default(),
            stats: Stats::default(),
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

    /// The thumbnail, if decoded.
    #[must_use]
    pub fn get(&self, uuid: AssetUuid) -> Option<&Handle> {
        Some(&self.entries.get(&uuid)?.handle)
    }

    #[must_use]
    pub fn is_failed(&self, uuid: AssetUuid) -> bool {
        self.has_failed(uuid)
    }

    fn has_failed(&self, uuid: AssetUuid) -> bool {
        self.failed
            .get(&uuid)
            .is_some_and(|at| at.elapsed() < RETRY_AFTER)
    }

    /// The window's device pixels per logical pixel, so thumbnails are
    /// decoded sharp on every screen.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale.max(1.0);
    }

    /// What the cache holds and has done.
    #[must_use]
    pub fn stats(&self) -> Stats {
        let queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Stats {
            cached: self.entries.len(),
            cached_bytes: self.bytes,
            uploaded: self.held.borrow().len(),
            queued: queue.wanted.len(),
            ..self.stats
        }
    }

    /// Says what is shown now: these items, nearest first, each with the
    /// longer side in logical pixels it is drawn at, or [`WHOLE`]. This
    /// replaces every earlier call. Items decoded at that size or on their
    /// way are left alone, and what was queued for an earlier call and not
    /// started is forgotten.
    pub fn want(&self, items: impl IntoIterator<Item = (AssetId, AssetUuid, f32)>) {
        let mut demand = self.demand.borrow_mut();
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let demand = &mut *demand;
        demand.protected.clear();
        let mut wanted = VecDeque::new();
        let mut room = BUDGET_BYTES;
        for (id, uuid, logical) in items.into_iter().take(MAX_DEMAND) {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let edge = (logical * self.scale).ceil().max(1.0) as u32;
            let entry = self.entries.get(&uuid);
            let cost = entry.map_or_else(|| estimate(edge), |entry| entry.bytes);
            // A screen that asks for more than the cache holds cannot have it
            // all at once: the nearest is served, and the rest waits.
            let Some(left) = room.checked_sub(cost) else {
                break;
            };
            room = left;
            demand.protected.insert(uuid);
            if entry.is_some() {
                demand.recency.touch(uuid);
            }
            let version = self.versions.get(&uuid).copied().unwrap_or(0);
            let current = entry.is_some_and(|entry| entry.covers(edge) && entry.version == version);
            if !current
                && !self.has_failed(uuid)
                && !self.awaiting.contains_key(&uuid)
                && !demand.preparing.contains(&uuid)
                && !queue.decoding.contains_key(&uuid)
            {
                wanted.push_back(Wanted {
                    id,
                    uuid,
                    edge,
                    version,
                });
            }
        }
        // Even an empty demand replaces the queue: nothing left on screen
        // wants decoding.
        let more = !wanted.is_empty();
        queue.wanted = wanted;
        drop(queue);
        self.held
            .borrow_mut()
            .retain(|uuid, _| demand.protected.contains(uuid));
        if more {
            self.shared.ready.notify_all();
        }
    }

    /// Takes in a finished decode. Decoded pictures are uploaded before they
    /// are shown: hand the result to [`Self::install`] when it arrives.
    pub fn receive(&mut self, loaded: Loaded) -> Task<Prepared> {
        match loaded {
            Loaded::Ready(uuid, version, pixels, whole) => {
                if let Some(id) = self.finished(uuid) {
                    self.failed_early.remove(&id);
                }
                self.stats.decoded += 1;
                if self.versions.get(&uuid).copied().unwrap_or(0) != version {
                    self.stats.outdated += 1;
                    return Task::none();
                }
                self.demand.get_mut().preparing.insert(uuid);
                let bytes = pixels.rgba.len();
                let edge = pixels.width.max(pixels.height);
                let handle = pixels.handle();
                let shown = handle.clone();
                allocate(handle.clone()).map(move |allocated| Prepared {
                    uuid,
                    version,
                    edge,
                    whole,
                    bytes,
                    handle: shown.clone(),
                    allocation: allocated
                        .inspect_err(
                            |error| tracing::debug!(%error, "could not upload a thumbnail"),
                        )
                        .ok(),
                })
            }
            // Still wanted: the library announces the thumbnail when made.
            Loaded::Requested(id, uuid, version) => {
                self.finished(uuid);
                if self.failed_early.remove(&id) {
                    self.failed.insert(uuid, Instant::now());
                } else if self.versions.get(&uuid).copied().unwrap_or(0) == version {
                    self.awaiting.insert(uuid, id);
                }
                // Otherwise the thumbnail was written while the answer was on
                // its way, and the next demand decodes it.
                Task::none()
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
                Task::none()
            }
        }
    }

    /// A worker is done with `uuid`.
    fn finished(&self, uuid: AssetUuid) -> Option<AssetId> {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .decoding
            .remove(&uuid)
    }

    /// Shows an uploaded picture in place of the one before it, if any, in
    /// one step.
    pub fn install(&mut self, prepared: Prepared) {
        let Prepared {
            uuid,
            version,
            edge,
            whole,
            bytes,
            handle,
            allocation,
        } = prepared;
        let demand = self.demand.get_mut();
        demand.preparing.remove(&uuid);
        if allocation.is_none() {
            self.stats.upload_failures += 1;
            if self.stats.upload_failures == 1 {
                // The picture is still shown, uploaded when first drawn, so
                // at worst a frame is late; the diagnostics count the rest.
                tracing::warn!("the graphics card refused an upload; pictures load when drawn");
            }
        }
        if self.versions.get(&uuid).copied().unwrap_or(0) != version {
            self.stats.outdated += 1;
            return;
        }
        let entry = Entry {
            handle,
            bytes,
            edge,
            whole,
            version,
        };
        if let Some(old) = self.entries.insert(uuid, entry) {
            self.bytes -= old.bytes;
        }
        self.bytes += bytes;
        demand.recency.touch(uuid);
        let held = self.held.get_mut();
        match allocation {
            Some(allocation) if demand.protected.contains(&uuid) => {
                held.insert(uuid, allocation);
            }
            _ => {
                held.remove(&uuid);
            }
        }
        self.trim();
    }

    /// Lets go of the least recently wanted pictures until the rest fit,
    /// never of one on screen.
    fn trim(&mut self) {
        let demand = self.demand.get_mut();
        while self.bytes > BUDGET_BYTES {
            let Some(uuid) = demand.recency.oldest_unprotected(&demand.protected) else {
                break;
            };
            demand.recency.forget(uuid);
            if let Some(entry) = self.entries.remove(&uuid) {
                self.bytes -= entry.bytes;
                self.stats.evicted += 1;
            }
        }
    }

    /// The library wrote this thumbnail: it is decoded again when next
    /// wanted, and the old picture stays until the new one is ready.
    pub fn thumbnail_ready(&mut self, uuid: AssetUuid) {
        self.awaiting.remove(&uuid);
        self.failed.remove(&uuid);
        *self.versions.entry(uuid).or_insert(0) += 1;
    }

    /// The library could not make a thumbnail for this asset.
    pub fn thumbnail_failed(&mut self, id: AssetId) {
        let waiting: Vec<AssetUuid> = self
            .awaiting
            .iter()
            .filter(|(_, awaited)| **awaited == id)
            .map(|(uuid, _)| *uuid)
            .collect();
        let early = waiting.is_empty()
            && self
                .shared
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .decoding
                .values()
                .any(|decoding| *decoding == id);
        if early {
            self.failed_early.insert(id);
        }
        for uuid in waiting {
            self.awaiting.remove(&uuid);
            self.failed.insert(uuid, Instant::now());
        }
    }
}

/// What a picture not decoded yet will probably take, at the widest shape a
/// thumbnail has.
fn estimate(edge: u32) -> usize {
    let long = u64::from(edge.min(TYPICAL_EDGE));
    usize::try_from(long * long * 9 / 16 * 4).unwrap_or(usize::MAX)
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
    }
}

fn worker(shared: &Shared, library: &Library, sender: &async_channel::Sender<Loaded>) {
    loop {
        let Wanted {
            id,
            uuid,
            edge,
            version,
        } = {
            let mut queue = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if queue.closed {
                    return;
                }
                if let Some(next) = queue.wanted.pop_front() {
                    queue.decoding.insert(next.uuid, next.id);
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
            Ok((pixels, whole)) => Loaded::Ready(uuid, version, pixels, whole),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::debug!(%error, path = %path.display(), "unreadable thumbnail");
                }
                library.request_thumbnails(&[id]);
                Loaded::Requested(id, uuid, version)
            }
        };
        if sender.send_blocking(loaded).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use medianest_service::Settings;

    use super::*;

    const MB: usize = 1024 * 1024;

    struct Cache {
        thumbnails: Thumbnails,
        _folder: tempfile::TempDir,
    }

    /// A cache with no workers, so what it queues stays queued.
    fn cache() -> Cache {
        let folder = tempfile::tempdir().expect("folder");
        let library =
            Library::create(&folder.path().join("library"), Settings::default()).expect("library");
        Cache {
            thumbnails: Thumbnails::with_workers(&library, 0),
            _folder: folder,
        }
    }

    fn item(id: i64) -> (AssetId, AssetUuid) {
        (AssetId(id), AssetUuid::new())
    }

    /// The items asked for, each drawn at `edge`.
    fn asked(
        items: impl IntoIterator<Item = (AssetId, AssetUuid)>,
        edge: f32,
    ) -> Vec<(AssetId, AssetUuid, f32)> {
        items
            .into_iter()
            .map(|(id, uuid)| (id, uuid, edge))
            .collect()
    }

    fn picture(uuid: AssetUuid, version: u32, bytes: usize) -> Prepared {
        Prepared {
            uuid,
            version,
            edge: 100,
            whole: true,
            bytes,
            handle: Handle::from_rgba(1, 1, vec![0; 4]),
            allocation: None,
        }
    }

    fn queued(cache: &Cache) -> Vec<AssetUuid> {
        let queue = cache.thumbnails.shared.queue.lock().expect("queue");
        queue.wanted.iter().map(|wanted| wanted.uuid).collect()
    }

    #[test]
    fn each_demand_replaces_the_queue_even_when_it_asks_for_nothing_new() {
        let cache = cache();
        let (a, b) = (item(1), item(2));
        cache.thumbnails.want(asked([a, b], 100.0));
        assert_eq!(queued(&cache), [a.1, b.1]);
        // What is still wanted stays; what is no longer shown goes.
        cache.thumbnails.want(asked([b], 100.0));
        assert_eq!(queued(&cache), [b.1]);
        cache.thumbnails.want(asked([], 100.0));
        assert!(queued(&cache).is_empty());
    }

    #[test]
    fn what_a_worker_has_taken_is_not_asked_for_again() {
        let cache = cache();
        let a = item(1);
        cache
            .thumbnails
            .shared
            .queue
            .lock()
            .expect("queue")
            .decoding
            .insert(a.1, a.0);
        cache.thumbnails.want(asked([a], 100.0));
        assert!(queued(&cache).is_empty());
    }

    #[test]
    fn a_demand_larger_than_the_budget_is_cut_at_the_budget() {
        let cache = cache();
        let items: Vec<_> = (0..MAX_DEMAND as i64).map(item).collect();
        cache
            .thumbnails
            .want(asked(items.clone(), TYPICAL_EDGE as f32));
        let fits = BUDGET_BYTES / estimate(TYPICAL_EDGE);
        assert!(fits < MAX_DEMAND);
        // The nearest are the ones served.
        assert_eq!(
            queued(&cache),
            items[..fits].iter().map(|item| item.1).collect::<Vec<_>>()
        );
    }

    #[test]
    fn pictures_on_screen_are_never_the_ones_let_go() {
        let mut cache = cache();
        let (a, b, c) = (item(1), item(2), item(3));
        cache.thumbnails.install(picture(a.1, 0, 70 * MB));
        cache.thumbnails.install(picture(b.1, 0, 70 * MB));
        // `a` is the least recently wanted, but `a` is what is shown.
        cache.thumbnails.want(asked([a], 100.0));
        cache.thumbnails.install(picture(c.1, 0, 70 * MB));
        assert!(cache.thumbnails.get(a.1).is_some());
        assert!(
            cache.thumbnails.get(b.1).is_none(),
            "the oldest unseen goes"
        );
        assert!(cache.thumbnails.get(c.1).is_some());
        assert_eq!(cache.thumbnails.stats().evicted, 1);
        assert_eq!(cache.thumbnails.stats().cached_bytes, 140 * MB);
    }

    #[test]
    fn a_rewritten_thumbnail_stays_until_its_replacement_is_installed() {
        let mut cache = cache();
        let a = item(1);
        cache.thumbnails.install(picture(a.1, 0, MB));
        let before = cache.thumbnails.get(a.1).expect("shown").id();
        cache.thumbnails.thumbnail_ready(a.1);
        cache.thumbnails.want(asked([a], 100.0));
        assert_eq!(queued(&cache), [a.1], "decoded again");
        assert_eq!(cache.thumbnails.get(a.1).expect("still shown").id(), before);

        // A decode of the write before is dropped, not shown.
        cache.thumbnails.install(picture(a.1, 0, MB));
        assert_eq!(cache.thumbnails.get(a.1).expect("still shown").id(), before);
        assert_eq!(cache.thumbnails.stats().outdated, 1);

        cache.thumbnails.install(picture(a.1, 1, 2 * MB));
        assert_ne!(cache.thumbnails.get(a.1).expect("replaced").id(), before);
        assert_eq!(cache.thumbnails.stats().cached_bytes, 2 * MB);
    }

    #[test]
    fn a_thumbnail_the_library_is_making_is_not_asked_for_again() {
        let mut cache = cache();
        let a = item(1);
        drop(cache.thumbnails.receive(Loaded::Requested(a.0, a.1, 0)));
        cache.thumbnails.want(asked([a], 100.0));
        assert!(queued(&cache).is_empty());
        cache.thumbnails.thumbnail_ready(a.1);
        cache.thumbnails.want(asked([a], 100.0));
        assert_eq!(queued(&cache), [a.1]);
    }

    /// What a worker does before it reports: it has the asset.
    fn taken(cache: &Cache, (id, uuid): (AssetId, AssetUuid)) {
        cache
            .thumbnails
            .shared
            .queue
            .lock()
            .expect("queue")
            .decoding
            .insert(uuid, id);
    }

    #[test]
    fn a_thumbnail_written_before_the_answer_arrives_is_not_waited_for() {
        let mut cache = cache();
        let a = item(1);
        taken(&cache, a);
        // The library's event overtakes the worker's report.
        cache.thumbnails.thumbnail_ready(a.1);
        drop(cache.thumbnails.receive(Loaded::Requested(a.0, a.1, 0)));
        cache.thumbnails.want(asked([a], 100.0));
        assert_eq!(queued(&cache), [a.1], "it is there to decode");
    }

    #[test]
    fn a_failure_reported_before_the_answer_arrives_still_counts() {
        let mut cache = cache();
        let a = item(1);
        taken(&cache, a);
        cache.thumbnails.thumbnail_failed(a.0);
        drop(cache.thumbnails.receive(Loaded::Requested(a.0, a.1, 0)));
        assert!(cache.thumbnails.is_failed(a.1));
        cache.thumbnails.want(asked([a], 100.0));
        assert!(queued(&cache).is_empty());
    }

    #[test]
    fn a_failure_is_tried_again_after_a_while() {
        let mut cache = cache();
        let a = item(1);
        drop(cache.thumbnails.receive(Loaded::Requested(a.0, a.1, 0)));
        cache.thumbnails.thumbnail_failed(a.0);
        let long_ago = Instant::now()
            .checked_sub(RETRY_AFTER + Duration::from_secs(1))
            .expect("a clock far enough from its start");
        cache.thumbnails.failed.insert(a.1, long_ago);
        cache.thumbnails.want(asked([a], 100.0));
        assert_eq!(queued(&cache), [a.1]);
    }

    #[test]
    fn a_thumbnail_the_library_gave_up_on_is_left_alone() {
        let mut cache = cache();
        let a = item(1);
        drop(cache.thumbnails.receive(Loaded::Requested(a.0, a.1, 0)));
        cache.thumbnails.thumbnail_failed(a.0);
        assert!(cache.thumbnails.is_failed(a.1));
        cache.thumbnails.want(asked([a], 100.0));
        assert!(queued(&cache).is_empty());
    }

    #[test]
    fn the_least_recently_wanted_is_found_in_order() {
        let mut recency = Recency::default();
        let (a, b, c) = (item(1).1, item(2).1, item(3).1);
        for uuid in [a, b, c] {
            recency.touch(uuid);
        }
        recency.touch(a);
        let none = HashSet::new();
        assert_eq!(recency.oldest_unprotected(&none), Some(b));
        assert_eq!(recency.oldest_unprotected(&HashSet::from([b])), Some(c));
        recency.forget(b);
        assert_eq!(recency.oldest_unprotected(&none), Some(c));
    }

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
