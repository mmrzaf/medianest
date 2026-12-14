#!/bin/sh
# Installs, updates or removes MediaNest for the current user. No root needed.
#
#   install.sh                  install the latest release
#   install.sh --version 1.2.0  install that release
#   install.sh --uninstall      remove the program
#
# It downloads the Linux archive of a release, checks it against the
# release's SHA256SUMS, unpacks it to ~/.local/opt/medianest, links
# `medianest` into ~/.local/bin and adds the applications-menu entry.
# Libraries, settings and caches are never touched, also by --uninstall.
#
# The release workflow puts the address of the releases page in place of the
# placeholder below. MEDIANEST_RELEASES_URL overrides it, for a copy of a
# release on another server or a folder.
set -eu

releases=${MEDIANEST_RELEASES_URL:-@RELEASES_URL@}
# The program lives in opt, apart from the data folder MediaNest keeps its
# downloaded models in: replacing or removing the program must never reach it.
data=${XDG_DATA_HOME:-$HOME/.local/share}
dest=$HOME/.local/opt/medianest
bin=$HOME/.local/bin
version=latest
remove=no

say() { printf '%s\n' "$*"; }
die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    case $1 in
    --version)
        [ $# -ge 2 ] || die "--version needs a number, such as 1.2.0"
        version=${2#v}
        shift 2
        ;;
    --uninstall)
        remove=yes
        shift
        ;;
    -h | --help)
        sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
    *) die "unknown option '$1' (try --help)" ;;
    esac
done

# Only a folder that holds a MediaNest program is ever replaced or removed.
ours() { [ -x "$1/lib/medianest" ]; }

if [ "$remove" = yes ]; then
    if [ -e "$dest" ] && ! ours "$dest"; then
        die "$dest does not hold a MediaNest program; nothing was removed"
    fi
    # The link only if it is ours; the menu entry and icon that
    # install-desktop-entry, from the archive, wrote.
    if [ -L "$bin/medianest" ] && [ "$(readlink "$bin/medianest")" = "$dest/medianest" ]; then
        rm -f "$bin/medianest"
    fi
    rm -f "$data/applications/medianest.desktop" \
        "$data/icons/hicolor/scalable/apps/medianest.svg"
    rm -rf "$dest"
    say "MediaNest is removed. Your libraries and settings were left alone."
    exit 0
fi

case $releases in
@*) die "this copy of the script does not know where releases are; set MEDIANEST_RELEASES_URL" ;;
esac
[ "$(uname -s)" = Linux ] || die "this is the Linux installer"
[ "$(uname -m)" = x86_64 ] || die "the Linux archive is for x86-64 computers; this one is $(uname -m)"

# The archive's C library floor, which getconf reports as "glibc 2.36".
libc=$(getconf GNU_LIBC_VERSION 2>/dev/null | cut -d' ' -f2 || true)
case $libc in
'') die "this does not look like a glibc system; the archive needs glibc 2.36 or newer" ;;
esac
if [ "$(printf '2.36\n%s\n' "$libc" | sort -V | head -n 1)" != 2.36 ]; then
    die "glibc $libc is too old; the archive needs 2.36 or newer"
fi

for tool in tar sha256sum; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool is needed and was not found"
done
if command -v curl >/dev/null 2>&1; then
    fetch() { curl --fail --silent --show-error --location --output "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
    fetch() { wget --quiet --output-document="$2" "$1"; }
else
    die "curl or wget is needed and neither was found"
fi

if [ "$version" = latest ]; then
    base=$releases/latest/download
else
    base=$releases/download/v$version
fi

if [ -e "$dest" ] && ! ours "$dest"; then
    die "$dest exists and does not hold a MediaNest program; move it away first"
fi

# Staged beside the destination so the last step is a rename.
mkdir -p "$(dirname "$dest")"
work=$(mktemp -d "$(dirname "$dest")/.medianest-install.XXXXXX")
trap 'rm -rf "$work"' EXIT INT TERM

say "Looking up the release..."
fetch "$base/SHA256SUMS" "$work/SHA256SUMS" || die "could not download $base/SHA256SUMS"
archive=$(awk '$2 ~ /^medianest-.*-linux-x86_64\.tar\.gz$/ { print $2; exit }' "$work/SHA256SUMS")
[ -n "$archive" ] || die "that release has no Linux archive"

say "Downloading $archive..."
fetch "$base/$archive" "$work/$archive" || die "could not download $base/$archive"
(cd "$work" && grep " $archive\$" SHA256SUMS | sha256sum --check --status) ||
    die "$archive does not match its checksum; nothing was installed"

tar -xzf "$work/$archive" -C "$work"
[ -x "$work/medianest/medianest" ] || die "$archive is not a MediaNest archive"

# An existing install is moved aside and put back if the new one cannot
# take its place, so a failure never leaves you without a program.
rm -rf "$dest.old"
[ ! -e "$dest" ] || mv "$dest" "$dest.old"
if ! mv "$work/medianest" "$dest"; then
    [ ! -e "$dest.old" ] || mv "$dest.old" "$dest"
    die "could not install to $dest"
fi
rm -rf "$dest.old"

mkdir -p "$bin"
ln -sfn "$dest/medianest" "$bin/medianest"
"$dest/install-desktop-entry" >/dev/null
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$data/applications" >/dev/null 2>&1 || true
fi

installed=${archive#medianest-}
say "Installed MediaNest ${installed%-linux-x86_64.tar.gz}."
say "Start it from your applications menu, or run: $bin/medianest"
case ":$PATH:" in
*":$bin:"*) ;;
*) say "Note: $bin is not in your PATH, so the command above needs its full path." ;;
esac
