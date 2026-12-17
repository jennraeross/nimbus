# Packaging

The app is one binary plus the `nimbus-preview` helper, with no runtime data besides themes
and settings. Build with `cargo build --release -p nimbus`; the binaries land in
`target/release/`.

The macOS script was run on macOS with the debug profile: it built `Nimbus.app` with the
helper, icon and Info.plist, signed it ad-hoc and made a DMG. `plutil -lint` and
`codesign --verify --deep --strict` passed. The release build and release DMG run in CI. The
Linux and Windows commands below were not run yet.

## macOS

```sh
packaging/macos/package.sh          # release app bundle and DMG
packaging/macos/package.sh debug    # debug build for a quick check
SKIP_DMG=1 packaging/macos/package.sh
```

The script reads the workspace version, builds `nimbus` and `nimbus-preview`, and writes:

- `package/Nimbus.app` with `Contents/MacOS/nimbus`, `Contents/MacOS/nimbus-preview`,
  `Contents/Info.plist` and `Contents/Resources/Nimbus.icns`.
- `package/nimbus-<version>.dmg` with the app volume, unless `SKIP_DMG=1`.

It signs the bundle ad-hoc (`codesign --force --deep --sign -`). Notarisation needs a developer
ID; without it, users must right-click → Open the first time. The bundle identifier is
`dev.nimbus.app`, the minimum system version is 11.0, and the bundle declares itself a viewer
for `public.folder`.

## Linux

```sh
cargo build --release -p nimbus
mkdir -p package/AppDir/usr/bin
cp target/release/nimbus package/AppDir/usr/bin/
cp assets/icon-256.png package/AppDir/nimbus.png
# Add assets/nimbus.desktop for the application menu.
# AppImage tooling, or a plain tarball:
tar -czf nimbus-linux-x86_64.tar.gz -C target/release nimbus nimbus-preview
```

Dependencies on a minimal system: `libxkbcommon`, `libwayland-client`, X11 libs for the X11 path,
ALSA (`libasound2`) for audio playback, and a GL driver for the glow backend.

## Windows

```sh
cargo build --release -p nimbus --target x86_64-pc-windows-msvc
# zip nimbus.exe and nimbus-preview.exe, or wrap them with WiX/MSIX later
```

The binary uses `windows_subsystem = "windows"` in release, so no console window appears.

## Icons and metadata

`assets/nimbus icon@3x.png` is the icon source. `packaging/make-icons.py` builds the
platform icons from it, with corner rounding for each platform:

- `assets/Nimbus.icns` and `assets/icon-macos.png`: macOS grid, 824×824 body on a 1024
  canvas with a 185.4px corner radius (~22.4% of the body).
- `assets/icon-windows.png`: full-bleed, 2px corner radius at 48×48 (4.17%).
- `assets/icon-256.png`: Linux/GNOME, 12px inset and 8px corner radius on 128×128.

The window icon is loaded from the platform PNG through `ViewportBuilder::with_icon`; the
macOS bundle icon comes from `CFBundleIconFile` and `assets/Nimbus.icns`.

## CI

`.github/workflows/ci.yml` runs fmt, clippy, test and a release build on ubuntu, macos and
windows. A separate `macOS app bundle` job runs `packaging/macos/package.sh release` and uploads
the DMG as an artifact.
