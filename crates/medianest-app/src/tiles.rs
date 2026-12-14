//! Map tiles: fetched from OpenStreetMap only when online maps are on,
//! kept on disk, and decoded into memory for the map to draw.
//!
//! Like thumbnails, the queue holds only the tiles on screen now. Two
//! workers fetch, which is what the tile servers ask of applications, and a
//! tile on disk is used for a fortnight before it is fetched again.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use iced::widget::image::Handle;

use crate::thumbnails::Pixels;

/// The edge of a tile, in pixels.
pub const SIZE: f32 = 256.0;
/// The closest zoom level tiles exist for.
pub const MAX_ZOOM: u8 = 19;

const SERVER: &str = "https://tile.openstreetmap.org";
const WORKERS: usize = 2;
const BUDGET_BYTES: usize = 96 * 1024 * 1024;
const FRESH_FOR: Duration = Duration::from_secs(14 * 86_400);
/// Larger answers are not tiles.
const MAX_TILE_BYTES: u64 = 2 * 1024 * 1024;
/// No tile server sends a picture wider than this, so a header claiming more
/// is refused before any memory is set aside for it.
const MAX_TILE_EDGE: u32 = 512;
/// A tile that could not be had is asked for again after this long, so going
/// back online does not need a restart.
const RETRY_AFTER: Duration = Duration::from_secs(120);
/// The folder of kept tiles may grow to this before the oldest are removed.
const DISK_BUDGET_BYTES: u64 = 512 * 1024 * 1024;

/// One tile: its zoom level and position in that level's grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileId {
    pub zoom: u8,
    pub x: u32,
    pub y: u32,
}

impl TileId {
    /// The tile one level out that holds this one.
    #[must_use]
    pub fn parent(self) -> Option<Self> {
        (self.zoom > 0).then(|| Self {
            zoom: self.zoom - 1,
            x: self.x / 2,
            y: self.y / 2,
        })
    }

    fn path(self, root: &Path) -> PathBuf {
        root.join(self.zoom.to_string())
            .join(self.x.to_string())
            .join(format!("{}.png", self.y))
    }

    fn url(self) -> String {
        format!("{SERVER}/{}/{}/{}.png", self.zoom, self.x, self.y)
    }
}

/// A finished fetch, from a worker. No pixels when the tile could not be
/// had, as when offline.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub id: TileId,
    pub pixels: Option<Pixels>,
    /// Whether the pixels were darkened for the dark theme.
    pub dark: bool,
}

#[derive(Debug, Default)]
struct Queue {
    wanted: VecDeque<TileId>,
    closed: bool,
}

#[derive(Debug, Default)]
struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    /// Tiles are made dark as they are decoded, for the dark theme.
    dark: AtomicBool,
}

#[derive(Debug)]
struct Entry {
    handle: Handle,
    used: Cell<u64>,
}

/// The tiles in memory, and the workers that fetch more.
#[derive(Debug)]
pub struct Tiles {
    shared: Arc<Shared>,
    sender: async_channel::Sender<Loaded>,
    loaded: async_channel::Receiver<Loaded>,
    entries: HashMap<TileId, Entry>,
    clock: Cell<u64>,
    pending: RefCell<HashSet<TileId>>,
    /// Tiles that could not be had, and when.
    failed: HashMap<TileId, Instant>,
    /// The workers are started the first time tiles are wanted.
    started: Cell<bool>,
}

impl Default for Tiles {
    fn default() -> Self {
        let (sender, loaded) = async_channel::unbounded();
        Self {
            shared: Arc::default(),
            sender,
            loaded,
            entries: HashMap::new(),
            clock: Cell::new(0),
            pending: RefCell::default(),
            failed: HashMap::new(),
            started: Cell::new(false),
        }
    }
}

impl Tiles {
    /// Finished fetches, for the application to receive.
    #[must_use]
    pub fn loaded(&self) -> async_channel::Receiver<Loaded> {
        self.loaded.clone()
    }

    /// The tile, if in memory; drawing it keeps it there.
    #[must_use]
    pub fn get(&self, id: TileId) -> Option<&Handle> {
        let entry = self.entries.get(&id)?;
        let now = self.clock.get() + 1;
        self.clock.set(now);
        entry.used.set(now);
        Some(&entry.handle)
    }

