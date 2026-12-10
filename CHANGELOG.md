# Changelog

## 1.0.0 — Unreleased

The first release of MediaNest: a photo and video library for Linux and
Windows.

- **Libraries.** A library is an ordinary folder. Photos and videos are
  copied or moved into it from cameras, phones, cards and folders, filed by
  the date they were taken, and checked byte for byte before anything else
  happens. Folders can also be linked and watched instead of copied.
- **Safety.** Originals are never modified and nothing is ever overwritten.
  Every multi-step operation is journaled and completed or rolled back after
  a crash, a pulled cable or a power cut. Deleting moves files to the system
  trash or recycle bin, and can be undone. Every file is re-read
  periodically, and the catalog is backed up automatically.
- **Home.** A cover from this day in an earlier year, or a trip or moment
  picked at random, then trips and moments by year. Moments are found from
  pauses in when photos were taken and named by place or by what they show;
  days far from home become trips.
- **Gallery.** Every photo by day or month, with days of only a few photos
  side by side; five zoom levels, square or natural tiles, a date beside the
  scrollbar while dragging it, and hover previews of videos.
- **Viewer.** Photos with zoom and pan; videos decoded with the graphics
  card where it can; Live Photos and motion photos; an information panel
  with the date and its source, camera, place, tags and files.
- **Tags.** Tags you give, and tags a recognition model on your computer
  finds after one download you are asked about. Search by words, places,
  cameras, tags, dates, ratings and kinds (`tag:family -tag:work`,
  `place:Lisbon`, `rating>=4`, `is:video`).
- **Places.** A map of where photos were taken, with offline place names and
  the outline of land; OpenStreetMap images only once turned on.
- **Looking after the library.** A review inbox for photos without dates,
  missing or changed files and interrupted work; near-duplicate detection;
  library health; trash; export; copying files to paste into other apps.
- **Formats.** JPEG, PNG, WebP, GIF, TIFF, HEIC/HEIF, AVIF, JPEG XL, RAW
  previews and common video formats.
- **Appearance.** Light and dark, following the system, with the system's
  accent color.
- **Archives.** A zip for Windows 10 and 11 and a tar.gz for Linux with
  glibc 2.36 or newer, each carrying everything MediaNest needs. A library
  belongs to the system it was made on.
- `medianest-cli`, built from source, works on the same libraries for
  scripting and recovery.
