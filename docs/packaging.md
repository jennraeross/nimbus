# Packaging and releases

Nimbus ships as one app binary plus the `nimbus-preview` helper. Keep the two binaries together,
because the app starts the helper as a sibling process.

## Release workflow

`.github/workflows/release.yml` builds and publishes a GitHub Release when a `v*` tag is pushed.
The tag must match the workspace version in `Cargo.toml`. For example, for version `0.2.0`:

```sh
# Update version in Cargo.toml, commit, then:
git tag v0.2.0
git push origin v0.2.0
```

You can also run **Release → Run workflow** from the Actions tab and enter an existing tag.

The workflow:

1. **verify** checks that the tag matches `Cargo.toml`, then runs `cargo fmt --check`,
   `cargo clippy --workspace --all-targets --locked -- -D warnings` and
   `cargo test --workspace --locked`.
2. **macos** builds arm64 and x86_64 and merges them with `lipo`, then makes a DMG with the app
   and an `Applications` link.
3. **windows** builds the 64-bit binaries, signs them if a certificate is configured, and makes
   a portable zip and an NSIS installer.
4. **linux** builds the binaries on Ubuntu 22.04 and makes a tarball, a `.deb` and an AppImage.
5. **publish** downloads all files, writes `SHA256SUMS.txt`, and creates or updates the GitHub
   Release with generated notes. Versions with a hyphen (for example `0.2.0-rc1`) are marked as
   pre-releases.

Release assets have these names:

- `Nimbus-<version>-macOS-universal.dmg`
- `Nimbus-<version>-windows-x64.zip` (portable: `nimbus.exe` and `nimbus-preview.exe`)
- `Nimbus-<version>-windows-x64-setup.exe` (per-user installer, Start Menu and desktop shortcuts)
- `Nimbus-<version>-linux-x86_64.tar.gz` (binaries, `nimbus.desktop`, icons, `install.sh`)
- `Nimbus-<version>-linux-x86_64.deb`
- `Nimbus-<version>-linux-x86_64.AppImage`
- `SHA256SUMS.txt`

The app's update check reads
`https://api.github.com/repos/jennraeross/nimbus/releases/latest`, compares its `tag_name` with
the running version, and opens the release page. `NIMBUS_UPDATE_URL` can override the feed URL.

## Signing secrets

All signing is optional. Without secrets, the macOS app is signed ad-hoc and Windows binaries
are unsigned. Add these repository secrets under **Settings → Secrets and variables → Actions**:

| Secret | Platform | Purpose |
| --- | --- | --- |
| `MACOS_CERTIFICATE` | macOS | Base64 of a `.p12` with a **Developer ID Application** certificate and key |
| `MACOS_CERTIFICATE_PASSWORD` | macOS | Password for that `.p12` |
| `APPLE_ID` | macOS | Apple ID for `notarytool` |
| `APPLE_APP_SPECIFIC_PASSWORD` | macOS | App-specific password for that Apple ID |
| `APPLE_TEAM_ID` | macOS | Apple developer team ID |
| `WINDOWS_CERTIFICATE` | Windows | Base64 of a `.pfx` code-signing certificate |
| `WINDOWS_CERTIFICATE_PASSWORD` | Windows | Password for that `.pfx` |

With the macOS secrets, the helper, app and DMG are signed with hardened runtime, submitted to
Apple's notary service, and stapled. With the Windows secrets, `nimbus.exe`, `nimbus-preview.exe`
and the installer are signed with SHA-256 and a DigiCert timestamp.

Without notarisation, macOS users must right-click the app and choose **Open** the first time.
Without a Windows certificate, SmartScreen warns about the installer.

