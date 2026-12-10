# The library format

A MediaNest library is a folder you choose. Everything MediaNest needs is
inside it, so a library can be moved to another disk or computer by moving
the folder, as long as that computer runs the same kind of system. A
library records the system that created it (`linux` or `windows`) and is
refused on the other: the two name and identify files differently.

```
<library>/
├── Media/                     managed photos and videos
│   ├── 2023/07/14/IMG_1234.HEIC
│   ├── 2023/07/14/IMG_1234.MOV
│   └── Unsorted/              items without a trustworthy date
└── .medianest/
    ├── library.json           format, version, the library's UUID and its system
    ├── catalog.sqlite3        the catalog (with -wal and -shm while open)
    ├── backups/               catalog backups, newest kept
    └── lock                   held while the library is open
```

## Media

Imported files are placed at `Media/YYYY/MM/DD/<original name>` using the
local date the photo was taken. A date counts as trustworthy when it comes
from the camera (EXIF, with or without a time zone), from a video's own
metadata, from a date in the file name, or from you. Files whose only date is
the file system's modification time go to `Media/Unsorted/` and are listed in
the review inbox; correcting the date in MediaNest does not move them, so
paths you may have shared stay valid.

If a different file already has the same name in a day folder, the new file
gets a short content hash before its extension, for example
`IMG_1234~3f9a2c1b.jpg`. Files are never overwritten.

Original files are copied unchanged, metadata included. MediaNest never
writes into them: rotation, dates, tags, ratings and captions live
in the catalog. Use **Export** (or `medianest-cli export metadata`) to take
that information elsewhere as JSON.

## Linked folders

A linked folder is shown in the library without being copied. Its files are
cataloged in place; MediaNest notices new, changed, moved and missing files
while it runs, and touches them only when you delete an item and choose to
move the file to the trash. When a linked folder's disk is not connected,
its items stay in the library and show as unavailable.

## The catalog

`catalog.sqlite3` is a SQLite database in WAL mode with strict tables. It
records sources (the managed folder and linked folders), assets (one per
distinct photo or video) and files (one per place an asset is stored, with
size, inode, modification and change times and a BLAKE3 hash), plus tags,
review items and a journal of file operations.

The catalog's schema has a version, kept by SQLite's `user_version`; this
is version 1. A later version of MediaNest brings an older catalog up to
date when it opens it, each step in one transaction, so an interrupted
upgrade leaves the catalog as it was; an earlier version refuses a catalog
written by a later one.

Besides sources, assets and files, the catalog holds:

- `assets.source`: whose photo an item is, judged from its original file
  name and metadata: 0 unknown, 1 camera, 2 chats, 3 screenshot,
  4 download, 5 scan.
- `moments` and `trips`, and `assets.moment_id`. A moment is a run of
  photos: a pause of three hours or more that is at least 17 times the
  geometric mean of the ten pauses on each side, a pause of more than
  twelve hours, or a jump of more than 25 km, starts a new one; its `kind`
  is 1 everyday, 2 day out or 3 trip, and moments of a trip point to it.
  Only items with a trustworthy date from a camera or an unknown source
  take part. Each keeps its id while it stays mostly the same group of
  photos, so `moment:` and `trip:` searches and links stay valid.
  `month_day` (such as 714 for 14 July) serves On This Day. A `user_title`
  is reserved for names you give.
- `moments_pending`: capture times recorded by triggers when items are
  added, changed or removed, so only the days around them are regrouped.
- `tags.phrases`: what a tag looks like, one phrase per line. A tag with
  phrases is looked for in photos by the recognition model.
- `asset_tags.score`: for a tag the model found, the probability that the
  photo shows it; `NULL` for a tag you chose.
- `tag_examples`: photos you marked as showing a tag (`shows = 1`) or not
  (`shows = 0`). Marks always win over what the model found.

A file's change time (`ctime_ns`) is `NULL` on Windows, which does not
record one; file identity is then the volume, the file index, the size and
the modification time.

