# Software included with MediaNest

MediaNest itself is released under the MIT License (see `LICENSE`). The
release archives also carry the following, each under its own license.
Their source code is available from their projects, and, for the libraries
in the Linux archive, from the source packages of Debian 12, which the
archive is built on.

The full copyright and license texts are in this folder. `rust-crates.txt`
covers the Rust crates built into the program, whose source code is on
crates.io. In the Linux archive, each library has a file named after its
Debian package or project. In the Windows archive, `gstreamer` holds the
texts of the official GStreamer build for Windows, which its DLLs come
from, one folder per project; it names more projects than the archive
carries. libheif, libde265 and dav1d have a file each.

| Component | What it does in MediaNest | License |
|---|---|---|
| Inter typeface | All text | SIL Open Font License 1.1 (`Inter-OFL.txt`) |
| GStreamer and its plugins | Playing videos, video thumbnails | LGPL 2.1 or later |
| GLib | Used by GStreamer | LGPL 2.1 or later |
| PulseAudio client, libasyncns, libsndfile, mpg123, LAME | Playing sound | LGPL 2.1 or later |
| elfutils, util-linux, libgcrypt, libgpg-error, libgudev | Used by GStreamer and GLib in the Linux archive | LGPL (elfutils: LGPL 3 or later) |
| FLAC, ORC, PCRE2, libffi, zstd, LZ4, XZ, bzip2, libunwind, libcap, libbsd, libmd, libselinux | Used by the libraries above in the Linux archive | BSD, MIT and similar permissive licenses |
| FFmpeg libraries, through the GStreamer libav plugin | Decoding video and sound | LGPL 2.1 or later |
| dav1d, libaom, libvpx, Opus, Vorbis and Ogg | Decoding AV1, VP8, VP9, Opus and Vorbis | BSD licenses |
| libheif | Reading HEIC and AVIF photos | LGPL 3.0 |
| libde265 | Decoding HEIC photos | LGPL 3.0 |
| SQLite | The catalog | Public domain |
| Rust crates, such as iced, wgpu, rusqlite and image decoders | The program itself | MIT, Apache 2.0 and similar permissive licenses; one MPL 2.0 (`option-ext`) |
| GeoNames data | Place names | CC BY 4.0 |
| Natural Earth 1:110m land | The outline of land on the map | Public domain |

Map images, shown only when online maps are turned on, are © OpenStreetMap
contributors and come from the OpenStreetMap tile servers.

In the Linux archive the FFmpeg libraries carry decoders only and no GPL
parts: they and the libav plugin are built from the sources and with the
options in `scripts/build-libav.sh`. The Windows archive carries the FFmpeg
libraries and plugins of the official GStreamer build for Windows.

MediaNest links libheif into its program. To use MediaNest with a changed
libheif, build MediaNest from its source code with that libheif.
