# Changelog

## Unreleased

- **Moments.** A new Moments page groups photos into moments by time and
  place, finds home from where photos were taken on the most days, and
  gathers days far from home into trips, shown as cards. Moments are named
  by place and time of day, such as *Saturday evening* or *Isfahan ·
  Tuesday*. Everything is computed on this computer, first in a background
  job ("Getting to know your library") and then only for the days that
  change.
- **On This Day** at the top of Photos brings back a trip or moment that
  started on today's date in an earlier year.
- Every item now records whose photo it is (camera, chats, screenshot,
  download or scan), judged from its original name and metadata; only
  photos of your own life go into moments. Search with `from:camera`,
  `from:chats` and so on; `is:trip`, `is:dayout`, `moment:` and `trip:`
  find the photos of trips, day outs and single moments.
- **Labels.** With a recognition model installed (SigLIP, which runs on the
  CPU in Rust), MediaNest finds what photos show from a list of labels you
  can edit, each described by phrases. Confirm or reject a label in the
  information panel and the label learns from it; photos of one moment help
  each other. Search with `label:cat` or just `cat`. Nothing leaves the
  computer, and without a model nothing changes.
- **Understand my library** in Preferences turns moments, On This Day and
  labels on or off.
- `medianest-cli moments [--trips] [--year N]`, `moments rebuild`,
  `home [show|set|auto]` and `labels` (list, add, edit, remove, confirm,
  reject, suggested, model, status, update). `show` lists labels.
- The catalog moves to schema version 2. Libraries are upgraded when they
  are opened and cannot be opened by 1.0.0 afterwards.
- Fix crashes with "Too many open files" after browsing many videos. Videos
  now play through MediaNest's own GStreamer player; GTK's built-in media
  backend leaked about 20 file descriptors and 12 threads for every video
  opened, even when it was only paused. Opening 40 videos now leaves the
  descriptor count unchanged and closing the viewer returns it to its start.
  Rotated phone videos play upright, very large frames are scaled down, and
  the GPU decodes, scales and converts them when VA-API is available (4K
  10-bit HEVC plays several times faster than on the CPU).
- MediaNest watches its own open-file count. Near the limit it says so, stops
  opening videos and offers to quit cleanly, instead of being aborted.
- Rest the pointer on a video in the grid and move it across the tile to scrub
  through frames of the video, with a bar showing the position. The frames are
  made once by `ffmpeg` and cached with the previews; nothing is played.
- Move removes each original as soon as its copy is verified, instead of
  keeping every original until you approve removal. Originals that changed
  or cannot be removed safely are kept and shown in Review.
- Move on the library's own disk is a rename: nothing is copied and no extra
  space is needed. It is verified by file identity and undone if the catalog
  cannot be updated; files with other hard links are copied instead.
- Imports check free space before starting (keeping 512 MB in reserve), show
  the shortfall in the import dialog and the CLI, and stop with one message
  when a disk fills up instead of failing every remaining file.
- Faster imports: fewer journal commits and folder flushes per photo, about
  30% quicker for many small files on an SSD, and the verification re-read
  asks the kernel to skip its page cache.

## 1.0.0 — 2026-10-11

First release of the rewritten MediaNest.

- A GTK 4 and libadwaita application with a fast photo timeline, viewer,
  albums and smart albums, tags, places, folders, a review inbox, library
  health, import, export and preferences.
- Journaled, verified imports that never modify or overwrite files, with
  crash recovery at every step.
- Linked folders that are watched instead of copied.
- HEIC, AVIF, JPEG XL, RAW previews, videos, Live Photos and motion photos.
- Offline place names, periodic verification and catalog backups.
- `medianest-cli` for the command line.
