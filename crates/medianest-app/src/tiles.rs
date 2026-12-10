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
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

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
    /// Tiles that could not be had, not asked for again this session.
    failed: HashSet<TileId>,
    threads: RefCell<Vec<std::thread::JoinHandle<()>>>,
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
            failed: HashSet::new(),
            threads: RefCell::default(),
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

    /// Replaces what is wanted with these tiles, most wanted first.
    pub fn want(&self, ids: impl IntoIterator<Item = TileId>) {
        let pending = self.pending.borrow();
        let wanted: VecDeque<TileId> = ids
            .into_iter()
            .filter(|id| {
                !self.entries.contains_key(id) && !self.failed.contains(id) && !pending.contains(id)
            })
            .collect();
        drop(pending);
        if wanted.is_empty() {
            return;
        }
        self.start();
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for id in queue.wanted.drain(..) {
            self.pending.borrow_mut().remove(&id);
        }
        self.pending.borrow_mut().extend(wanted.iter().copied());
        queue.wanted = wanted;
        self.shared.ready.notify_all();
    }

    /// Starts the workers the first time tiles are wanted.
    fn start(&self) {
        let mut threads = self.threads.borrow_mut();
        if !threads.is_empty() {
            return;
        }
        let Some(root) = dirs::cache_dir().map(|cache| cache.join("medianest").join("tiles"))
        else {
            tracing::warn!("no cache folder for map tiles");
            return;
        };
        let agent = crate::net::agent(Duration::from_secs(20));
        threads.extend((0..WORKERS).filter_map(|index| {
            let (shared, sender) = (Arc::clone(&self.shared), self.sender.clone());
            let (root, agent) = (root.clone(), agent.clone());
            std::thread::Builder::new()
                .name(format!("tiles-{index}"))
                .spawn(move || worker(&shared, &root, &agent, &sender))
                .inspect_err(|error| tracing::error!(%error, "could not start a tile worker"))
                .ok()
        }));
    }

    pub fn receive(&mut self, loaded: Loaded) {
        self.pending.get_mut().remove(&loaded.id);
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
                self.failed.insert(loaded.id);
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
        self.shared.ready.notify_all();
        for thread in self.threads.get_mut().drain(..) {
            if thread.join().is_err() {
                tracing::error!("a tile worker panicked");
            }
        }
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
        let pixels = fetch(id, root, agent)
            .inspect_err(|error| tracing::debug!(?id, %error, "map tile unavailable"))
            .ok();
        if sender.send_blocking(Loaded { id, pixels }).is_err() {
            return;
        }
    }
}

/// The tile from disk while fresh, else from the server, else from disk
/// however old.
fn fetch(id: TileId, root: &Path, agent: &ureq::Agent) -> std::io::Result<Pixels> {
    let path = id.path(root);
    let age = std::fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok());
    if age.is_some_and(|age| age < FRESH_FOR)
        && let Ok(pixels) = std::fs::read(&path).and_then(|bytes| decode_png(&bytes))
    {
        return Ok(pixels);
    }
    match download(id, agent) {
        Ok(bytes) => {
            let pixels = decode_png(&bytes)?;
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

fn decode_png(bytes: &[u8]) -> std::io::Result<Pixels> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(std::io::Error::other)?;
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
}
