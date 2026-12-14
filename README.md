<div align="center">
  <img src="data/icons/medianest.svg" width="128" alt="">
  <h1>MediaNest</h1>
  <p><strong>A photo and video library for Linux and Windows.</strong></p>
</div>

MediaNest copies photos and videos from cameras, phones and folders into one
library on your disk, files them by the date they were taken, and checks
every copy byte for byte before anything else happens. Your originals are
never modified, nothing is ever overwritten, and every deletion can be
undone.

It is written in Rust, draws its own interface, and needs nothing else
installed: it carries the decoders for the photos and videos that phones
and cameras make, and it needs no account.

## Features

- **Home.** MediaNest opens on a cover from this day in an earlier year, or
  a trip or moment picked at random, then your life by year: photos are
  grouped into moments by time and place, and days far from home into trips.
  Everything is worked out on your computer.
- **A fast gallery.** Photos grouped by day or month, justified or square
  tiles, five zoom levels, a date beside the scrollbar, hover previews of
  videos, and smooth scrolling through hundreds of thousands of items.
- **Safe imports.** See what an import would do before anything is copied:
  how many new items, which are already in the library, which have no
  reliable date. Copy, move (on the library's disk a rename, otherwise each
  original is removed as soon as its copy is verified), or keep a folder in
  place and watch it.
- **Organise.** Tags, ratings, favorites, captions, hiding, rotation and date
  corrections, for one item or a thousand, with undo.
- **Find anything.** Search words, places, cameras, tags and dates
  (`beach`, `place:Lisbon`, `tag:family -tag:work`, `2023`, `july`,
  `rating>=4`, `is:video`), with suggestions while you type.
- **Places.** A map of where photos were taken. Place names come from an
  offline database; map images from OpenStreetMap are optional and off until
  you turn them on.
- **Every photo tagged.** After one download, asked for once, a recognition
  model on your computer tags every photo by what it shows. The tags it looks
  for are yours to change.
- **Formats.** JPEG, PNG, WebP, GIF, TIFF, HEIC/HEIF, AVIF, JPEG XL, RAW
  previews, common video formats, Apple Live Photos and Android motion photos.
- **Look after the library.** A review inbox for photos without dates,
  missing or changed files and interrupted operations; near-duplicate
  detection; periodic re-verification of every file; catalog backups.
- **Keyboard first.** Every action has a shortcut; press `Ctrl+?` to see them.

## Installing

Everything is on the project's Releases page, with a `SHA256SUMS` file for
checking what you download.

**Windows 10 or 11 (64-bit).** Run `medianest-1.1.1-windows-x86_64-setup.exe`.
It installs for you alone, needs no administrator rights, and adds MediaNest
to the Start menu; Windows lists it under Installed apps for removal. The
zip, `medianest-1.1.1-windows-x86_64.zip`, is the same program to unzip
anywhere and run as `medianest.exe`. The program is not signed, so the first
time Windows may say "Windows protected your PC": choose **More info**, then
**Run anyway**.

**Linux (x86-64, glibc 2.36 or newer).** The release carries `install.sh`,
which downloads the archive, checks it against `SHA256SUMS`, and installs it
under `~/.local` with an applications-menu entry. Run it again to update;
`install.sh --uninstall` removes the program and leaves your libraries and
settings. Read it first if you like: it is short. Or unpack
`medianest-1.1.1-linux-x86_64.tar.gz` yourself and run `medianest/medianest`;
`medianest/install-desktop-entry` adds it to your applications menu.

Uninstalling never touches a library.

Everything MediaNest needs, including the video engine, comes in the archive;
on Linux it uses the graphics, sound and font libraries every desktop has.
MediaNest draws with the graphics card through Vulkan, DirectX 12 or OpenGL,
so it needs a working graphics driver; without one it does not start.
A library belongs to the system it was made on: a Windows library is opened
on Windows, a Linux one on Linux.

## Using MediaNest

Start it and choose **Create New Library**. A library is an ordinary folder:

```
Photo Library/
├── Media/
│   ├── 2023/07/14/IMG_1234.HEIC
│   ├── 2023/07/14/IMG_1234.MOV
│   └── Unsorted/scan_0001.jpg      ← no reliable date yet
└── .medianest/                     ← catalog, backups; managed by MediaNest
```

Your photos stay usable without MediaNest: they are plain files in plain
folders. The [user guide](docs/guide.md) explains importing, organising,
searching, the review inbox and keeping a library healthy.

## Safety

MediaNest is built around not losing photos:

- Originals are only ever read. Edits live in the catalog.
- Files are installed with no-replace renames, so nothing is overwritten.
- Each copy is hashed (BLAKE3) and compared with the original before it
  counts. Moving removes the original only if it is still exactly the file
  that was copied, and keeps it for your review otherwise.
- Imports check free space first and stop cleanly when a disk fills up.
- Every multi-step operation is journaled; an interruption at any moment
  (a crash, a pulled cable, a power cut) is completed or rolled back the
  next time the library opens. The test suite simulates a crash at every step.
- Deleting moves files to the system trash or recycle bin.
- Every file is re-read periodically to catch silent damage, and the
  catalog is backed up automatically.

Details are in [the library format](docs/library-format.md) and
[the architecture notes](docs/architecture.md).

## Building from source

Requirements: Rust 1.89 or newer, and the development files of GStreamer
1.22 or newer (with its base plugins) and libheif 1.17 or newer. On Debian 13
or Ubuntu 24.04:

```sh
sudo apt install cargo pkg-config libheif-dev \
    libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev
cargo run --release -p medianest-app
```

`scripts/check.sh` runs every check: formatting, lints, tests and a release
build. `scripts/package-linux.sh` and `scripts/package-windows.ps1` build the
release archives; each script lists what it needs.

The workspace has eight crates: `core` (types and the search language),
`catalog` (SQLite), `media` (probing, decoding, thumbnails, video, place
names), `vault` (journaled file operations), `vision` (recognizing what
pictures show), `service` (the running library), `cli` and `app`. The
command-line tool, `medianest-cli`, works on the same libraries and is
useful for scripting and recovery; it is built from source and not part of
the archives. See [docs/architecture.md](docs/architecture.md).

## License

MediaNest is released under the [MIT License](LICENSE). The Inter typeface
is included under the [SIL Open Font License](data/fonts/OFL.txt).

Place names are derived from [GeoNames](https://www.geonames.org) data,
licensed under CC BY 4.0. Map images © OpenStreetMap contributors.