Where home is, and the version of the grouping, are kept in `meta`. All of
this can be made again from the photos, except your tags and marks.

An asset is identified by the hash of its content. Importing a file whose
content is already in the library adds nothing; finding the same content in
a linked folder adds another location to the existing asset.

## Operations and recovery

Every change to files on disk is journaled in the catalog before it happens:

| State           | Meaning                                                        |
|-----------------|----------------------------------------------------------------|
| Planned         | The operation is recorded; nothing has been written yet. A copy also records the name of its temporary `.medianest-<id>.part` file. |
| Verified        | The temporary copy was synced, re-read and matched the hash. A rename move records the file's hash and its new name instead. |
| Catalogued      | The catalog knows the new file. A copy or rename move is completed by the same commit. |
| AwaitingRemoval | A move could not remove the original and waits for you.        |
| Removing        | The original is being moved aside and checked once more.       |
| Completed       | Done.                                                          |
| Failed          | Stopped safely; the original is untouched.                     |
| NeedsReview     | Recovery could not decide; it is listed for review.            |
| Cancelled       | Stopped at your request before the copy was in place.          |

Whether a temporary copy was written or renamed into place is read from
the disk, not journaled, which saves a durable write per photo.

An operation has a kind: `CopyIn` (copy), `MoveIn` (copy, then remove the
original) or `RenameIn` (move by renaming). A move of a file on the library's
own filesystem is a rename: nothing is copied and no extra space is needed.
The file is hashed once before it is renamed and must still be the same file
(device, inode, size, modification time) afterwards. If the catalog cannot be
updated, the file is renamed back. A file with other hard links, or on another
filesystem, is copied and its original removed instead.

When a library opens, unfinished operations are reconciled with what is on
disk before anything else runs. Recovery only moves an operation forward
when the bytes on disk prove the journaled state (for example, an installed
file must hash to the expected value) and cleans up temporary files that
never became anything. Anything it
cannot decide goes to the review inbox. An interrupted rename is decided by
file identity: the original untouched means nothing happened, and the same
file at its new name means the rename completed. Only the original of a move
is ever removed, and only after the checks described above.

## Verification

MediaNest re-reads files periodically (every 30 days by default) and
compares them with the recorded hash. A file that no longer matches is
marked *changed* and listed for review; it is never replaced automatically.

## Backups

Backups contain the catalog only. They are written atomically into
`.medianest/backups/` once a day by default, and the newest fourteen are kept.
Restoring a backup saves the current catalog next to it first. Back up the
`Media/` folder itself with your usual backup tool.

## Thumbnails

Thumbnails, viewer previews and the hover filmstrips of videos (eight frames
side by side in one image, made the first time the pointer rests on a video)
are cached outside the library, in `<cache>/medianest/<library uuid>/`, where
`<cache>` is `$XDG_CACHE_HOME` (usually `~/.cache`) on Linux and
`%LOCALAPPDATA%` on Windows.
They can be deleted at any time and are made again as needed. Filmstrips live
in `previews/`, so they are counted and trimmed with previews.

## Recognition

A recognition model is installed once per computer, for every library, in
`<data>/medianest/models/<name>/`, where `<data>` is `$XDG_DATA_HOME`
(usually `~/.local/share`) on Linux and `%LOCALAPPDATA%` on Windows. It is a folder with `config.json`,
`model.safetensors` and `spiece.model`, as published for
`google/siglip-base-patch16-224` on Hugging Face; MediaNest checks it before
copying it there. Without a model, nothing is recognized and nothing else
changes.

What the model saw in each picture is a vector of 768 numbers, made from its
thumbnail. Vectors are kept in
`<cache>/medianest/<library uuid>.vectors.sqlite3`, beside the
thumbnail cache rather than inside it, so that rebuilding thumbnails does not
mean looking at every photo again. Each vector records the model that made
it; vectors of another model, or of pictures no longer in the library, are
forgotten. The file can be deleted at any time and is made again, which
takes about half a second of CPU per picture.
