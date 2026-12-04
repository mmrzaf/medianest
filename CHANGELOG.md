# Changelog

## Unreleased

- **A new way around.** The sidebar is gone. MediaNest opens on **Home**: a
  cover from this day or a random trip or moment, then your moments by year as
  cards sized by importance, trips as mosaics. **Map** and **Gallery**
  buttons float in the corner; Tags, Folders, Review, Trash and Library
  Health are in the main menu, with a dot while Review has items. The
  Moments page is replaced by Home.
- Favorites, Videos and Recently Added are a switcher above the Gallery.
  Alt+1 opens Places, Alt+2 Tags, Ctrl+G the Gallery, Alt+Left goes back.
- Every page shares one header, width, empty state and card style, and the
  Gallery and Places look like Home: rounder tiles, large light headings
  and a floating list over the map.
- Places opens on where your photos are, follows the dark theme, and keeps
  its markers from overlapping.
- The information panel starts with tags, before the details and the map.
- **Moments.** A new Moments page groups photos into moments by time and
  place, finds home from where photos were taken on the most days, and
  gathers days far from home into trips, shown as cards. Photos form a
  moment until a pause is long next to the pauses around it, so a slow day
  and a busy party are each judged by their own rhythm. Moments with fewer
  than four photos stay out of Home. Moments are named by their place, such
  as *Isfahan*, else by what their photos mostly show, such as *Beach*, else
  by their day, such as *14 Aug*; every card shows its date and the hour it
  began, which tells moments of one day apart. The light (*night*, *sky*,
  *sunset*) never names a moment. Everything is computed on this computer,
  first in a background job ("Getting to know your library") and then only
  for the days that change.
- **On This Day** is the cover of Home when a trip or moment started on
  today's date in an earlier year.
- Every item now records whose photo it is (camera, chats, screenshot,
  download or scan), judged from its original name and metadata; only
  photos of your own life go into moments. Search with `from:camera`,
  `from:chats` and so on; `is:trip`, `is:dayout`, `moment:` and `trip:`
  find the photos of trips, day outs and single moments.
- **Every photo tagged.** Albums and labels are gone; there are only tags.
  A tag is a word on a photo that you chose or that MediaNest found by
  looking at the photo with a recognition model (SigLIP, which runs on the
  CPU in Rust, on this computer). MediaNest asks once to download the model,
  about 800 MB from Hugging Face, then tags every photo in the background and
  every new one as it arrives. Found tags appear at once, in search and on the
  **Tags** page, which shows each tag as a card with one of its photos and
  marks the ones MediaNest finds. Confirm or reject a tag in the information
  panel, or choose **Not This Tag** on a tag's page, and the tag learns from
  it; photos of one moment help each other. Add your own tag for MediaNest to
  look for with **+** on the **Tags** page. Search with `tag:cat` or just
  `cat`. Existing albums with photos become tags of the same name, and
  existing labels become tags that are looked for. Nothing but the model
  leaves the computer, and nothing is downloaded without asking.
- **Understand my library** in Preferences turns moments, On This Day and
  recognition on or off.
- `medianest-cli moments [--trips] [--year N]`, `moments rebuild`,
  `home [show|set|auto]`, `tag find` and `tag unfind` (have the model look
  for a tag), and `recognition` (status, suggested, model, update). `show`
  lists tags with how sure the model was. The `album` commands and the
  `album:` and `label:` searches are gone.
- The catalog moves to schema version 3. Libraries are upgraded when they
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
