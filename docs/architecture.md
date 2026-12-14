# Architecture

MediaNest is a Cargo workspace of eight crates. Each layer depends only on
the ones below it.

```
medianest-app (iced)   medianest-cli
          \              /
        medianest-service             the running library
       /        |        \      \
 medianest-vault | medianest-media  medianest-vision
       \        |        /
        medianest-catalog
                |
        medianest-core
```

## medianest-core

Domain types shared by everything: identifiers, kinds and states,
`CaptureTime` (a local wall-clock time, an optional UTC offset, where the
date came from and how much to trust it), metadata, paths stored as raw
bytes, and the search language (`Query::parse`) used by the search bar
and the command line.

## medianest-catalog

The SQLite catalog. `Writer` owns the single writable connection; `Db` is a
read-only connection, pooled by the service. `View` (a scope, a query and a
sort order) compiles to SQL, so the timeline, search, counts
and the map all share one implementation. Full-text search uses FTS5.

## medianest-media

Everything about reading media files: sniffing formats by content, reading
EXIF, XMP and HEIF/MP4 boxes, dates from file names, decoding images (JPEG
XL in Rust; HEIC and AVIF with libheif), thumbnails and previews, average
colors and perceptual hashes, and offline reverse geocoding from a compact
GeoNames table compiled into the binary.

Videos are read by MediaNest's own MP4 and QuickTime parser where it can
(length, size, rotation, date, place, camera) and by GStreamer otherwise,
which also decodes their frames: thumbnails, hover filmstrips and playback
(`player.rs`, a pipeline that decodes into frames in memory, on the GPU
through `vapostproc` when that is available, and releases everything when
dropped). No external program is needed.

Decoding a file someone else wrote is the riskiest thing MediaNest does, so
HEIC, AVIF and video frames are decoded in a helper process (`worker.rs`):
MediaNest's own executable started with a flag. A malformed file can only
take the helper down, which is started again.

## medianest-vision

Recognizing what pictures show, on the CPU and in Rust alone. It runs a
SigLIP model (`google/siglip-base-patch16-224` from Hugging Face, in its
`model.safetensors` form) with Candle: picture and phrase vectors, its own
SentencePiece tokenizer, and the small amount of statistics tags need
(`tags.rs`). It knows nothing about libraries; the service feeds it
thumbnails and phrases and stores what comes back. It also holds the list
of tags suggested when recognition is first set up (`data/tags.txt`).

## medianest-vault

The only code that changes files. It creates and opens libraries, takes the
single-writer lock, imports with journaled and verified copies, removes
originals after approval, moves deleted items to the system trash and back,
scans and watches linked folders, verifies files, backs up the catalog, and
recovers interrupted operations. Its tests inject a crash at every
checkpoint and check that recovery always ends in a correct state.

What differs between Linux and Windows (identifying a file, opening it
without following links, renaming without replacing, making directory
changes durable) is in `platform.rs`; the rest is written once. A library
belongs to the system that created it and is refused on the other.

Invariants the vault keeps, and what it cannot promise:

- **An original is destroyed in one function, `remove_aside`.** It runs only
  for the file that was set aside, and only after the library's copy has been
  read again (or still has the stamp it had when this operation read it). A
  move finishing, the user approving and crash recovery all end there. If
  either check fails the original goes back under its own name; if that name
  is taken it stays aside and a review says where it is.
- **A catalog record is a claim.** Whether the library holds some content is
  decided by looking at the managed copy (`intact_copy`): missing files are
  marked missing, files with other bytes changed. A file is never catalogued
  under an asset whose record merely occupied its name.
- **No rename replaces.** One kernel operation checks and renames
  (`RENAME_NOREPLACE`, `MoveFileExW` without the replace flag) or, where a
  Linux filesystem lacks it, a hard link followed by removing the old name.
  A crash in between leaves two names for one file, which recovery finishes
  by its journaled identity. A Linux filesystem that
  can do neither (some FAT mounts) refuses the import.
- **Not guaranteed:** another program that changes a file between our check
  and our next step. Stamps (device, inode, size, times) and content hashes
  narrow that to reads and writes in the same instant, and every destructive
  step re-checks them, but no filesystem lets a program lock out the others.
  Network filesystems are refused for libraries for the same reason.

### Not yet run on Windows

The Windows side of `platform.rs` is compiled and linted from Linux but has
never been executed. Before relying on moves there, on a throwaway NTFS
library, check that:

- a no-replace rename onto an existing name fails with `AlreadyExists` and
  leaves both files alone, including when two imports race for one name;
- a move of a file with a second hard link, one on another volume, and one
  held open by another program all end in a verified copy and a removed or
  kept original, never a lost one;
- importing into an exFAT or FAT32 library works (the rename needs no hard
  link there) and a path over 260 characters, a Unicode name and a junction
  inside a linked folder behave as on Linux;
- `cargo test -p medianest-vault` passes, in particular the crash-at-every-
  checkpoint suite.

## medianest-service

