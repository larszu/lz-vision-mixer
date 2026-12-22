#!/bin/bash
# macOS-App mit eigener GStreamer-Laufzeit als DMG (App in „Applications“ ziehen).
# Vorher: packaging/gstreamer-macos.sh sdk und cargo build --release mit dessen PKG_CONFIG_PATH.
# Ohne Signier-Secrets wird ad hoc signiert (siehe mac-signing.sh), mit ihnen signiert und notarisiert.
set -euo pipefail
cd "$(dirname "$0")/.."
arch=$(uname -m)                                   # arm64 | x86_64
label=$([[ $arch == arm64 ]] && echo arm64 || echo x64)
bin=engine/target/release/lz-vision-mixer
version=$(sed -n 's/^version = "\(.*\)"/\1/p' engine/Cargo.toml | head -1)
dest=target/desktop
app="$dest/LZ Vision Mixer.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
swiftc -O -target "$arch-apple-macos13.0" packaging/Launcher.swift -o "$app/Contents/MacOS/Launcher"
cp "$bin" "$app/Contents/MacOS/"
cp LICENSE "$app/Contents/Resources/"

iconset=$(mktemp -d)/lz-vision-mixer.iconset
mkdir -p "$iconset"
for s in 16 32 128 256 512; do
  sips -z $s $s packaging/icon/lz-vision-mixer-1024.png --out "$iconset/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) packaging/icon/lz-vision-mixer-1024.png --out "$iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/lz-vision-mixer.icns"

cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Launcher</string>
<key>CFBundleIdentifier</key><string>de.larszumpe.lz-vision-mixer</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleName</key><string>LZ Vision Mixer</string>
<key>CFBundleDisplayName</key><string>LZ Vision Mixer</string>
<key>CFBundleIconFile</key><string>lz-vision-mixer</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>LSUIElement</key><true/>
<key>NSCameraUsageDescription</key><string>Use cameras and capture devices as mixer inputs</string>
<key>NSMicrophoneUsageDescription</key><string>Use microphones and audio interfaces in the mix</string>
<key>NSLocalNetworkUsageDescription</key><string>Send and receive NDI, SRT and control commands on the local network</string>
<key>NSScreenCaptureUsageDescription</key><string>Use a screen as a mixer input</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"

# GStreamer ins Bündel (ohne GPL-Teile) und das Programm darauf verweisen
packaging/gstreamer-macos.sh bundle "$app" "$arch"
exe="$app/Contents/MacOS/lz-vision-mixer"
while read -r rp; do install_name_tool -delete_rpath "$rp" "$exe"; done < <(otool -l "$exe" | awk '/LC_RPATH/ {getline; getline; print $2}')
install_name_tool -add_rpath @executable_path/../Frameworks/GStreamer/lib "$exe"

# Signieren: von innen nach außen
source packaging/mac-signing.sh
while IFS= read -r -d '' f; do
  codesign --force "${sign_app[@]}" "$f"
done < <(find "$app/Contents/Frameworks/GStreamer" -type f \( -name '*.dylib' -o -name '*.so' \) -print0)
codesign --force "${sign_worker[@]}" "$app/Contents/Frameworks/GStreamer/libexec/gst/gst-plugin-scanner"
codesign --force "${sign_worker[@]}" "$exe"
codesign --force "${sign_app[@]}" "$app"
codesign --verify --deep --strict "$app"

# Prüfung in sauberer Umgebung: kein Homebrew im PATH, keine DYLD-Variablen
packaging/macos-check.sh "$app"

if [[ -n "${signing_dir:-}" ]]; then
  ditto -c -k --keepParent "$app" "$dest/notarize.zip"
  notarize "$dest/notarize.zip" "$app"
  rm -f "$dest/notarize.zip"
  spctl --assess --type execute --verbose "$app"
fi

dmg="$dest/lz-vision-mixer-$version-macos-$label.dmg"
stage=$(mktemp -d)/stage
mkdir -p "$stage"
ditto "$app" "$stage/LZ Vision Mixer.app"
ln -s /Applications "$stage/Applications"
cp packaging/MAC-README.txt "$stage/README.txt"
rm -f "$dmg"
hdiutil create -volname "LZ Vision Mixer $version" -srcfolder "$stage" -fs HFS+ -format UDZO -imagekey zlib-level=9 -ov "$dmg"
if [[ -n "${signing_dir:-}" ]]; then
  codesign --force "${sign_app[@]}" "$dmg"
  notarize "$dmg" "$dmg"
fi
echo "→ $dmg ($(du -h "$dmg" | cut -f1))"
