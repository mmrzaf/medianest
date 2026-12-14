# Changelog

## 1.1.1 — 2026-12-14

- **`install.sh` no longer touches MediaNest's data folder.** The 1.1.0
  script installed the program into `~/.local/share/medianest`, where
  MediaNest keeps its downloaded recognition model, so updating or removing
  the program would have deleted the model. The program now goes to
  `~/.local/opt/medianest`, and the script refuses to replace or remove a
  folder that does not hold a MediaNest program. If you ran the 1.1.0
  script, that run already replaced the model: download it again in
  Preferences, and after installing 1.1.1 delete the old program files in
  `~/.local/share/medianest`.

- **The map is dark in the dark theme.** The street map was drawn in its
  light colors whatever the theme; its tiles are now darkened as they load,
  and change when the theme does.
- **Two tests that failed on some machines** now wait for the background
  check of new files and compare paths by file name.

## 1.1.0 — 2026-12-14

- **Installers.** Releases carry a Windows installer (per user, Start menu
  entry, uninstaller) beside the zip, an `install.sh` for Linux that
  installs, updates and removes MediaNest under `~/.local`, and a
  `SHA256SUMS` file for everything. The release workflow installs both and
  decodes a photo and a video with the installed copy before drafting.
- **Pictures no longer blink.** A page showing more cards than the picture
  cache holds, such as Home after scrolling through a few years, decoded the
  same thumbnails again and again. The cache now keeps what is on screen,
  asks only for the cards near the screen, forgets what was queued for a view
  that is gone, and uploads a picture to the graphics card before showing it.
  A rewritten thumbnail replaces the old one in a single step.
- **Home has its hierarchy back.** A trip is a large mosaic of three pictures,
  a day out a wide card, every other moment a small one, with the title over
  the picture. The grid has two to four columns by the room there is.
- **Quieter refreshes.** Pages wait for the library to be quiet for a moment
  before reloading, at most three seconds while an import keeps changing it,
  and keep what they show if a reload fails. Home stays on the card you were
  looking at when moments are added above it.
- **Search** waits for a pause in typing before it looks through the library.
- **Stepping quickly between videos** can no longer hand one video's player
  to the next, and a Live Photo's motion, a dialog or a library opened since
  can no longer receive an answer meant for the one before.
- **Thumbnails** that the library reports ready or failed while MediaNest is
  still deciding to wait for them are no longer waited for for ever, and a
  thumbnail the library could not make is tried again after five minutes.
- **Similar Photos** keeps the photos you chose for the trash when the page
  reloads, even when a reload fails.
- **No rename can replace a file.** The reservation file that stood in for an
  atomic no-replace rename is gone. A rename now either is one (Linux
  `RENAME_NOREPLACE`, Windows `MoveFileExW` without the replace flag) or is a
  hard link followed by removing the old name; a filesystem that cannot do
  either refuses the import instead of weakening the guarantee. Recovery no
  longer treats an empty file as MediaNest's: an empty file under a planned
  name is somebody's, and is left alone.
- **An original is removed in one place only, and only after its library copy
  has been read again.** Recovery after a crash used to finish removing an
  original that was set aside without looking at the library copy, which could
  have been lost or damaged in the meantime. Now every route (a move
  finishing, the user approving, recovery) puts the original back under its
  name when the copy cannot be verified, or leaves it aside and opens a review
  that says where it is. A move that fails no longer hides that state behind
  "waiting for approval".
- **A catalog record is no longer proof that the library holds a photo.**
  Importing, planning an import and moving check the managed copy on disk:
  a missing one is marked missing, one with other bytes is marked changed, and
  the freshly verified copy is installed (under another name if the old one
  is taken) and catalogued on the same photo. A file is never catalogued as a
  photograph that merely used to have its name. Photos known only from a
  linked folder are imported into the library when you import them.
- **A file that replaced an original while it was being removed** is put back
  under its name, not left under a temporary one.
- **The recognition model** is downloaded from a fixed revision and checked
  against its published size and SHA-256 before it is installed. A model in
  use stays until its replacement is in place.
- Closing a library no longer waits for a map tile that is still downloading.
- **Map tiles** that were queued and still wanted were dropped from the queue
  by the next request; they now stay. Tiles that could not be fetched are
  tried again after two minutes instead of never, pictures larger than a tile
  are refused before any memory is set aside for them, and the folder of kept
  tiles is trimmed to 512 MB.
- **Home on large libraries.** A trip's mosaic asks the catalog for two
  pictures by position instead of loading every picture of the trip, and the
  river's packing no longer rescans finished rows (100,000 cards in 3 ms
  instead of a quadratic search).
- **Pointer movement** over Home no longer redraws every card; a card redraws
  when it is entered or left. **Tab** and **Shift+Tab** move between the
  fields of a dialog.
- **Home works from the keyboard.** The arrow keys move a ring between the
  cards, the page scrolls to follow, Enter or Space opens the card and Escape
  puts the ring away.
- **Menus close when you click anywhere outside them.** The area beside a
  header menu used to swallow the click.
- **Import is a plus**, not a download arrow; Add a Folder and New Library in
  the menu have their own icons. The arrow stays for downloading the model.
- **Opening and closing libraries are ordered, and each opening has an
  identity.** Reopening a library can no longer overtake its closing, a result
  from an opening that was replaced releases its library instead of showing
  it, and quitting while a library opens waits for it and releases it.
- `MEDIANEST_LOG=medianest::diag=debug` logs what the picture cache holds
  once a second; `MEDIANEST_CAPTURE=<file.png>` saves the window and exits.

## 1.0.0 — 2026-12-10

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
