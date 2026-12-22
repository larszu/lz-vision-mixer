#!/bin/bash
# Offizielle GStreamer-Laufzeit für macOS (gstreamer.freedesktop.org) holen, zum Bauen bereitlegen
# und ohne GPL-Teile in die App legen. Niemand muss vorher Homebrew oder GStreamer installieren.
#
#   packaging/gstreamer-macos.sh sdk                 → target/gstreamer/sdk (zum Bauen; gibt PKG_CONFIG_PATH aus)
#   packaging/gstreamer-macos.sh bundle <App> <arch> → <App>/Contents/Frameworks/GStreamer
#
# Nicht mitgeliefert: die GPL-Pakete der Laufzeit (codecs-gpl, codecs-gpl-restricted, dvd: x264, x265,
# a52dec, dtsdec, dvdread, resindvd) werden gar nicht erst übernommen; zusätzlich fliegt
# jedes Plugin raus, dessen eingetragene Lizenz GPL lautet. Ohne Python, Devtools, GES, Header. libav (FFmpeg) ist
# in diesem Bau LGPL 2.1. Die Prüfung am Ende bricht ab, wenn doch etwas GPL-Lizenziertes drin ist.
set -euo pipefail
cd "$(dirname "$0")/.."

GST_VERSION=1.26.11
RT_PKG=gstreamer-1.0-$GST_VERSION-universal.pkg
RT_SHA=bd6f3ad26126a6db726608f15622efaec383d672daa0a309775785d42c326f9c
DEV_PKG=gstreamer-1.0-devel-$GST_VERSION-universal.pkg
DEV_SHA=5135a7bc87a75a512f0017aa52e9774d47a5d3eca380210b815d5dc0648bb7bf
BASE=https://gstreamer.freedesktop.org/data/pkg/osx/$GST_VERSION
# gstreamer.freedesktop.org behält je Reihe nur die neueste Fassung: verschwindet diese, Version und
# SHA-256 hier und in .github/workflows/release.yml anpassen.
WORK=target/gstreamer
CACHE=${GST_CACHE:-$WORK/cache}
PREFIX=/Library/Frameworks/GStreamer.framework/Versions/1.0

# Pakete der Laufzeit, die in die App kommen (die übrigen: python, devtools, editing, dvd)
RUNTIME_PARTS=(base-system-1.0 base-crypto gstreamer-1.0-core gstreamer-1.0-system gstreamer-1.0-playback
  gstreamer-1.0-codecs gstreamer-1.0-codecs-restricted gstreamer-1.0-effects gstreamer-1.0-net
  gstreamer-1.0-net-restricted gstreamer-1.0-capture gstreamer-1.0-encoding gstreamer-1.0-libav
  gstreamer-1.0-visualizers)
# GPL-Bibliotheken, die nie in die App dürfen (Namensanfang in lib/)
GPL_LIBS=(libx264 libx265 liba52 libdca libdvdread libdvdnav libmpeg2 libfdk)

fetch() {
  local name=$1 sha=$2 f="$CACHE/$1"
  mkdir -p "$CACHE"
  if [[ ! -f "$f" ]] || [[ "$(shasum -a 256 "$f" | cut -d' ' -f1)" != "$sha" ]]; then
    curl -fsSL --retry 5 --retry-delay 5 -o "$f.part" "$BASE/$name"
    mv "$f.part" "$f"
  fi
  [[ "$(shasum -a 256 "$f" | cut -d' ' -f1)" == "$sha" ]] || { echo "SHA-256 von $name stimmt nicht" >&2; exit 1; }
}

expand() { # <pkg> <dir>
  [[ -d "$2" ]] || pkgutil --expand-full "$CACHE/$1" "$2"
}

