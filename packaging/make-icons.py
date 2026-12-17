#!/usr/bin/env python3
"""Builds the platform icon assets from assets/nimbus icon@3x.png.

Corner shape follows each platform's app icon guidelines:
- macOS: 824x824 body on a 1024 canvas, corner radius 185.4 (~22.4% of the body).
- Windows: full-bleed, 2px corner radius at 48x48 (4.17% of the body).
- Linux (GNOME): 12px inset and 8px corner radius on a 128x128 canvas.

Also builds the Windows .ico and the Linux hicolor icon sizes.

Run from the repo root: python3 packaging/make-icons.py
Requires Pillow. Nimbus.icns also needs macOS iconutil.
"""

from pathlib import Path
import shutil
import subprocess
import tempfile

from PIL import Image, ImageChops, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "assets" / "nimbus icon@3x.png"
ASSETS = ROOT / "assets"
MASTER = 1024


def flat_source():
    """The source icon on a solid background, so any new corner shape can cut it."""
    source = Image.open(SOURCE).convert("RGBA")
    width, height = source.size
    background = source.getpixel((width * 15 // 100, height * 15 // 100))[:3]
    flat = Image.new("RGBA", source.size, (*background, 255))
    flat.alpha_composite(source)
    return flat


def rounded_mask(size, radius):
    """An anti-aliased rounded-square mask, drawn at 4x and shrunk."""
    scale = 4
    big = Image.new("L", (size * scale, size * scale), 0)
    ImageDraw.Draw(big).rounded_rectangle(
        [0, 0, size * scale - 1, size * scale - 1],
        radius=max(0, round(radius * scale)),
        fill=255,
    )
    return big.resize((size, size), Image.Resampling.LANCZOS)


def build_icon(flat, inset, radius_ratio):
    """Puts the source inside a transparent canvas with an inset rounded body."""
    margin = round(MASTER * inset)
    body = MASTER - margin * 2
    shaped = flat.resize((body, body), Image.Resampling.LANCZOS).convert("RGBA")
    mask = rounded_mask(body, body * radius_ratio)
    shaped.putalpha(ImageChops.multiply(shaped.getchannel("A"), mask))
    canvas = Image.new("RGBA", (MASTER, MASTER), (0, 0, 0, 0))
    canvas.alpha_composite(shaped, (margin, margin))
    return canvas


def save_png(image, name, size):
    image.resize((size, size), Image.Resampling.LANCZOS).save(ASSETS / name, optimize=True)


def save_windows_ico(windows_master):
    icon = windows_master.resize((256, 256), Image.Resampling.LANCZOS)
    icon.save(
        ASSETS / "Nimbus.ico",
        format="ICO",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )


def save_linux_icons(linux_master):
    hicolor = ASSETS / "linux" / "hicolor"
    for size in (16, 32, 48, 64, 128, 256, 512):
        path = hicolor / f"{size}x{size}" / "apps" / "nimbus.png"
        path.parent.mkdir(parents=True, exist_ok=True)
        linux_master.resize((size, size), Image.Resampling.LANCZOS).save(path, optimize=True)


def save_icns(mac_master):
    iconutil = shutil.which("iconutil")
    if iconutil is None:
        print("iconutil not found; skipped assets/Nimbus.icns")
        return
    with tempfile.TemporaryDirectory() as temp:
        iconset = Path(temp) / "Nimbus.iconset"
        iconset.mkdir()
        for size in (16, 32, 128, 256, 512):
            mac_master.resize((size, size), Image.Resampling.LANCZOS).save(
                iconset / f"icon_{size}x{size}.png", optimize=True
            )
            mac_master.resize((size * 2, size * 2), Image.Resampling.LANCZOS).save(
                iconset / f"icon_{size}x{size}@2x.png", optimize=True
            )
        subprocess.run(
            [iconutil, "-c", "icns", str(iconset), "-o", str(ASSETS / "Nimbus.icns")],
            check=True,
        )


def main():
    flat = flat_source()

    # macOS: Apple grid: 100px inset on 1024, body 824, radius 185.4 / 824.
    mac = build_icon(flat, inset=100 / 1024, radius_ratio=185.4 / 824)
    save_png(mac, "icon-macos.png", 256)
    save_icns(mac)

    # Windows: 2px corner radius at 48x48, full bleed.
    windows = build_icon(flat, inset=0.0, radius_ratio=2 / 48)
    save_png(windows, "icon-windows.png", 256)
    save_windows_ico(windows)

    # Linux / GNOME: 12px inset and 8px corner radius on 128.
    linux = build_icon(flat, inset=12 / 128, radius_ratio=8 / 104)
    save_png(linux, "icon-256.png", 256)
    save_linux_icons(linux)


if __name__ == "__main__":
    main()
