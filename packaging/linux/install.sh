#!/usr/bin/env bash
# Installs Nimbus from the Linux tarball into ~/.local (or $PREFIX).
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"
HERE="$(cd "$(dirname "$0")" && pwd)"

install -Dm755 "$HERE/nimbus" "$PREFIX/bin/nimbus"
install -Dm755 "$HERE/nimbus-preview" "$PREFIX/bin/nimbus-preview"
install -Dm644 "$HERE/nimbus.desktop" "$PREFIX/share/applications/nimbus.desktop"

for icon in "$HERE"/hicolor/*/apps/nimbus.png; do
    size_dir="$(basename "$(dirname "$(dirname "$icon")")")"
    install -Dm644 "$icon" "$PREFIX/share/icons/hicolor/$size_dir/apps/nimbus.png"
done

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$PREFIX/share/applications" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -qtf "$PREFIX/share/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "Installed Nimbus to $PREFIX"
echo "Make sure $PREFIX/bin is in your PATH."
