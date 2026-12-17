#!/usr/bin/env bash
# Builds Nimbus.app (with the preview helper) and a DMG on macOS.
# Usage: packaging/macos/package.sh [release|debug]
# Set SKIP_DMG=1 to build only the app bundle.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PROFILE="${1:-release}"
cd "$ROOT"

VERSION="$(awk '/^\[workspace\.package\]/{found=1} found && /^version[[:space:]]*=/{gsub(/"/, "", $3); print $3; exit}' Cargo.toml)"
if [ -z "$VERSION" ]; then
    echo "Could not read the workspace version from Cargo.toml" >&2
    exit 1
fi

if [ "$PROFILE" = "release" ]; then
    cargo build --release -p nimbus --bin nimbus --bin nimbus-preview
    BIN_DIR="$ROOT/target/release"
else
    cargo build -p nimbus --bin nimbus --bin nimbus-preview
    BIN_DIR="$ROOT/target/debug"
fi

APP="$ROOT/package/Nimbus.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN_DIR/nimbus" "$APP/Contents/MacOS/nimbus"
cp "$BIN_DIR/nimbus-preview" "$APP/Contents/MacOS/nimbus-preview"
sed "s/__VERSION__/$VERSION/g" "$ROOT/packaging/macos/Info.plist" > "$APP/Contents/Info.plist"
if [ -f "$ROOT/assets/Nimbus.icns" ]; then
    cp "$ROOT/assets/Nimbus.icns" "$APP/Contents/Resources/Nimbus.icns"
fi

codesign --force --deep --sign - "$APP"

if [ "${SKIP_DMG:-0}" != "1" ]; then
    DMG="$ROOT/package/nimbus-$VERSION.dmg"
    rm -f "$DMG"
    hdiutil create -volname Nimbus -srcfolder "$APP" -ov -format UDZO "$DMG"
    echo "Built $DMG"
fi
echo "Built $APP"
