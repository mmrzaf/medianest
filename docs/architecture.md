# Architecture

MediaNest is a Cargo workspace of eight crates. Each layer depends only on
the ones below it.

```
medianest-app (GTK)    medianest-cli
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
EXIF, XMP and HEIF/MP4 boxes, dates from file names, `ffprobe` for videos,
decoding images (with HEIC and AVIF decoded in a helper process so a
malformed file cannot take the application down), thumbnails and previews,
average colors and perceptual hashes, and offline reverse geocoding from a
compact GeoNames table compiled into the binary.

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

The GNOME application, written in Rust with GTK 4 and libadwaita, without
Blueprint or UI files.

- `grid/` is the photo grid: one custom widget that lays out and draws every
  tile with GTK snapshots instead of creating a widget per photo. Layout is
  pure computation, tested separately, and takes a few milliseconds for
  100,000 items. Thumbnails are decoded on worker threads; only what is on
  screen (and a screen ahead) is queued, and textures are kept within a
  memory budget. Hovering a video scrubs through a cached filmstrip
  (`filmstrips.rs`): one strip is fetched at a time, for the tile the pointer
  rested on, and no video is decoded for it.
- `viewer/` shows one item at a time: a zoomable image that starts from the
  grid thumbnail, sharpens to a cached preview, and loads the full
  resolution only when zoomed in; videos; Live Photos; and the information
  panel.
- `player/` plays videos. `pipeline.rs` is a GStreamer pipeline that decodes
  to frames in memory and releases everything when dropped (a test opens and
  drops videos repeatedly and checks that no descriptors are left behind);
  it decodes on the GPU through `vapostproc` when that is available and on the
  CPU otherwise; `stream.rs` presents it as a `gtk::MediaStream`, so `gtk::Video` supplies
  the controls. GTK's own GStreamer media backend is deliberately not used:
  it leaks descriptors and threads for every file it opens. `resources.rs`
  watches the process's descriptor count and stops playback near the limit.
- `pages/` holds the pages: Home (`river.rs`, the moments of the library by
  year), the Gallery (`timeline.rs`, which also lists the trash or a tag),
  Places, Tags, Folders, Review and Library Health.
  `chrome.rs` is the import button and main menu of Home, `frame.rs` the
  header, width and empty state every page shares, and `tile.rs` the picture
  card of Home and Tags. `dialogs/` holds the import, date, tag, export,
  recognition (which also downloads the model, with libsoup) and
  preferences dialogs.
- All library work runs off the main thread; the interface reacts to the
  service's change events.

## Performance budget

With 100,000 items (see `crates/medianest-catalog/tests/scale.rs`), on an
ordinary laptop: loading the whole timeline takes about 150 ms, searches
30–50 ms, statistics and map points under 150 ms, and the grid scrolls
without dropping frames. Grouping 100,000 photos into moments takes about
50 ms and storing them about a second.