## macOS

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
UNIVERSAL=1 packaging/macos/package.sh release
packaging/macos/package.sh debug     # quick local bundle and DMG
```

Environment switches:

- `UNIVERSAL=1` builds and merges both architectures.
- `SKIP_DMG=1` builds only `package/Nimbus.app`.
- `MACOS_SIGN_IDENTITY` signs with a Developer ID and hardened runtime; unset means ad-hoc.
- `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD` and `APPLE_TEAM_ID` enable notarisation.
- `SKIP_NOTARIZE=1` signs without notarising.

Outputs are `package/Nimbus.app` and `package/Nimbus-<version>-macOS-<arch>.dmg`, where `<arch>`
is `universal`, `arm64` or `x86_64`. The DMG contains `Nimbus.app` and an `Applications` link.
The bundle identifier is `dev.nimbus.app`, the minimum system version is 11.0, and it declares
itself a viewer for `public.folder`.

## Windows

```powershell
pwsh packaging\windows\package.ps1
# or, after a release build:
pwsh packaging\windows\package.ps1 -Version 0.1.0 -SkipBuild
```

`package.ps1` builds the release binaries unless `-SkipBuild` is given, stages
`nimbus.exe` and `nimbus-preview.exe`, makes the zip, and runs NSIS with
`packaging\windows\nimbus.nsi` to build the installer under `package\`. Install NSIS first, or
run on `windows-latest` (the workflows install NSIS with Chocolatey if it is missing). The
installer installs per user to `%LOCALAPPDATA%\Programs\Nimbus` and does not remove user themes
or settings on uninstall.

`apps/nimbus/build.rs` uses `embed-resource` to put `assets/Nimbus.ico` and version metadata into
the Windows executables. The binary uses `windows_subsystem = "windows"` in release, so no
console window appears.

## Linux

```sh
sudo apt-get install -y libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev \
  libxi-dev libxrandr-dev libgl1-mesa-dev libegl1-mesa-dev pkg-config libasound2-dev
packaging/linux/package.sh release
BUILD_APPIMAGE=1 packaging/linux/package.sh release   # also builds the AppImage
```

The script needs `dpkg-deb` (for the `.deb`) and, with `BUILD_APPIMAGE=1`, `curl` and network
access. AppImage tooling is cached in `package/appimage-tools/`. AppImage packaging is only wired
for x86_64.

- The tarball contains `nimbus`, `nimbus-preview`, `nimbus.desktop`, `hicolor/` icons and
  `install.sh`. Run `./install.sh` to install into `~/.local` (or set `PREFIX`).
- The `.deb` installs to `/usr/bin` with the desktop entry and hicolor icons. It depends on
  X11/Wayland/OpenGL/ALSA libraries and recommends `bubblewrap` (preview sandbox) and `curl`
  (update checks).
- The AppImage is built with `linuxdeploy` and `appimagetool`.

Build Linux release binaries on Ubuntu 22.04 or an older distribution so they use an older glibc
and run on more systems.

## Icons

`packaging/make-icons.py` builds all platform assets from `assets/nimbus icon@3x.png` using
Pillow. Run `python3 packaging/make-icons.py` from the repo root:

- `assets/icon-macos.png` and `assets/Nimbus.icns` (needs macOS `iconutil`): 824×824 body on a
  1024 canvas, corner radius 185.4 (~22.4%).
- `assets/icon-windows.png`, `assets/Nimbus.ico` (16, 24, 32, 48, 64, 128, 256): full-bleed at
  Windows sizes, 2px corner radius at 48×48.
- `assets/icon-256.png` and `assets/linux/hicolor/<size>x<size>/apps/nimbus.png` (16 to 512):
  12px inset and 8px corner radius on 128×128.

The window icon comes from the platform PNG through `ViewportBuilder::with_icon`.

## CI and local checks

`.github/workflows/ci.yml` runs format, clippy, tests and a release build on Ubuntu, macOS 15
and Windows. It also runs the platform packagers on every push and pull request: macOS DMG,
Windows zip and NSIS installer, and Linux tarball, `.deb` and AppImage. Those artifacts are not
published releases; tags publish through the release workflow.

Passed in CI on Linux, macOS 15 and Windows:

- Format, Clippy, tests and release build on all three platforms.
- Native macOS app bundle and DMG with the `Applications` link.
- Windows zip and NSIS installer built by `packaging/windows/package.ps1`.
- Linux tarball, `.deb` and AppImage built by `packaging/linux/package.sh`.
- The `.deb` was checked to contain `usr/share/icons/hicolor/<size>/apps/nimbus.png`, the
desktop entry and both binaries.

Also checked locally on macOS:

- `packaging/macos/package.sh debug` made a bundle and DMG; `codesign --verify --strict` passed,
  and the DMG mounted with `Nimbus.app` and the `Applications` link.
- `makensis` compiled `packaging/windows/nimbus.nsi` with placeholder binaries.
- `actionlint` passed on both workflow files.

Not yet checked: the tag-triggered release workflow, the universal macOS build (`UNIVERSAL=1`),
and signing/notarisation. Those paths need a tag and, for signing, repository secrets.
