#!/usr/bin/env bash
# Builds Linux release packages: tarball, .deb and (optionally) AppImage.
#
# Usage: packaging/linux/package.sh [release|debug]
#
# Environment:
#   BUILD_APPIMAGE=1   Also build an AppImage on x86_64. Needs curl and network access.
#                      The AppImage tools are cached in package/appimage-tools/.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PROFILE="${1:-release}"
BUILD_APPIMAGE="${BUILD_APPIMAGE:-0}"
cd "$ROOT"

VERSION="$(awk '/^\[workspace\.package\]/{found=1} found && /^version[[:space:]]*=/{gsub(/"/, "", $3); print $3; exit}' Cargo.toml)"
if [ -z "$VERSION" ]; then
    echo "Could not read the workspace version from Cargo.toml" >&2
    exit 1
fi

case "$(uname -m)" in
    x86_64|amd64)
        DIST_ARCH="x86_64"
        DEB_ARCH="amd64"
        ;;
    aarch64|arm64)
        DIST_ARCH="aarch64"
        DEB_ARCH="arm64"
        ;;
    *)
        echo "Unsupported Linux architecture: $(uname -m)" >&2
        exit 1
        ;;
esac

if [ "$PROFILE" = "release" ]; then
    cargo build --release --locked -p nimbus --bin nimbus --bin nimbus-preview
    BIN_DIR="$ROOT/target/release"
else
    cargo build -p nimbus --bin nimbus --bin nimbus-preview
    BIN_DIR="$ROOT/target/debug"
fi

NAME="Nimbus-$VERSION-linux-$DIST_ARCH"
STAGE="$ROOT/package/$NAME"
rm -rf "$STAGE"
mkdir -p "$STAGE"
install -m 755 "$BIN_DIR/nimbus" "$STAGE/nimbus"
install -m 755 "$BIN_DIR/nimbus-preview" "$STAGE/nimbus-preview"
install -m 644 "$ROOT/packaging/linux/nimbus.desktop" "$STAGE/nimbus.desktop"
install -m 755 "$ROOT/packaging/linux/install.sh" "$STAGE/install.sh"
cp -R "$ROOT/assets/linux/hicolor" "$STAGE/hicolor"

TARBALL="$ROOT/package/$NAME.tar.gz"
rm -f "$TARBALL"
tar -C "$ROOT/package" -czf "$TARBALL" "$NAME"
echo "Built $TARBALL"

if ! command -v dpkg-deb >/dev/null 2>&1; then
    echo "dpkg-deb not found; skipping the .deb package" >&2
else
    DEB_ROOT="$ROOT/package/deb-$NAME"
    rm -rf "$DEB_ROOT"
    mkdir -p "$DEB_ROOT/DEBIAN" "$DEB_ROOT/usr/bin" "$DEB_ROOT/usr/share/icons" \
        "$DEB_ROOT/usr/share/applications" "$DEB_ROOT/usr/share/doc/nimbus"
    install -m 755 "$BIN_DIR/nimbus" "$DEB_ROOT/usr/bin/nimbus"
    install -m 755 "$BIN_DIR/nimbus-preview" "$DEB_ROOT/usr/bin/nimbus-preview"
    install -m 644 "$ROOT/packaging/linux/nimbus.desktop" \
        "$DEB_ROOT/usr/share/applications/nimbus.desktop"
    cp -R "$ROOT/assets/linux/hicolor" "$DEB_ROOT/usr/share/icons/"

    cat > "$DEB_ROOT/usr/share/doc/nimbus/copyright" <<EOF
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: Nimbus
Source: https://github.com/jennraeross/nimbus
Files: *
License: MIT or Apache-2.0
EOF

    cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: nimbus
Version: $VERSION
Section: utils
Priority: optional
Architecture: $DEB_ARCH
Maintainer: Nimbus contributors <jennraeross@users.noreply.github.com>
Homepage: https://github.com/jennraeross/nimbus
Installed-Size: $(du -sk "$DEB_ROOT/usr" | cut -f1)
Depends: libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libwayland-egl1, libx11-6, libxcursor1, libxi6, libxrandr2, libgl1, libegl1, libasound2t64 | libasound2
Recommends: bubblewrap, curl
Description: calm, fast file manager with Miller columns and Quick Look
 Nimbus is an open-source file manager for Linux with Miller columns,
 fast previews, tabs, split panes and keyboard-first controls.
EOF

    DEB="$ROOT/package/$NAME.deb"
    rm -f "$DEB"
    dpkg-deb --root-owner-group --build "$DEB_ROOT" "$DEB"
    rm -rf "$DEB_ROOT"
    echo "Built $DEB"
fi

if [ "$BUILD_APPIMAGE" = "1" ]; then
    if [ "$DIST_ARCH" != "x86_64" ]; then
        echo "AppImage packaging is only wired for x86_64; skipping it on $DIST_ARCH" >&2
    else
        TOOLS="$ROOT/package/appimage-tools"
        mkdir -p "$TOOLS"
        LINUXDEPLOY_URL="${LINUXDEPLOY_URL:-https://github.com/linuxdeploy/linuxdeploy/releases/download/1-alpha-20251107-1/linuxdeploy-x86_64.AppImage}"
        APPIMAGETOOL_URL="${APPIMAGETOOL_URL:-https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage}"
        if [ ! -x "$TOOLS/linuxdeploy" ]; then
            curl -fsSL -o "$TOOLS/linuxdeploy" "$LINUXDEPLOY_URL"
            chmod +x "$TOOLS/linuxdeploy"
        fi
        if [ ! -x "$TOOLS/appimagetool" ]; then
            curl -fsSL -o "$TOOLS/appimagetool" "$APPIMAGETOOL_URL"
            chmod +x "$TOOLS/appimagetool"
        fi

        APPDIR="$ROOT/package/Nimbus.AppDir"
        rm -rf "$APPDIR"
        mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" \
            "$APPDIR/usr/share/icons/hicolor/256x256/apps"
        install -m 755 "$BIN_DIR/nimbus" "$APPDIR/usr/bin/nimbus"
        install -m 755 "$BIN_DIR/nimbus-preview" "$APPDIR/usr/bin/nimbus-preview"
        install -m 644 "$ROOT/packaging/linux/nimbus.desktop" \
            "$APPDIR/usr/share/applications/nimbus.desktop"
        install -m 644 "$ROOT/assets/linux/hicolor/256x256/apps/nimbus.png" \
            "$APPDIR/usr/share/icons/hicolor/256x256/apps/nimbus.png"

        APPIMAGE_EXTRACT_AND_RUN=1 "$TOOLS/linuxdeploy" \
            --appdir "$APPDIR" \
            --executable "$APPDIR/usr/bin/nimbus" \
            --desktop-file "$APPDIR/usr/share/applications/nimbus.desktop" \
            --icon-file "$APPDIR/usr/share/icons/hicolor/256x256/apps/nimbus.png"

        APPIMAGE="$ROOT/package/$NAME.AppImage"
        rm -f "$APPIMAGE"
        ARCH="$DIST_ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$TOOLS/appimagetool" "$APPDIR" "$APPIMAGE"
        rm -rf "$APPDIR"
        echo "Built $APPIMAGE"
    fi
fi
