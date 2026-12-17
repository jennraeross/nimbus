#!/usr/bin/env bash
# Builds Nimbus.app (with the preview helper) and a DMG on macOS.
#
# Usage: packaging/macos/package.sh [release|debug]
#
# Environment:
#   UNIVERSAL=1             Build arm64 + x86_64 and merge them with lipo.
#                           Run `rustup target add aarch64-apple-darwin x86_64-apple-darwin` first.
#   SKIP_DMG=1              Build only the app bundle.
#   MACOS_SIGN_IDENTITY     Developer ID Application identity. Signs with hardened runtime.
#                           When unset, the app is signed ad-hoc.
#   APPLE_ID, APPLE_APP_SPECIFIC_PASSWORD, APPLE_TEAM_ID
#                           When set with a signing identity, notarise and staple the app and DMG.
#   SKIP_NOTARIZE=1         Sign, but skip notarisation.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PROFILE="${1:-release}"
UNIVERSAL="${UNIVERSAL:-0}"
SKIP_DMG="${SKIP_DMG:-0}"
SKIP_NOTARIZE="${SKIP_NOTARIZE:-0}"
cd "$ROOT"

VERSION="$(awk '/^\[workspace\.package\]/{found=1} found && /^version[[:space:]]*=/{gsub(/"/, "", $3); print $3; exit}' Cargo.toml)"
if [ -z "$VERSION" ]; then
    echo "Could not read the workspace version from Cargo.toml" >&2
    exit 1
fi

if [ "$PROFILE" = "release" ]; then
    PROFILE_DIR="release"
else
    PROFILE_DIR="debug"
fi

build_for_target() {
    local target="$1"
    if [ "$PROFILE" = "release" ]; then
        cargo build --release --locked -p nimbus --bin nimbus --bin nimbus-preview --target "$target"
    else
        cargo build -p nimbus --bin nimbus --bin nimbus-preview --target "$target"
    fi
}

if [ "$UNIVERSAL" = "1" ]; then
    build_for_target aarch64-apple-darwin
    build_for_target x86_64-apple-darwin
    BIN_DIR="$ROOT/package/bin-universal"
    rm -rf "$BIN_DIR"
    mkdir -p "$BIN_DIR"
    for bin in nimbus nimbus-preview; do
        lipo -create \
            "$ROOT/target/aarch64-apple-darwin/$PROFILE_DIR/$bin" \
            "$ROOT/target/x86_64-apple-darwin/$PROFILE_DIR/$bin" \
            -output "$BIN_DIR/$bin"
        ARCHS="$(lipo -archs "$BIN_DIR/$bin")"
        case " $ARCHS " in
            *" arm64 "*) ;;
            *) echo "Missing arm64 slice in $bin ($ARCHS)" >&2; exit 1 ;;
        esac
        case " $ARCHS " in
            *" x86_64 "*) ;;
            *) echo "Missing x86_64 slice in $bin ($ARCHS)" >&2; exit 1 ;;
        esac
    done
    ARCH_TAG="universal"
else
    if [ "$PROFILE" = "release" ]; then
        cargo build --release --locked -p nimbus --bin nimbus --bin nimbus-preview
        BIN_DIR="$ROOT/target/release"
    else
        cargo build -p nimbus --bin nimbus --bin nimbus-preview
        BIN_DIR="$ROOT/target/debug"
    fi
    ARCH_TAG="$(uname -m)"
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

# Sign the nested binaries first, then the bundle. Do not use --deep.
sign_binary() {
    if [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
        codesign --force --options runtime --timestamp --sign "$MACOS_SIGN_IDENTITY" "$1"
    else
        codesign --force --sign - "$1"
    fi
}

sign_binary "$APP/Contents/MacOS/nimbus-preview"
sign_binary "$APP/Contents/MacOS/nimbus"
if [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$MACOS_SIGN_IDENTITY" "$APP"
else
    codesign --force --sign - "$APP"
fi
codesign --verify --strict --verbose=2 "$APP"

NOTARIZE=0
if [ "$SKIP_NOTARIZE" != "1" ] \
    && [ -n "${MACOS_SIGN_IDENTITY:-}" ] \
    && [ -n "${APPLE_ID:-}" ] \
    && [ -n "${APPLE_APP_SPECIFIC_PASSWORD:-}" ] \
    && [ -n "${APPLE_TEAM_ID:-}" ]; then
    NOTARIZE=1
fi

notarize_file() {
    xcrun notarytool submit "$1" \
        --apple-id "$APPLE_ID" \
        --password "$APPLE_APP_SPECIFIC_PASSWORD" \
        --team-id "$APPLE_TEAM_ID" \
        --wait
}

if [ "${SKIP_DMG:-0}" != "1" ]; then
    if [ "$NOTARIZE" = "1" ]; then
        ZIP="$ROOT/package/Nimbus-$VERSION-macOS.zip"
        rm -f "$ZIP"
        ditto -c -k --keepParent "$APP" "$ZIP"
        notarize_file "$ZIP"
        xcrun stapler staple "$APP"
        rm -f "$ZIP"
    elif [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
        echo "Signing identity set, but Apple notarisation secrets are incomplete; skipping notarisation."
    fi

    STAGE="$ROOT/package/dmg-stage"
    rm -rf "$STAGE"
    mkdir -p "$STAGE"
    cp -R "$APP" "$STAGE/Nimbus.app"
    ln -s /Applications "$STAGE/Applications"

    DMG="$ROOT/package/Nimbus-$VERSION-macOS-$ARCH_TAG.dmg"
    rm -f "$DMG"
    hdiutil create -volname "Nimbus $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
    rm -rf "$STAGE"

    if [ "$NOTARIZE" = "1" ]; then
        notarize_file "$DMG"
        xcrun stapler staple "$DMG"
        xcrun stapler validate "$DMG"
    fi
    echo "Built $DMG"
fi
echo "Built $APP"
