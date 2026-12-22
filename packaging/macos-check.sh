#!/bin/bash
# Prüft eine fertige LZ Streamer.app wie auf einem frischen Mac: PATH ohne Homebrew, keine
# DYLD-Variablen, jede Bibliothek aus dem Bündel oder dem System, GStreamer lädt die eigenen Plugins.
set -euo pipefail
app=${1:?App}
exe="$app/Contents/MacOS/lz-vision-mixer"
bad=0
while IFS= read -r -d '' f; do
  file "$f" | grep -q 'Mach-O' || continue
  while read -r dep; do
    case "$dep" in
      /usr/lib/*|/System/*|@rpath/*|@executable_path/*|@loader_path/*) ;;
      *) echo "$(basename "$f"): $dep liegt außerhalb von Bündel und System" >&2; bad=1 ;;
    esac
  done < <(otool -L "$f" | tail -n +2 | awk '{print $1}')
  if otool -l "$f" | awk '/LC_RPATH/ {getline; getline; print $2}' | grep -Ev '^(@(executable|loader)_path|/usr/lib/)'; then
    echo "$(basename "$f"): absoluter rpath im Bündel" >&2; bad=1
  fi
done < <(find "$app/Contents" -type f -print0)
[[ $bad == 0 ]] || exit 1
home=$(mktemp -d)
run() { env -i HOME="$home" PATH=/usr/bin:/bin:/usr/sbin:/sbin TMPDIR="${TMPDIR:-/tmp}" "$@"; }
run "$exe" --version
# Engine kurz starten und die Fähigkeiten abfragen
log="$home/engine.log"
env -i HOME="$home" PATH=/usr/bin:/bin:/usr/sbin:/sbin TMPDIR="${TMPDIR:-/tmp}" "$exe" --no-config --listen 127.0.0.1:4295 --osc off >"$log" 2>&1 &
pid=$!
state=
for _ in $(seq 1 60); do
  state=$(curl -fsS -m 2 http://127.0.0.1:4295/api/state 2>/dev/null) && break
  kill -0 $pid 2>/dev/null || break
  sleep 0.5
done
kill -INT $pid 2>/dev/null || true
for _ in $(seq 1 20); do kill -0 $pid 2>/dev/null || break; sleep 0.5; done
kill -9 $pid 2>/dev/null || true
wait $pid 2>/dev/null || true
[[ -n "$state" ]] || { cat "$log" >&2; echo "Engine startet nicht aus dem Bündel" >&2; exit 1; }
encoders=$(printf '%s' "$state" | python3 -c 'import json,sys; c=json.load(sys.stdin)["capabilities"]; print(" ".join(c["encoders"])); print("ndi" if c["ndi"] else "", "decklink" if c["decklink"] else "", "srt" if c["srt"] else "")')
echo "Fähigkeiten: $encoders"
# ndisrc meldet sich erst mit installierter NDI-Runtime an; hier zählt, dass das Plugin im Bündel liegt
[[ -f "$app/Contents/Frameworks/GStreamer/lib/gst-plugins/libgstndi.dylib" ]] || { echo "NDI-Plugin fehlt im Bündel" >&2; exit 1; }
for need in vtenc_h264_hw openh264enc avenc_aac srt decklink; do
  [[ " $(echo $encoders) " == *" $need "* ]] || { echo "$need fehlt im Bündel" >&2; exit 1; }
done
if grep -qi 'no such element\|could not load\|Library not loaded' "$log"; then cat "$log" >&2; echo "Bausteine fehlen im Bündel" >&2; exit 1; fi
if grep -rl '/opt/homebrew' "$home" 2>/dev/null; then echo "Homebrew-Pfad in der Registry" >&2; exit 1; fi
reg=$(find "$home" -name 'gst-registry-*.bin')
LC_ALL=C grep -a -q 'Frameworks/GStreamer/lib/gst-plugins' $reg || { echo "Registry zeigt nicht ins Bündel" >&2; exit 1; }
echo "Saubere Umgebung: ok"
rm -rf "$home"
