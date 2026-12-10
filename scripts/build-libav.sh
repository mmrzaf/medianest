#!/bin/sh
# Builds the GStreamer libav plugin for the Linux archive, on an FFmpeg made
# only of the decoders MediaNest needs, under the LGPL.
#
# A distribution's FFmpeg is built with GPL encoders and dozens of codec
# libraries an archive would have to carry. This one decodes what cameras
# and phones record and nothing else.
#
# Needs: a C compiler, nasm, meson, ninja, pkg-config, curl, and the
# development files of GStreamer and dav1d. Writes into build/libav and
# prints the plugin's path.
set -eu
cd "$(dirname "$0")/.."

ffmpeg="ffmpeg-5.1.9"
ffmpeg_sha256=d9b593bb2ba93d4b50f74177e0cdcd41747e708596367deed0c30348a71dd176
gst_libav="gst-libav-1.22.0"
gst_libav_sha256=0e48407b4905227a260213dbda84cba3812f0530fc7a75b43829102ef82810f1

work=$(pwd)/build/libav
prefix=$work/prefix
mkdir -p "$work"

fetch() {
    if [ ! -f "$work/$2" ]; then
        curl -sSfL -o "$work/$2.part" "$1/$2"
        mv "$work/$2.part" "$work/$2"
    fi
    echo "$3  $work/$2" | sha256sum -c --quiet -
}

if [ ! -f "$prefix/lib/libavcodec.so" ]; then
    echo "==> building $ffmpeg (decoders only)" >&2
    fetch https://ffmpeg.org/releases "$ffmpeg.tar.xz" "$ffmpeg_sha256" >&2
    rm -rf "${work:?}/$ffmpeg"
    tar -C "$work" -xJf "$work/$ffmpeg.tar.xz"
    video="h264 hevc vp8 vp9 libdav1d mpeg4 msmpeg4v3 h263 mpeg1video mpeg2video mjpeg
prores dvvideo theora vc1 wmv3"
    audio="aac aac_latm mp3float mp2float ac3 eac3 flac alac opus vorbis amrnb amrwb
wmav2"
    parsers="h264 hevc vp8 vp9 av1 mpeg4video mpegvideo mjpeg aac aac_latm ac3 flac
opus vorbis mpegaudio amr"
    components=$(
        for codec in $video $audio; do printf -- '--enable-decoder=%s ' "$codec"; done
        for parser in $parsers; do printf -- '--enable-parser=%s ' "$parser"; done
    )
    (
        cd "$work/$ffmpeg"
        # $components is split into its options on purpose.
        # shellcheck disable=SC2086
        ./configure --prefix="$prefix" --enable-shared --disable-static \
            --disable-programs --disable-doc --disable-network --disable-autodetect \
            --disable-everything --disable-swscale --disable-postproc --disable-avdevice \
            --enable-libdav1d $components >&2
        make -j"$(nproc)" >&2
        make install >&2
        install -D -m 644 -t "$prefix/share/licenses/FFmpeg" LICENSE.md COPYING.LGPLv2.1
    )
fi

if [ ! -f "$prefix/lib/gstreamer-1.0/libgstlibav.so" ]; then
    echo "==> building $gst_libav" >&2
    fetch https://gstreamer.freedesktop.org/src/gst-libav "$gst_libav.tar.xz" \
        "$gst_libav_sha256" >&2
    rm -rf "${work:?}/$gst_libav"
    tar -C "$work" -xJf "$work/$gst_libav.tar.xz"
    PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}" \
        meson setup "$work/$gst_libav/build" "$work/$gst_libav" \
        --prefix="$prefix" --libdir=lib --buildtype=release -Ddoc=disabled \
        -Dtests=disabled >&2
    meson install -C "$work/$gst_libav/build" >&2
    install -D -m 644 -t "$prefix/share/licenses/gst-libav" "$work/$gst_libav/COPYING"
fi

echo "$prefix/lib/gstreamer-1.0/libgstlibav.so"
