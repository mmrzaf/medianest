# Software included with MediaNest

MediaNest itself is released under the MIT License (see `LICENSE`). The
release archives also carry the following, each under its own license.
Their source code is available from their projects, and, for the libraries
in the Linux archive, from the source packages of the system the archive was
built on (named in the release notes).

| Component | What it does in MediaNest | License |
|---|---|---|
| Inter typeface | All text | SIL Open Font License 1.1 (`Inter-OFL.txt`) |
| GStreamer and its plugins | Playing videos, video thumbnails | LGPL 2.1 or later |
| GLib | Used by GStreamer | LGPL 2.1 or later |
| FFmpeg libraries, through the GStreamer libav plugin | Decoding video and sound | LGPL 2.1 or later; GPL 2 or later in builds that enable GPL parts |
| libheif | Reading HEIC and AVIF photos | LGPL 3.0 |
| libde265 | Decoding HEIC photos | LGPL 3.0 |
| GeoNames data | Place names | CC BY 4.0 |
| Natural Earth 1:110m land | The outline of land on the map | Public domain |

Map images, shown only when online maps are turned on, are © OpenStreetMap
contributors and come from the OpenStreetMap tile servers.

MediaNest links libheif into its program. To use MediaNest with a changed
libheif, build MediaNest from its source code with that libheif.