cmd_sdk() {
  fetch "$RT_PKG" "$RT_SHA"
  fetch "$DEV_PKG" "$DEV_SHA"
  expand "$RT_PKG" "$WORK/rt"
  expand "$DEV_PKG" "$WORK/dev"
  local sdk=$WORK/sdk
  if [[ ! -f "$sdk/.fertig" ]]; then
    rm -rf "$sdk"; mkdir -p "$sdk"
    for p in "$WORK"/rt/*.pkg/Payload "$WORK"/dev/*.pkg/Payload; do
      [[ -d "$p/lib" || -d "$p/include" ]] || continue
      ditto "$p" "$sdk"
    done
    # pkg-config-Dateien zeigen auf /Library/Frameworks; hier auf den entpackten Ordner umbiegen
    local abs; abs=$(cd "$sdk" && pwd)
    find "$sdk/lib/pkgconfig" -name '*.pc' -exec sed -i '' "s|$PREFIX|$abs|g" {} +
    touch "$sdk/.fertig"
  fi
  echo "PKG_CONFIG_PATH=$(cd "$sdk" && pwd)/lib/pkgconfig"
  echo "GST_SDK_LIB=$(cd "$sdk" && pwd)/lib"
}

is_gpl_lib() { local n; n=$(basename "$1"); for g in "${GPL_LIBS[@]}"; do [[ "$n" == "$g"* ]] && return 0; done; return 1; }

cmd_bundle() {
  local app=$1 arch=$2
  [[ -d "$WORK/rt" ]] || { echo "zuerst: $0 sdk" >&2; exit 1; }
  # Ein einfacher Ordner statt GStreamer.framework: in Contents/Frameworks darf nur Code liegen,
  # die Zertifikatsliste kommt nach Contents/Resources/gstreamer.
  local root="$app/Contents/Frameworks/GStreamer" res="$app/Contents/Resources/gstreamer"
  rm -rf "$root" "$res"; mkdir -p "$root" "$res"
  local stage="$WORK/stage-$arch"
  rm -rf "$stage"; mkdir -p "$stage"
  for part in "${RUNTIME_PARTS[@]}"; do
    local p="$WORK/rt/$part-$GST_VERSION-universal.pkg/Payload"
    [[ -d "$p" ]] || { echo "Paketteil $part fehlt" >&2; exit 1; }
    ditto "$p" "$stage"
  done
  cp "$stage/etc/ssl/certs/ca-certificates.crt" "$res/"

  # Plugins nach ihrer eingetragenen Lizenz aussortieren (mit dem gst-inspect aus dem SDK)
  local inspect=$WORK/sdk/bin/gst-inspect-1.0
  [[ -x "$inspect" ]] || { echo "gst-inspect-1.0 fehlt im SDK" >&2; exit 1; }
  local removed=()
  for plugin in "$stage"/lib/gstreamer-1.0/*.dylib; do
    local lic
    lic=$(GST_PLUGIN_SYSTEM_PATH_1_0= GST_REGISTRY_1_0="$WORK/inspect-registry.bin" "$inspect" "$plugin" 2>/dev/null | awk '/^  License/ {l=$2} END {print l}' || true)
    [[ -n "$lic" ]] || { echo "Lizenz von $(basename "$plugin") unbekannt" >&2; exit 1; }
    if [[ "$lic" == GPL ]]; then removed+=("$(basename "$plugin")"); rm -f "$plugin"; fi
  done
  echo "GPL-Plugins entfernt: ${removed[*]:-keine}"

  # Nur, was zur Laufzeit gebraucht wird
  # Ordnernamen ohne Punkt: codesign hielte „gstreamer-1.0“ in Contents/Frameworks für ein Bündel.
  mkdir -p "$root/lib" "$root/libexec/gst"
  find "$stage/lib" -maxdepth 1 -name '*.dylib' -type f -print0 | while IFS= read -r -d '' f; do
    is_gpl_lib "$f" || cp "$f" "$root/lib/"
  done
  # Versions-Symlinks der Bibliotheken übernehmen (@rpath/libfoo.0.dylib zeigt oft auf libfoo.0.N.dylib)
  find "$stage/lib" -maxdepth 1 -name '*.dylib' -type l -print0 | while IFS= read -r -d '' f; do
    is_gpl_lib "$f" || cp -P "$f" "$root/lib/"
  done
  ditto "$stage/lib/gstreamer-1.0" "$root/lib/gst-plugins"
  find "$root/lib/gst-plugins" ! -name '*.dylib' -type f -delete
  mkdir -p "$root/lib/gio/modules"
  cp "$stage"/lib/gio/modules/*.so "$root/lib/gio/modules/"
  cp "$stage/libexec/gstreamer-1.0/gst-plugin-scanner" "$root/libexec/gst/"
  # Python-Bindungen der Laufzeit gehören nicht dazu
  rm -f "$root"/lib/libpython* "$root"/lib/gst-plugins/libgstpython.dylib
  # Doppelte Kopien ohne Versionsnummer (libfoo.dylib = libfoo.1.dylib) braucht nur der Linker
  for f in "$root"/lib/*.dylib; do
    local base=${f%.dylib}
    [[ "$base" =~ \.[0-9]+$ ]] && continue
    for v in "$base".*.dylib; do
      if [[ -f "$v" && ! -L "$f" ]] && cmp -s "$f" "$v"; then rm -f "$f"; break; fi
    done
  done
  # Lizenztexte der mitgelieferten Bestandteile (aus dem SDK; ohne die weggelassenen GPL-Teile)
  mkdir -p "$res/licenses"
  for d in "$WORK"/sdk/share/licenses/*; do
    case "$(basename "$d")" in
      a52dec|libdca|libdvdnav|libdvdread|x264|x265|x265-src|gst-python-1.0|pycairo|pygobject|gst-devtools-1.0|gst-editing-services-1.0|gst-shell|dump-versions|pkg-config|gobject-introspection) ;;
      *) cp -R "$d" "$res/licenses/" ;;
    esac
  done
  # verwaiste Symlinks (Ziel war GPL) entfernen
  find "$root/lib" -type l ! -exec test -e {} \; -delete

  # Auf eine Architektur verkleinern
  while IFS= read -r -d '' f; do
    if lipo -info "$f" 2>/dev/null | grep -q 'Architectures in the fat file'; then
      lipo -thin "$arch" "$f" -output "$f.thin" && mv "$f.thin" "$f"
    fi
  done < <(find "$root" -type f -print0)
  rm -rf "$stage"
  check_bundle "$root"
}

# Jede Abhängigkeit muss im Bündel oder im System liegen; keine GPL-Bibliothek.
check_bundle() {
  local root=$1 bad=0
  # Abhängigkeiten aller Mach-O-Dateien (in Python: bash 3.2 stürzt bei Hunderten Prozess-Substitutionen ab)
  python3 - "$root" "${GPL_LIBS[@]}" <<'PY' || bad=1
import os, subprocess, sys
root, gpl = sys.argv[1], sys.argv[2:]
bad = False
for d, _, files in os.walk(root):
    for n in files:
        f = os.path.join(d, n)
        if os.path.islink(f) or not (n.endswith(('.dylib', '.so')) or os.access(f, os.X_OK)):
            continue
        out = subprocess.run(['otool', '-L', f], capture_output=True, text=True).stdout.splitlines()[1:]
        for line in out:
            dep = line.strip().split(' ')[0]
            if dep == '@rpath/' + n or dep.startswith(('/usr/lib/', '/System/')):
                pass
            elif dep.startswith('@rpath/'):
                if not os.path.exists(os.path.join(root, 'lib', dep[7:])):
                    print(f'{n}: {dep} fehlt im Bündel', file=sys.stderr); bad = True
            else:
                print(f'{n}: {dep} zeigt aus dem Bündel heraus', file=sys.stderr); bad = True
            if any(os.path.basename(dep).startswith(g) for g in gpl):
                print(f'{n} braucht GPL-Bibliothek {dep}', file=sys.stderr); bad = True
sys.exit(1 if bad else 0)
PY
  local avcodec="" gpl=""
  for f in "$root"/lib/libavcodec.*.dylib; do if [[ -f "$f" ]]; then avcodec=$f; fi; done
  if [[ -n "$avcodec" ]]; then
    gpl=$(LC_ALL=C grep -a -o -m1 'libavcodec license: [A-Za-z0-9 .]*' "$avcodec" || true)
  fi
  [[ -n "$gpl" ]] || { echo "Lizenzkennung von libavcodec nicht gefunden" >&2; bad=1; }
  [[ -z "$gpl" || "$gpl" == *LGPL* ]] || { echo "libavcodec ist nicht LGPL: $gpl" >&2; bad=1; }
  # Jedes Plugin muss aus dem Bündel heraus laden (sonst landet es auf der schwarzen Liste)
  local black
  black=$(GST_PLUGIN_SYSTEM_PATH_1_0="$root/lib/gst-plugins" GST_PLUGIN_SCANNER_1_0="$root/libexec/gst/gst-plugin-scanner" \
    GST_REGISTRY_1_0="$WORK/check-registry.bin" "$WORK/sdk/bin/gst-inspect-1.0" -b 2>/dev/null | grep -v '^Total\|^$\|Blacklisted' || true)
  rm -f "$WORK/check-registry.bin"
  [[ -z "$black" ]] || { echo "Plugins laden nicht aus dem Bündel: $black" >&2; bad=1; }
  [[ $bad == 0 ]] || exit 1
  echo "GStreamer-Bündel geprüft: $(du -sh "$root" | cut -f1), $(ls "$root"/lib/gst-plugins | wc -l | tr -d ' ') Plugins"
}

case "${1:-}" in
  sdk) cmd_sdk ;;
  bundle) cmd_bundle "${2:?App}" "${3:?arm64|x86_64}" ;;
  *) echo "Aufruf: $0 sdk | bundle <App> <arm64|x86_64>" >&2; exit 1 ;;
esac
