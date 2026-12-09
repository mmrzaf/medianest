# MediaNest user guide

## Your first library

When MediaNest starts for the first time, choose **Create New Library**,
give it a name and pick a disk with plenty of space. MediaNest creates the
folder with a `Media` folder inside, where your photos will live.

To use an existing library, choose **Open Existing Library…** and select
its folder. MediaNest reopens the last library on start; change that in
**Preferences**.

## Importing

Press **Ctrl+I**, click **+** in the header, or drop files and folders onto
the Gallery. Cameras, phones and memory cards that are connected appear at
the top of the import dialog.

MediaNest first looks at what you chose and shows what would happen:

- how many new photos and videos, their size and dates;
- items already in the library — recognised by content, even when renamed —
  which are skipped;
- duplicates within what you chose, imported once;
- items without a reliable date, which go to `Media/Unsorted` and appear in
  **Review**;
- files that are not photos or videos, which are left alone.

Then choose how to import:

- **Copy** keeps the originals where they are. Use this for memory cards you
  will format in the camera, and whenever in doubt.
- **Move** puts each file into the library and removes its original right
  away, so you never need room for two copies of the whole import. On the
  same disk as the library a move is just a rename: nothing is copied and no
  extra space is needed. Otherwise the file is copied, checked, and then its
  original is removed. An original that changed in the meantime is kept and
  listed in **Review**.

MediaNest checks the free space before importing and tells you when the
library's disk is too full (it keeps 512 MB free for the catalog and
thumbnails). If the disk fills up anyway, the import stops with one message
instead of failing every remaining file; free some space and import again to
continue where it stopped.
- **Keep in Place** does not copy anything: the folder is linked and
  watched, and its photos appear in your library while the folder is
  available.

Imports run in the background. Progress shows at the bottom of the window,
where you can pause or stop; stopping is always safe.

## Finding your way around

MediaNest opens on **Home**: a large cover from this day in an earlier year,
or else a trip or moment picked at random (it stays while the app is open),
and below it your trips and moments by year, each a card with its name, when
it was and how many items it holds. Click a card to see its photos; the back
arrow, **Alt+Left** or **Alt+Home** brings you back.

The buttons at the top of Home open **Places** (**Alt+1**) and the
**Gallery** (**Ctrl+G**), which holds every photo and is also where you
search.
The main menu holds everything else: Tags, Folders, Review, Trash and
Library Health. A dot on the menu button shows while Review has something
for you.

## Browsing

The **Gallery** shows everything by date; days with only a few photos sit
side by side on one line. The switcher above the grid narrows
it to **Favorites**, **Videos** or what was **Recently Added** (the last 30
days) and back to **All**. Zoom with **Ctrl+plus/minus**,
**Ctrl+scroll** or a pinch; when zoomed out, photos are grouped by month.
Drag the date scrubber on the right edge to jump through the years. Choose
**Square Tiles** in the view menu if you prefer an even grid.

Click a photo to open it. In the viewer, use the arrow keys, swipe, or the
buttons at the sides to move between items. Scroll or pinch to zoom, double
click to switch between fitting the window and 100 %, and drag to pan. The
information panel (**i**) shows the date and where it came from, the camera,
whose photo it is (camera, chats, screenshot, download or scan), the moment it
belongs to, the place on a map, tags and every file location.

Videos play in the viewer, with the decoders that come with MediaNest; where
the graphics card can decode a video, it does. Live Photos and motion photos
have a **LIVE** button that plays their short video. In the grid, rest the pointer on a video
and move it across the tile to scrub through frames sampled along the video; a
thin bar shows how far in you are.

## Selecting and changing photos

Click the check mark on a photo, press **Ctrl+A**, **Shift**-click a range,
**Ctrl**-click to add or remove, or drag a rectangle across empty space.
Clicking a day's header selects the whole day. The bar at the bottom
offers the common actions; right-click (or press **Menu**) for all of them:

| Action | Key |
|---|---|
| Favorite | F |
| Rating | 0–5 |
| Tags | T |
| Change date | Ctrl+D |
| Rotate | Ctrl+R, Ctrl+Shift+R |
| Hide | Ctrl+H |
| Copy files | Ctrl+C |
| Export | Ctrl+E |
| Move to trash | Delete |

Most changes can be undone from the message that appears, or with
**Ctrl+Z**.

**Change Date** can set an exact date and time, *shift* many items by the
same amount (for a camera whose clock was wrong or set to another time
zone), or go back to the date read from each file.

**Hidden** items disappear from the timeline but are not deleted; search for
`is:hidden` to see them.

## Tags

A **tag** is a word on a photo. You add tags yourself, and MediaNest also
finds them by looking at your photos (see **Tagging by what photos show**
below), so every photo can end up with tags. Select photos and press **T**,
or type in the information panel. The **Tags** page shows each tag with
photos as a card with a photo from it, and lists the tags no photo has yet
by name underneath; open one to see its photos. Its menu renames the tag,
changes what MediaNest looks for, merges it into another tag or deletes it.
To take a tag off photos, select them on its page and choose **Not This
Tag**.

## Moments and trips

**Moments** groups your photos the way you remember them. A moment is a run
of photos without a real break. A pause counts as a break when it is long
next to the pauses around it, so a slow day and a busy party are each judged
by their own rhythm, and never when it is under three hours or always when it
is over twelve. Photos more than 25 km apart start a new moment. MediaNest finds **home**,
the place you took photos on the most days, and names moments by their place,
such as *Sintra* or *Porto*; without one, by what their photos mostly
show, such as *Beach* (the tag that is common in the moment and rare in the
rest of the library; *night*, *sky* and *sunset* describe the light, so they
never name a moment); and by their day, such as *14 Aug*, when neither is
known. Each card says its date and, within a day, the hour it began, which tells
apart moments of the same day. A day out is 15 km or more from home.