A `Library` is an open library for the length of a session: the lock, the
writer behind a mutex, a pool of readers, a worker pool, background jobs
(foreground jobs such as imports, and background ones such as hashing and
verification that yield to them), the thumbnailer, folder watching and
scheduled maintenance. Interfaces call blocking methods through
`Library::run`, which returns an awaitable task, and listen to change events.

Understanding the library also lives here, and only runs when **Understand
my library** is on:

- `moments.rs` is pure computation: it splits photos into moments where a
  pause is long next to the pauses around it (the rule of Platt and others'
  PhotoTOC) or the place jumps, finds home from where photos were taken on the most days,
  and gathers moments far from home into trips. It takes about 50 ms for
  100,000 photos.
- `understanding.rs` runs it as one background job, "Getting to know your
  library", which first sorts every item by source (camera, chats,
  screenshot, download, scan; see `medianest-media/src/source.rs`). After
  that, catalog triggers record the capture times of items that are added,
  changed or removed, and a watcher waits for two quiet seconds without
  foreground work before regrouping only the days around them. Moments and
  trips keep their ids across updates, so open pages stay where they are.
- `recognition.rs` looks at thumbnails with the model installed on this
  computer, if any, keeps the picture vectors in a file next to the thumbnail
  cache, and finds which tags each picture has. The tags it looks for are the
  tags that have phrases; what it finds is stored beside the tags the user
  chose, with a probability. A tag is a linear rule made
  from its phrases with the model's own scale and bias, refined by a small
  logistic regression when you mark pictures as showing it or not. On each
  picture a tag yields to a similar tag (one whose phrases point nearly
  the same way) that fits far better, which keeps a tabby cat from also
  being a zebra; and pictures of the same moment lend each other some of
  their probability.
  Recomputing every tag for 10,000 pictures is a matter of a second or
  two; looking at a picture for the first time costs about half a second of
  CPU.

## medianest-cli

A thin command-line front end over the service, with `--json` output.

## medianest-app

The application, written with iced, the same on Linux and Windows. It
follows iced's shape: state, messages that change it, and a view drawn from
it. `app.rs` switches between the welcome screen and an open library;
`library.rs` owns the open library: the page stack, the viewer, the
selection, undo and the notes at the bottom.

- `theme.rs` is the design system: colors for light and dark, the type
  scale, spacing and radii. Every page takes its look from there, and
  `widgets.rs`, `card.rs` and `menu.rs` are the pieces they share.
- `grid/` is the photo grid: one custom widget that lays out and draws every
  tile instead of creating a widget per photo. Layout is pure computation,
  tested separately, and takes a few milliseconds for 100,000 items.
- `thumbnails.rs` decodes thumbnails on worker threads. A page says what it
  shows, nearest first, and each call replaces the last: what is on screen
  is protected from eviction, what was queued for a view that is gone is
  dropped, and a demand beyond the memory budget is cut at the budget. A
  decoded picture is uploaded to the graphics card before it is shown, and
  the upload is held while it is on screen, because iced forgets every image
  not drawn in the last frame and draws nothing for large ones until they
  have been uploaded. A rewritten thumbnail replaces the old picture in one
  step. Hovering a video shows frames from its cached filmstrip, fetched one
  at a time for the tile the pointer rests on.
- `viewer/` shows one item at a time: a zoomable picture that starts from
  the grid thumbnail, sharpens to a cached preview, and loads the full
  resolution only when zoomed in; videos and Live Photos; a slideshow; and
  the information panel, where the date, rating, caption and tags change.
- `pages/` holds the pages: Home (`home.rs`, the moments of the library by
  year, placed by `river.rs`: pure layout, so the page knows from the scroll
  offset which cards are in view), the Gallery (`timeline.rs`, which also lists the trash, a tag or a
  search), Places (over `map.rs`, which draws OpenStreetMap tiles from
  `tiles.rs` when online maps are on, and a plain map otherwise), Tags,
  Folders, Review, Similar, Library Health and Preferences. `dialogs/` holds
  the import, date, tag, export, folder, recognition and review dialogs.
- `inert.rs` keeps a page's state while a dialog is open over it, and
  `escape.rs` closes a dialog on Escape even while one of its fields has
  the keyboard.
- `net.rs` is the only way MediaNest talks to the network: map tiles, and
  the recognition model, which `model.rs` downloads once.
- `system.rs` opens files in other applications and shows them in the file
  manager.
- All library work runs off the interface thread, through `Library::run`
  and `work.rs`; the interface reacts to the service's change events, and a
  page reloads once the library has been quiet for a moment, not once per
  event. An answer carries the identity of what asked for it (the opening of
  the library, the page, the viewer's item) and is dropped if that is gone,
  so a late answer never lands in a library or viewer opened since.

## Performance budget

With 100,000 items (see `crates/medianest-catalog/tests/scale.rs`), on an
ordinary laptop: loading the whole timeline takes about 150 ms, searches
30–50 ms, statistics and map points under 150 ms, and the grid scrolls
without dropping frames. Grouping 100,000 photos into moments takes about
50 ms and storing them about a second.
