#!/bin/sh
# Build dist/sc-cockpit-<version>-x86_64.AppImage (SPEC §10).
#
# The image holds the release binary, gtk4-layer-shell, AppRun, the desktop
# file and icon; GTK 4 comes from the user's system. The AppImage runtime
# (AppImage/type2-runtime, published only as a moving "continuous" build) is
# pinned by SHA-256 in packaging/runtime-x86_64.sha256: a download that does
# not match is refused. To move to a newer runtime, review it and update the
# pin on purpose.
#
# usage: packaging/build-appimage.sh [--runtime FILE]   (run from anywhere)
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PKG="$ROOT/packaging"
CACHE="$PKG/cache"
RUNTIME=""
case "${1:-}" in
    --runtime) RUNTIME="$2" ;;
    "") ;;
    *) echo "usage: $0 [--runtime FILE]" >&2; exit 2 ;;
esac
RUNTIME_URL="https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64"
WANT="$(cut -d' ' -f1 "$PKG/runtime-x86_64.sha256")"

if [ -z "$RUNTIME" ]; then
    RUNTIME="$CACHE/runtime-x86_64"
    if [ ! -f "$RUNTIME" ]; then
        mkdir -p "$CACHE"
        echo "downloading the AppImage runtime from $RUNTIME_URL"
        curl -fsSL --max-time 60 -o "$RUNTIME.part" "$RUNTIME_URL"
        mv "$RUNTIME.part" "$RUNTIME"
    fi
fi
GOT="$(sha256sum "$RUNTIME" | cut -d' ' -f1)"
if [ "$GOT" != "$WANT" ]; then
    echo "runtime $RUNTIME has SHA-256 $GOT, pinned is $WANT; refusing (review the new runtime and update packaging/runtime-x86_64.sha256 on purpose)" >&2
    exit 1
fi

for tool in mksquashfs cargo; do
    command -v "$tool" >/dev/null || { echo "needs $tool" >&2; exit 1; }
done
LAYER="$(ldconfig -p | awk '/libgtk4-layer-shell\.so\.0 / {print $NF; exit}')"
[ -n "$LAYER" ] || { echo "needs gtk4-layer-shell installed to bundle it" >&2; exit 1; }

VERSION="$(awk -F'"' '/^version/ {print $2; exit}' "$ROOT/crates/app/Cargo.toml")"
(cd "$ROOT" && cargo build --release -p sc-cockpit)

APPDIR="$CACHE/AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/scalable/apps" "$APPDIR/usr/share/doc/sc-cockpit"
install -m 755 "$ROOT/target/release/sc-cockpit" "$APPDIR/usr/bin/sc-cockpit"
install -m 644 "$(readlink -f "$LAYER")" "$APPDIR/usr/lib/libgtk4-layer-shell.so.0"
install -m 755 "$PKG/AppRun" "$APPDIR/AppRun"
install -m 644 "$PKG/sc-cockpit.desktop" "$APPDIR/sc-cockpit.desktop"
install -m 644 "$PKG/sc-cockpit.desktop" "$APPDIR/usr/share/applications/sc-cockpit.desktop"
install -m 644 "$PKG/sc-cockpit.svg" "$APPDIR/sc-cockpit.svg"
install -m 644 "$PKG/sc-cockpit.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/sc-cockpit.svg"
ln -s sc-cockpit.svg "$APPDIR/.DirIcon"
install -m 644 "$ROOT/LICENSE-MIT" "$ROOT/LICENSE-APACHE" "$APPDIR/usr/share/doc/sc-cockpit/"
# gtk4-layer-shell is MIT: its notice travels with the copy.
LAYER_LICENSE=/usr/share/licenses/gtk4-layer-shell/LICENSE
[ -f "$LAYER_LICENSE" ] || { echo "needs $LAYER_LICENSE to ship with the bundled gtk4-layer-shell" >&2; exit 1; }
install -m 644 "$LAYER_LICENSE" "$APPDIR/usr/share/doc/sc-cockpit/LICENSE-gtk4-layer-shell"

mkdir -p "$ROOT/dist"
OUT="$ROOT/dist/sc-cockpit-$VERSION-x86_64.AppImage"
SQUASH="$CACHE/image.squashfs"
rm -f "$SQUASH"
mksquashfs "$APPDIR" "$SQUASH" -root-owned -noappend -comp zstd -quiet
cat "$RUNTIME" "$SQUASH" > "$OUT.part"
chmod 755 "$OUT.part"
mv "$OUT.part" "$OUT"
rm -rf "$APPDIR" "$SQUASH"
echo "built $OUT"