A **trip** is a run of moments at least 100 km from home, over two days or
more and with ten photos or more. Trips appear as large cards in their year on Home; open one to see its
photos. Moments with fewer than four photos are
left out of Home; they stay in the Gallery.

Only photos and videos that are your own count: those from a camera or
phone, or from an unknown source, with a reliable date. Pictures saved from
chats, screenshots, downloads and scans stay in the Gallery but not in moments.
Without locations, everything is grouped by time alone; trips appear once
photos carry locations.

**On This Day** is the cover of Home on days when a trip, or the largest
moment, started on today's date in an earlier year.

Everything is worked out on your computer, in the background, when the
library is first opened and then as photos arrive. Turn it off with
**Understand my library** in **Preferences**; moments, trips, On This Day
then disappear from the interface. If home was found in the wrong
place, choose it with `medianest-cli home set LATITUDE LONGITUDE`.

## Tagging by what photos show

MediaNest can tag every photo by what it shows: *cat*, *motorcycle*,
*document*, *night*. A recognition model does this on your computer; no photo
is sent anywhere.

The first time you open a library, MediaNest asks whether to download the
model, `google/siglip-base-patch16-224` from Hugging Face, about 800 MB. This
is the only download, and it happens once for every library on this
computer. After it, MediaNest adds a starting set of tags and looks at every
photo in the background, about two photos a second on an ordinary laptop.
The first time takes a while for a large library; after that only new photos
are looked at. The tags it finds appear on the photos at once, in search and
on the **Tags** page, marked with a magnifier. If you said no, you can
download the model later in **Preferences** → **Library** → **Recognition**.

You can add a tag for MediaNest to look for with **+** on the **Tags** page:
a name, and phrases that describe it, such as *a photo of a red car* or *a
motorcycle at night*. A tag made from a name alone is described as *a photo
of NAME* and *a photo of a NAME*. Choose **Edit…** in a tag's menu to change
the phrases or to stop looking for it.

The information panel lists the tags of the photo on screen. A tag that was
found has a check mark: choose ✓ if it is right and ✕ if it is not. Each
mark teaches the tag what it looks like, so one or two marks usually correct
a whole group of similar photos. Photos of the same moment help each other: a
tag seen across a moment survives one unclear photo, and a stray match on a
single photo fades. When two tags look alike, such as *cat* and *dog*, a
photo that clearly shows one does not get the other; a tag you have confirmed
on any photo is always considered on its own. Moments show the tags most of
their photos have.

## Searching

Press **Ctrl+F**, or just start typing in the Gallery. Suggestions for
matching tags, places and cameras appear as you type.

| Search | Finds |
|---|---|
| `beach` | the word in names, tags, places, cameras and captions |
| `tag:family` | items with a tag |
| `place:Paris` | items taken in a place |
| `camera:pixel` | items from a camera |
| `2023`, `july`, `july 2023`, `2023-07-14` | items taken then |
| `is:fav`, `is:video`, `is:live`, `is:raw` | favorites, videos, Live Photos, RAW |
| `rating>=4` | rated four stars or more |
| `has:location`, `has:tags` | with a location, with tags |
| `date:unknown`, `date:uncertain` | without a date, with a guessed date |
| `is:hidden` | hidden items |
| `from:camera`, `from:chats`, `from:screenshot`, `from:download`, `from:scan` | whose photo it is |
| `is:trip`, `is:dayout` | taken on a trip, or on a day out |
| `moment:12`, `trip:3` | the photos of one moment or trip (numbers from `medianest-cli moments`) |
| `-tag:work` | a leading minus excludes |

All terms must match.

## Places

**Places** shows a map with photos grouped by location. It opens on where
your photos are; click a group to zoom in, and again to see the photos taken
there. The list over the map names countries and cities; hide it with the
list button. Place names are looked up offline. Map images come from
OpenStreetMap once you turn them on in **Preferences**; until then the map
shows the outline of land, drawn from data that comes with MediaNest.

## Folders

**Folders** lists the library's own folder and linked folders, which you can
browse like a file manager. For a linked folder you can look for changes,
turn watching on or off, rename it, tell MediaNest where it moved, or remove
it from the library (its files are not touched).

## Review

**Review** collects what needs a decision:

- **Needs a date** — items without a reliable date. Open the list, select
  items and press **Ctrl+D**.
- **Missing files** — files moved or deleted outside MediaNest, or on a disk
  that is not connected. Reconnect, look again, or remove them from the
  library.
- **Changed files** — content that differs from what was imported. Use the
  new version if you edited the file on purpose; otherwise restore it from a
  backup.
- **Originals waiting for removal** — originals a move could not remove
  safely; remove each one or keep it.
- **Interrupted operations** and **failed imports** — check again or retry.

**Similar Photos** finds bursts and near-duplicates and suggests which to
keep.

## Library health

**Library Health** (in the main menu) shows whether everything is safe:
what the library holds, when files were last verified, the catalog check,
backups and the thumbnail cache. **Verify Now** re-reads every file; **Back Up Now** writes a catalog
backup; **Restore…** brings back an earlier catalog.

## Trash

Deleting moves files to the system trash. **Trash** lists them; restore
them from there. Items are forgotten when the system trash is emptied, or
when you choose **Remove From Library**. For linked folders you can choose
to remove an item from the library without touching its file.

## Exporting

**Export** copies originals, unchanged, into a folder, optionally sorted into
year and month folders. Files with the same name are never overwritten.
`medianest-cli export metadata` writes tags you chose, ratings, captions and
dates as JSON, and `medianest-cli import-metadata` applies them to another
library.

## Keyboard shortcuts

Press **Ctrl+?** to see every shortcut.
