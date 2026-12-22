#!/bin/bash
# Ubuntu-Paket (.deb): Engine ohne Terminalfenster, GStreamer kommt über die Paketabhängigkeiten aus Ubuntu.
set -euo pipefail
cd "$(dirname "$0")/.."
bin=engine/target/release/lz-vision-mixer
v=$("$bin" --version | awk '{print $2}')
pkg=$(mktemp -d)
trap 'rm -rf "$pkg"' EXIT
mkdir -p target/desktop "$pkg/DEBIAN" "$pkg/usr/bin" "$pkg/usr/share/applications" "$pkg/usr/share/icons/hicolor/256x256/apps" "$pkg/usr/share/doc/lz-vision-mixer"
install -m 755 "$bin" "$pkg/usr/bin/"
install -m 644 LICENSE README.md "$pkg/usr/share/doc/lz-vision-mixer/"
python3 -c "from PIL import Image; Image.open('packaging/icon/lz-vision-mixer-1024.png').resize((256,256)).save('$pkg/usr/share/icons/hicolor/256x256/apps/lz-vision-mixer.png')" 2>/dev/null \
  || convert packaging/icon/lz-vision-mixer-1024.png -resize 256x256 "$pkg/usr/share/icons/hicolor/256x256/apps/lz-vision-mixer.png"
# Ein zweiter Start öffnet nur die Oberfläche der laufenden Engine; „Quit“ im Kontextmenü des Symbols.
cat >"$pkg/usr/share/applications/lz-vision-mixer.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=LZ Vision Mixer
Comment=Software vision mixer with a browser UI
Exec=/usr/bin/lz-vision-mixer --open
Icon=lz-vision-mixer
Categories=AudioVideo;Video;
Terminal=false
Actions=open;quit;

[Desktop Action open]
Name=Open web UI
Exec=xdg-open http://127.0.0.1:4195/

[Desktop Action quit]
Name=Quit LZ Vision Mixer
Exec=pkill -INT -x lz-vision-mixer
DESKTOP
cat >"$pkg/DEBIAN/control" <<CONTROL
Package: lz-vision-mixer
Version: $v
Section: video
Priority: optional
Architecture: amd64
Maintainer: Lars Zumpe <larszu@users.noreply.github.com>
Depends: libc6 (>= 2.39), libgstreamer1.0-0 (>= 1.24), libgstreamer-plugins-base1.0-0, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-libav, xdg-utils
Recommends: gstreamer1.0-plugins-ugly
Description: LZ Vision Mixer software vision mixer with browser UI
CONTROL
chmod 755 "$pkg" "$pkg/DEBIAN"
dpkg-deb --root-owner-group --build "$pkg" "target/desktop/lz-vision-mixer-$v-linux-amd64.deb"
