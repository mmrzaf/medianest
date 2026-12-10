#!/bin/sh
# Builds the self-contained Linux archive: dist/medianest-VERSION-linux-x86_64.tar.gz
#
# The archive carries MediaNest, the GStreamer plugins it plays and reads
# videos with, and every library those need that a desktop may lack. It
# leans on the system only for what must match the machine: the C library,
# graphics drivers, the display server and the sound server.
#
# Needs: cargo, cargo-about, cmake, patchelf, the GStreamer development
# files and plugins (base, good, bad), libde265 and dav1d for libheif, and
# what scripts/build-libav.sh needs. Build it on the oldest system the
# archive should run on: its C library sets the floor.
set -eu
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
name="medianest-$version-linux-x86_64"
stage=dist/medianest
lib=$stage/lib
plugins=$lib/gstreamer-1.0

echo "==> building MediaNest $version"
cargo build --release --locked -p medianest-app --features embedded-libheif
libav_plugin=$(scripts/build-libav.sh)
libav_libs=$(dirname "$(dirname "$libav_plugin")")

rm -rf "$stage" "dist/$name.tar.gz"
# Every file taken from the system, to find the licence of its package.
taken=$(mktemp)
trap 'rm -f "$taken"' EXIT
mkdir -p "$plugins"

install -m 755 "${CARGO_TARGET_DIR:-target}/release/medianest" "$lib/medianest"

# Plugins by the name of their file. Required ones fail the build when
# missing; the others are taken where the system has them.
required="coreelements typefindfunctions playback app audioconvert audioresample
volume autodetect pulseaudio isomp4 matroska avi mpegtsdemux videofilter
audioparsers videoparsersbad aom vpx mulaw alaw adpcmdec"
optional="videoconvertscale videoconvert videoscale va dav1d opus vorbis id3demux"
source_plugins=$(pkg-config --variable=pluginsdir gstreamer-1.0)
for plugin in $required; do
    install -m 644 "$source_plugins/libgst$plugin.so" "$plugins/"
    echo "$source_plugins/libgst$plugin.so" >>"$taken"
done
for plugin in $optional; do
    if [ -f "$source_plugins/libgst$plugin.so" ]; then
        install -m 644 "$source_plugins/libgst$plugin.so" "$plugins/"
        echo "$source_plugins/libgst$plugin.so" >>"$taken"
    fi
done
# Decoding, from the FFmpeg built for MediaNest instead of the system's.
install -m 644 "$libav_plugin" "$plugins/"

# Libraries every desktop has, or that must come from the machine itself.
host_only='^(ld-linux|libc|libm|libdl|libpthread|librt|libresolv|libutil|libgcc_s|libstdc\+\+|libGL|libGLX|libGLdispatch|libEGL|libOpenGL|libgbm|libdrm|libvulkan|libX[A-Za-z0-9]*|libxcb|libxkbcommon|libwayland|libasound|libjack|libpipewire|libdbus-1|libsystemd|libudev|libva|libva-drm|libva-x11|libva-wayland|libfontconfig|libfreetype|libexpat|libz)[.-]'