    /// Replaces what is wanted with these tiles, most wanted first. Tiles
    /// queued for an earlier call and not started are forgotten, even when
    /// everything now wanted is already here.
    pub fn want(&self, ids: impl IntoIterator<Item = TileId>) {
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut pending = self.pending.borrow_mut();
        // Queued tiles are replaced by this call; only the ones a worker has
        // already taken are left alone.
        let queued: HashSet<TileId> = queue.wanted.drain(..).collect();
        pending.retain(|id| !queued.contains(id));
        let mut seen = HashSet::new();
        let wanted: VecDeque<TileId> = ids
            .into_iter()
            .filter(|id| {
                seen.insert(*id)
                    && !self.entries.contains_key(id)
                    && !self.failed_lately(*id)
                    && !pending.contains(id)
            })
            .collect();
        pending.extend(wanted.iter().copied());
        let any = !wanted.is_empty();
        queue.wanted = wanted;
        drop(pending);
        drop(queue);
        if any {
            self.start();
        }
        self.shared.ready.notify_all();
    }

    fn failed_lately(&self, id: TileId) -> bool {
        self.failed
            .get(&id)
            .is_some_and(|failed| failed.elapsed() < RETRY_AFTER)
    }

    /// Starts the workers the first time tiles are wanted.
    fn start(&self) {
        if self.started.replace(true) {
            return;
        }
        let Some(root) = dirs::cache_dir().map(|cache| cache.join("medianest").join("tiles"))
        else {
            tracing::warn!("no cache folder for map tiles");
            return;
        };
        let agent = crate::net::agent(Duration::from_secs(20));
        let pruned = root.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("tiles-prune".into())
            .spawn(move || prune(&pruned, DISK_BUDGET_BYTES))
        {
            tracing::warn!(%error, "could not start the tile cache cleanup");
        }
        for index in 0..WORKERS {
            let (shared, sender) = (Arc::clone(&self.shared), self.sender.clone());
            let (root, agent) = (root.clone(), agent.clone());
            if let Err(error) = std::thread::Builder::new()
                .name(format!("tiles-{index}"))
                .spawn(move || worker(&shared, &root, &agent, &sender))
            {
                tracing::error!(%error, "could not start a tile worker");
            }
        }
    }

    /// Switches the map between its light and dark look. Tiles made for the
    /// other look are dropped and fetched again, from disk once they have
    /// been downloaded.
    pub fn set_dark(&mut self, dark: bool) {
        if self.shared.dark.swap(dark, Ordering::Relaxed) == dark {
            return;
        }
        self.shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .wanted
            .clear();
        self.entries.clear();
        self.pending.get_mut().clear();
        self.failed.clear();
    }

    pub fn receive(&mut self, loaded: Loaded) {
        self.pending.get_mut().remove(&loaded.id);
        // Made for the look the map had before: asked for again, in the new.
        if loaded.dark != self.shared.dark.load(Ordering::Relaxed) {
            return;
        }
        match loaded.pixels {
            Some(pixels) => {
                let now = self.clock.get() + 1;
                self.clock.set(now);
                self.entries.insert(
                    loaded.id,
                    Entry {
                        handle: pixels.handle(),
                        used: Cell::new(now),
                    },
                );
                self.trim();
            }
            None => {
                self.failed.insert(loaded.id, Instant::now());
            }
        }
    }

    fn trim(&mut self) {
        let tile_bytes = (SIZE * SIZE * 4.0) as usize;
        let limit = BUDGET_BYTES / tile_bytes;
        if self.entries.len() <= limit {
            return;
        }
        let mut by_age: Vec<(u64, TileId)> = self
            .entries
            .iter()
            .map(|(id, entry)| (entry.used.get(), *id))
            .collect();
        by_age.sort_unstable();
        let excess = self.entries.len() - limit * 3 / 4;
        for (_, id) in by_age.into_iter().take(excess) {
            self.entries.remove(&id);
        }
    }
}

impl Drop for Tiles {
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
        // The workers end when they next look at the queue. A fetch under
        // way is not waited for: it may take as long as the network does, and
        // closing a library must not.
        self.shared.ready.notify_all();
    }
}

fn worker(
    shared: &Shared,
    root: &Path,
    agent: &ureq::Agent,
    sender: &async_channel::Sender<Loaded>,
) {
    loop {
        let id = {
            let mut queue = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if queue.closed {
                    return;
                }
                if let Some(id) = queue.wanted.pop_front() {
                    break id;
                }
                queue = shared
                    .ready
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let dark = shared.dark.load(Ordering::Relaxed);
        let pixels = fetch(id, root, agent, dark)
            .inspect_err(|error| tracing::debug!(?id, %error, "map tile unavailable"))
            .ok();
        if sender.send_blocking(Loaded { id, pixels, dark }).is_err() {
            return;
        }
    }
}

/// The tile from disk while fresh, else from the server, else from disk
/// however old.
fn fetch(id: TileId, root: &Path, agent: &ureq::Agent, dark: bool) -> std::io::Result<Pixels> {
    let decode = |bytes: &[u8]| {
        decode_png(bytes).map(|mut pixels| {
            if dark {
                darken(&mut pixels.rgba);
            }
            pixels
        })
    };
    let path = id.path(root);
    let age = std::fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok());
    if age.is_some_and(|age| age < FRESH_FOR)
        && let Ok(pixels) = std::fs::read(&path).and_then(|bytes| decode(&bytes))
    {
        return Ok(pixels);
    }
    match download(id, agent) {
        Ok(bytes) => {
            let pixels = decode(&bytes)?;
            store(&path, &bytes);
            Ok(pixels)
        }
        Err(error) => std::fs::read(&path)
            .and_then(|bytes| decode_png(&bytes))
            .map_err(|_| error),
    }
}

