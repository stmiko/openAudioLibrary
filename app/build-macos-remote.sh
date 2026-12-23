#!/bin/bash
# Builds the macOS app on the Mac and packs it as openAudioLibrary.app. build-macos.ps1 copies
# the sources next to this script and starts it over SSH; it also runs on its own on a Mac.
#
# Needs the Xcode command line tools (xcode-select --install), rustup and CMake.

set -euo pipefail

cd "$(dirname "$0")"

# A non-interactive SSH shell does not read the login profile, so cargo may be missing from
# PATH. rustup puts its environment into ~/.cargo/env.
if [ -f "$HOME/.cargo/env" ]; then
    . "$HOME/.cargo/env"
fi

# Tools installed per user without admin rights (PowerShell, CMake) live in ~/.local/bin; a
# terminal opened before they were installed, or an SSH shell, may lack it.
if [ -d "$HOME/.local/bin" ]; then
    PATH="$HOME/.local/bin:$PATH"
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo wurde nicht gefunden. Bitte rustup installieren: https://rustup.rs" >&2
    exit 1
fi
# libopus (Opus conversion) is built with CMake.
if ! command -v cmake >/dev/null 2>&1; then
    echo "cmake wurde nicht gefunden. Bitte CMake installieren: https://cmake.org/download/" >&2
    exit 1
fi
if ! xcode-select -p >/dev/null 2>&1; then
    echo "Die Xcode-Kommandozeilenwerkzeuge fehlen. Bitte 'xcode-select --install' ausfuehren." >&2
    exit 1
fi

# Without arguments the app gets its usual bundle ID and the next shared build number.
bundle_id="${1:-org.openaudiolibrary.app}"
# build-macos.ps1 keeps the build folder outside the copied sources, so later builds reuse it.
target_dir="${CARGO_TARGET_DIR:-target}"
# build-macos.ps1 passes the build version. Started on its own, the script takes the next
# number of the numbering shared with Windows from build-version.ps1, which needs PowerShell
# (pwsh), and keeps the archive in builds/macos so that the next build counts on from it.
version="${2:-}"
standalone=0
if [ -z "$version" ]; then
    if ! command -v pwsh >/dev/null 2>&1; then
        echo "Ohne Versionsangabe braucht der Bau PowerShell (pwsh) fuer den Versionszaehler." >&2
        exit 1
    fi
    version="$(pwsh -NoProfile -Command '. ./build-version.ps1; (Get-NextBuildVersion -ManifestPath ./Cargo.toml -OutputDir ./builds).Version')"
    standalone=1
fi
if ! printf '%s' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$'; then
    echo "Ungueltige oder fehlende Version: '$version'" >&2
    exit 1
fi

echo "Baue openAudioLibrary $version fuer $(uname -m) ..."
# As in build.ps1, only the release build gets the build number (window title, start log).
OPEN_AUDIO_LIBRARY_VERSION="$version" cargo build --release --locked

out="$target_dir/macos"
bundle="$out/openAudioLibrary.app"
# Only the outputs of this script are replaced; other files in the folder (tests) stay.
rm -rf "$bundle" "$out/AppIcon.iconset"
rm -f "$out"/openAudioLibrary-macos-*.zip
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp "$target_dir/release/openAudioLibrary" "$bundle/Contents/MacOS/openAudioLibrary"

# iconutil builds the .icns from an .iconset folder; the source image is 256 x 256 pixels, so
# the set ends at 256.
iconset="$out/AppIcon.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256; do
    sips -z "$size" "$size" assets/app-icon.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
done
for size in 16 32 128; do
    double=$((size * 2))
    sips -z "$double" "$double" assets/app-icon.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$bundle/Contents/Resources/AppIcon.icns"
rm -rf "$iconset"

cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key>
    <string>openAudioLibrary</string>
    <key>CFBundleIdentifier</key>
    <string>${bundle_id}</string>
    <key>CFBundleName</key>
    <string>openAudioLibrary</string>
    <key>CFBundleDisplayName</key>
    <string>openAudioLibrary</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${version}</string>
    <key>CFBundleVersion</key>
    <string>${version}</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSAudioCaptureUsageDescription</key>
    <string>openAudioLibrary records the music of its own web player.</string>
</dict>
</plist>
PLIST
plutil -lint "$bundle/Contents/Info.plist"

# Ad-hoc signature without a developer account; Gatekeeper still asks once before the first
# start.
codesign --force --sign - "$bundle"
codesign --verify --verbose "$bundle"

# ditto keeps the bundle structure, permissions and signature inside the archive.
archive="$out/openAudioLibrary-macos-$(uname -m)-v$version.zip"
ditto -c -k --keepParent "$bundle" "$archive"

if [ "$standalone" -eq 1 ]; then
    mkdir -p builds/macos
    cp "$archive" builds/macos/
fi

echo "App: $bundle"
echo "Archiv: $archive"