# Copies the libraries a file needs, and theirs, into lib/.
bundle_needs() {
    ldd "$1" | awk '/=> \// { print $3 }' | while read -r needed; do
        base=$(basename "$needed")
        if echo "$base" | grep -Eq "$host_only"; then
            continue
        fi
        if [ ! -e "$lib/$base" ]; then
            install -m 644 "$(readlink -f "$needed")" "$lib/$base"
            case $needed in
            "$libav_libs"/*) ;;
            *) readlink -f "$needed" >>"$taken" ;;
            esac
            bundle_needs "$lib/$base"
        fi
    done
}

echo "==> collecting libraries"
export LD_LIBRARY_PATH="$libav_libs"
bundle_needs "$lib/medianest"
for plugin in "$plugins"/*.so; do
    bundle_needs "$plugin"
done
unset LD_LIBRARY_PATH

# Each file finds the bundled libraries next to it, without LD_LIBRARY_PATH,
# so programs MediaNest opens never load them.
patchelf --set-rpath '$ORIGIN' "$lib/medianest"
for library in "$lib"/*.so*; do
    patchelf --set-rpath '$ORIGIN' "$library"
done
for plugin in "$plugins"/*.so; do
    patchelf --set-rpath '$ORIGIN/..' "$plugin"
done

# MediaNest only decodes; no GPL encoder may come along, whether libheif or
# anything else found one on the build machine.
gpl=$(for file in "$lib"/libx264.* "$lib"/libx265.* "$lib"/libxvidcore.* "$lib"/libpostproc.*; do
    if [ -e "$file" ]; then basename "$file"; fi
done)
if [ -n "$gpl" ]; then
    echo "error: a GPL library was bundled: $gpl" >&2
    exit 1
fi

for file in "$lib"/*.so* "$plugins"/*.so; do
    if ldd "$file" | grep -q 'not found'; then
        echo "error: $file misses a library:" >&2
        ldd "$file" | grep 'not found' >&2
        exit 1
    fi
done

cat > "$stage/medianest" <<'EOF'
#!/bin/sh
# Starts MediaNest with the GStreamer plugins that came with it.
here=$(dirname "$(readlink -f "$0")")
export GST_PLUGIN_SYSTEM_PATH="$here/lib/gstreamer-1.0"
export GST_REGISTRY="${XDG_CACHE_HOME:-$HOME/.cache}/medianest/gstreamer-registry.bin"
export GST_REGISTRY_FORK=no
unset GST_PLUGIN_PATH
exec "$here/lib/medianest" "$@"
EOF
chmod 755 "$stage/medianest"

cat > "$stage/install-desktop-entry" <<'EOF'
#!/bin/sh
# Adds MediaNest, from where it was unpacked, to your applications menu.
set -eu
here=$(dirname "$(readlink -f "$0")")
data=${XDG_DATA_HOME:-$HOME/.local/share}
mkdir -p "$data/applications" "$data/icons/hicolor/scalable/apps"
cp "$here/medianest.svg" "$data/icons/hicolor/scalable/apps/medianest.svg"
sed "s|^Exec=.*|Exec=\"$here/medianest\" %U|" "$here/medianest.desktop" \
    > "$data/applications/medianest.desktop"
echo "MediaNest is in your applications menu."
EOF
chmod 755 "$stage/install-desktop-entry"

install -m 644 data/medianest.desktop "$stage/medianest.desktop"
install -m 644 data/icons/medianest.svg "$stage/medianest.svg"
echo "==> collecting licences"
licences=$stage/licenses
mkdir -p "$licences"
install -m 644 LICENSE "$stage/LICENSE"
install -m 644 data/fonts/OFL.txt "$licences/Inter-OFL.txt"
install -m 644 data/third-party.md "$licences/third-party.md"
# The copyright and licence of each package a library or plugin came from,
# and the common licence texts they refer to.
sort -u "$taken" | while read -r file; do
    package=$(dpkg -S "*/$(basename "$file")" | head -n 1 | cut -d: -f1)
    install -m 644 "/usr/share/doc/$package/copyright" "$licences/$package.txt"
done
grep -ho '/usr/share/common-licenses/[A-Za-z0-9.+-]*[A-Za-z0-9+-]' "$licences"/*.txt |
    sort -u | while read -r text; do
        install -m 644 "$text" "$licences/$(basename "$text")"
    done
# What was built from source: FFmpeg, its plugin, and libheif inside MediaNest.
for project in "$libav_libs/../share/licenses"/*; do
    for text in "$project"/*; do
        install -m 644 "$text" "$licences/$(basename "$project")-$(basename "$text")"
    done
done
libheif_sys=$(cargo metadata --format-version 1 --locked |
    grep -o '"manifest_path":"[^"]*/libheif-sys-[^"]*/Cargo.toml"' | head -n 1 |
    sed 's/^"manifest_path":"//; s/"$//')
install -m 644 "$(dirname "$libheif_sys")/vendor/libheif/COPYING" "$licences/libheif-COPYING"
# The Rust crates built into the program.
cargo about generate --locked --fail --manifest-path crates/medianest-app/Cargo.toml \
    --features embedded-libheif --target x86_64-unknown-linux-gnu \
    -o "$licences/rust-crates.txt" about.hbs

echo "==> packing"
tar -C dist -czf "dist/$name.tar.gz" medianest
echo "dist/$name.tar.gz"