fn download(id: TileId, agent: &ureq::Agent) -> std::io::Result<Vec<u8>> {
    let mut response = agent.get(id.url()).call().map_err(std::io::Error::other)?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_TILE_BYTES)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Keeps a tile for next time. A tile that cannot be kept is fetched again
/// next time, so failing here only costs that.
fn store(path: &Path, bytes: &[u8]) {
    let Some(folder) = path.parent() else { return };
    let temporary = path.with_extension("part");
    let written = std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&temporary, bytes))
        .and_then(|()| std::fs::rename(&temporary, path));
    if let Err(error) = written {
        tracing::debug!(%error, path = %path.display(), "could not keep a map tile");
        let _ = std::fs::remove_file(&temporary);
    }
}

/// Removes the oldest kept tiles until the folder is within `budget` bytes.
/// Run once per session, away from the interface.
fn prune(root: &Path, budget: u64) {
    let mut tiles = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                tiles.push((modified, meta.len(), entry.path()));
            }
        }
    }
    let mut total: u64 = tiles.iter().map(|(_, size, _)| size).sum();
    tiles.sort_unstable();
    for (_, size, path) in tiles {
        if total <= budget {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

/// The map in the dark: every color inverted, then its hue turned half way
/// round, so water stays blue and parks green while the light ground and
/// white roads become dark ones. The usual way to darken a light map.
fn darken(rgba: &mut [u8]) {
    // Blacks are lifted to charcoal, close to the app's own dark surfaces.
    let (as_f32, to_u8) = (f32::from, |value: f32| {
        (value * 0.8 + 26.0).round().clamp(0.0, 255.0) as u8
    });
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let [r, g, b] = [255 - pixel[0], 255 - pixel[1], 255 - pixel[2]].map(as_f32);
        pixel[0] = to_u8(-0.574 * r + 1.430 * g + 0.144 * b);
        pixel[1] = to_u8(0.426 * r + 0.430 * g + 0.144 * b);
        pixel[2] = to_u8(0.426 * r + 1.430 * g - 0.856 * b);
    }
}

fn decode_png(bytes: &[u8]) -> std::io::Result<Pixels> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(std::io::Error::other)?;
    let header = reader.info();
    if header.width == 0
        || header.height == 0
        || header.width > MAX_TILE_EDGE
        || header.height > MAX_TILE_EDGE
    {
        return Err(std::io::Error::other("not the size of a tile"));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| std::io::Error::other("tile too large"))?;
    let mut buffer = vec![0; size];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(std::io::Error::other)?;
    buffer.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buffer,
        png::ColorType::Rgb => buffer
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => buffer
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[v, a]| [v, v, v, a])
            .collect(),
        png::ColorType::Grayscale => buffer.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        png::ColorType::Indexed => {
            return Err(std::io::Error::other("unexpanded palette"));
        }
    };
    Ok(Pixels {
        width: info.width,
        height: info.height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_lies_inside_its_parent() {
        let tile = TileId {
            zoom: 5,
            x: 17,
            y: 10,
        };
        assert_eq!(
            tile.parent(),
            Some(TileId {
                zoom: 4,
                x: 8,
                y: 5
            })
        );
        assert_eq!(
            TileId {
                zoom: 0,
                x: 0,
                y: 0
            }
            .parent(),
            None
        );
    }

    #[test]
    fn tiles_are_kept_by_zoom_column_and_row() {
        let tile = TileId {
            zoom: 3,
            x: 4,
            y: 2,
        };
        assert_eq!(tile.path(Path::new("/c")), Path::new("/c/3/4/2.png"));
        assert!(tile.url().ends_with("/3/4/2.png"));
    }

    fn tile(x: u32) -> TileId {
        TileId { zoom: 4, x, y: 3 }
    }

    /// Tiles whose workers are not started: only the bookkeeping runs.
    fn idle() -> Tiles {
        let tiles = Tiles::default();
        tiles.started.set(true);
        tiles
    }

    fn queued(tiles: &Tiles) -> Vec<TileId> {
        let queue = tiles.shared.queue.lock().expect("lock");
        queue.wanted.iter().copied().collect()
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer
            .write_image_data(&vec![200; (width * height * 4) as usize])
            .expect("data");
        writer.finish().expect("finish");
        bytes
    }

    #[test]
    fn a_new_demand_replaces_the_queue_even_when_it_asks_for_nothing_new() {
        let mut tiles = idle();
        tiles.want([tile(1), tile(2), tile(3)]);
        assert_eq!(queued(&tiles), vec![tile(1), tile(2), tile(3)]);

        tiles.want([tile(3), tile(4)]);
        assert_eq!(
            queued(&tiles),
            vec![tile(3), tile(4)],
            "the scrolled-away tiles are dropped"
        );

        // Everything wanted is in memory: the old queue must still go.
        tiles.receive(Loaded {
            id: tile(9),
            pixels: Some(Pixels {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
            }),
            dark: false,
        });
        tiles.want([tile(9)]);
        assert!(queued(&tiles).is_empty());
    }

    #[test]
    fn a_tile_being_fetched_is_not_asked_for_twice() {
        let tiles = idle();
        tiles.want([tile(1), tile(2)]);
        // A worker takes the first.
        let taken = tiles.shared.queue.lock().expect("lock").wanted.pop_front();
        assert_eq!(taken, Some(tile(1)));

        tiles.want([tile(1), tile(2), tile(3)]);
        assert_eq!(queued(&tiles), vec![tile(2), tile(3)]);
    }

    #[test]
    fn a_failed_tile_is_asked_for_again_only_after_a_while() {
        let mut tiles = idle();
        tiles.receive(Loaded {
            id: tile(1),
            pixels: None,
            dark: false,
        });
        tiles.want([tile(1)]);
        assert!(queued(&tiles).is_empty(), "not straight away");

        tiles.failed.insert(
            tile(1),
            Instant::now() - RETRY_AFTER - Duration::from_secs(1),
        );
        tiles.want([tile(1)]);
        assert_eq!(queued(&tiles), vec![tile(1)]);
    }

    #[test]
    fn pictures_that_are_not_the_size_of_a_tile_are_refused() {
        assert!(decode_png(&png(256, 256)).is_ok());
        assert!(decode_png(&png(MAX_TILE_EDGE + 1, 8)).is_err());
        assert!(decode_png(b"not a picture").is_err());
    }

    #[test]
    fn pruning_removes_the_oldest_tiles_first_and_stops_within_budget() {
        let dir = tempfile::tempdir().expect("tempdir");
        let old = dir.path().join("1/0/0.png");
        let new = dir.path().join("1/0/1.png");
        std::fs::create_dir_all(old.parent().unwrap()).expect("dir");
        std::fs::write(&old, [0; 100]).expect("write");
        std::fs::write(&new, [0; 100]).expect("write");
        let file = std::fs::File::options()
            .write(true)
            .open(&old)
            .expect("open");
        file.set_modified(SystemTime::now() - Duration::from_secs(3600))
            .expect("age");

        prune(dir.path(), 150);

        assert!(!old.exists());
        assert!(new.exists());
        prune(dir.path(), 150);
        assert!(new.exists(), "already within budget: nothing more goes");
    }

    #[test]
    fn a_light_map_turns_dark_and_keeps_its_colors_apart() {
        // The ground, the water and a road, as the map draws them.
        let mut pixels = [242, 239, 233, 255, 170, 211, 223, 128, 255, 255, 255, 255];
        darken(&mut pixels);
        let luma = |p: &[u8]| (u32::from(p[0]) * 3 + u32::from(p[1]) * 6 + u32::from(p[2])) / 10;
        assert!(luma(&pixels[0..4]) < 50, "the ground is dark: {pixels:?}");
        assert!(luma(&pixels[8..12]) < 30, "a white road is the darkest");
        assert!(pixels[6] > pixels[4], "water stays blue: {pixels:?}");
        assert_eq!(pixels[7], 128, "transparency is kept");
    }

    #[test]
    fn tiles_made_for_the_other_look_are_dropped_and_asked_for_again() {
        let mut tiles = idle();
        tiles.want([tile(1)]);
        tiles.set_dark(true);
        assert!(queued(&tiles).is_empty(), "the old queue goes");
        // A fetch that began before the switch arrives in the old look.
        tiles.receive(Loaded {
            id: tile(1),
            pixels: Some(Pixels {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
            }),
            dark: false,
        });
        assert!(tiles.get(tile(1)).is_none());
        tiles.want([tile(1)]);
        assert_eq!(queued(&tiles), vec![tile(1)]);
    }
}
