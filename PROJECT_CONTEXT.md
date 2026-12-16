# PROJECT_CONTEXT – lz-vision-mixer
Stand 2026-12-16 · erzeugt aus Issues, PRs, Doku, git log, Memory (keine Chats) · Verifikationsstatus je Punkt: getestet / nur gebaut / unklar

## Zweck, Zielgruppe, Reife, Version
- Software-Bildmischer im Sinne von vMix: beliebig viele Eingänge, Preview/Programm mit Easing-Übergängen, Video folgt Audio für Podcasts und Talkrunden, EBU-OGraf-Grafiken, Overlays mit Keying, Multiview; Ausgänge DeckLink-SDI, NDI, SRT, RTMP, Aufnahme (README). Rust-GStreamer-Engine (engine/), React-Web-UI (ui/, per rust-embed eingebettet), Electron-Grafik-App (renderer/), macOS, Windows, Linux.
- Gebaut, um später SMPTE ST 2110 aufzunehmen (README; Memory: lz-vision-mixer: Nutzer hat keine ST-2110-Hardware, Stufen 2 und 3 später).
- Zielgruppe: unbelegt außer Podcasts, Talkrunden, Panels (README "Video follows audio") und Live-Events (Intercom-Verbund).
- Lizenz MIT (LICENSE, README); Repo derzeit öffentlich (gh repo view).
- Version: neuester Release v0.4.1 vom 2026-10-14 (gh release); v0.1.0, v0.3.0, v0.4.0 sind Entwürfe. engine/Cargo.toml steht auf 0.1.0; seit PR #7 (2026-10-28) kein neuer Tag.

## Entscheidungen (Datum, Quelle, wer: Nutzer/KI)
- 2026-10-13 Start als GStreamer-Engine in Rust mit Web-UI; Easing identisch zu lz-switcher-motion halten (Commit 66f24fe; Memory: lz-vision-mixer).
- 2026-10-14 Video folgt Audio, Mikrofone, OGraf-Grafiken, neues LZM-Design (PR #1); Kanalzug, Lip-Sync, OSC auf 127.0.0.1:4210, Audio-Ausgang, Live-Untertitel (PR #2); unbegrenzte Eingänge/Mikros, alle Streamarten, Dateidialog, Last und Prognose (PR #3); Stereo-Mikros (PR #4); T-Bar als echter Hebel (PR #5).
- 2026-10-28 PR #7: Keying, Key/Screen-Ausgänge, Snapshots, Makros, Trigger, Mediaplayer, ISO, Wipes/Stinger, Aux-Busse, TSL-Tally, Instant Replay (von Lars per admin-Merge, weil Actions-Budget erschöpft; Memory: lz-vision-mixer).
- 2026-10-28 Scopes nicht nachbauen, sondern an lz-scopes ausgeben (#12, #13; Nutzer-Entscheidung aus Abgleich mit vMix, Nageru, Voctomix, OBS).
- 2026-10-30 MXL als Einstieg der Suite: Mischer gibt PGM/PVW als MXL-Flows aus, Bridge zeigt sie lesend (Memory: lz-vision-mixer; nur Vorschlag, nicht gebaut).
- Fremd-Ideenquellen nur als Konzept (eiviz, atem-ip-patchbay, ZoomISO-Idee): #17, #20, #21.

## Abgelehnt oder verworfen (mit Grund)
- Festes 8-Slot-Modell: durch unbegrenzte dynamische Eingänge ersetzt (PR #3).
- GStreamer audiodynamic für Sprache: nur Waveshaper, durch eigenes lzstrip mit RNNoise ersetzt (Memory: lz-vision-mixer).
- Software-ProRes in 1080p50: zu langsam, MOV nutzt vtenc_prores (Memory: lz-vision-mixer).
- Fragmentiertes mp4mux: verlor den Video-Startoffset (150 ms), ersetzt durch robustes mp4mux mit reserved-moov (Memory: lz-vision-mixer).
- Eigene Scopes im Mischer: ausdrücklich nicht (#12, #13).

## Bekannte Bugs und Grenzen
- Keine DeckLink-Karte und keine NDI-Laufzeit auf dem Entwicklungs-Mac, daher DeckLink-Pfade ungeprüft (Memory: lz-vision-mixer).
- Windows-Release hing am GStreamer-MSI-Download von freedesktop.org (HTTP/2-Abbrüche); Cache und HTTP/1.1-Resume eingebaut, "noch nicht grün" (Memory, Commits 4372b77 bis 411189a; aktueller Stand unbelegt, drei Release-Entwürfe).
- Engine bettet UI ein: nach UI-Build Engine neu bauen; Mock `npm run mock` belegt ebenfalls Port 4195 (Memory).
- interaudiosrc verbraucht Samples, mehrere Leser teilen sie sich; Ton lag zunächst 1,15 s hinter dem Bild, danach auf 2 bis 5 ms (MOV/PCM) bzw. 36 bis 53 ms (MP4) gesenkt (Memory).
- Ausgänge und Video folgt Audio starten nicht automatisch nach Neustart (README).
- Intern 8-Bit 4:2:0 (README).
- Sechs offene Dependabot-PRs (#23 bis #28, CI dort grün).

## Verifikationsstand je Kernfunktion
| Funktion | Stand | Beleg |
| --- | --- | --- |
| Testbilder, SRT aus/ein, Aufnahme MP4 und ProRes, Übergänge, Overlays, Fade to Black, VFA, OGraf-Lower-Third | getestet am Mac (M1 Pro) | README "Status" |
| Keying, Key-Ausgänge, Snapshots, Makros, Trigger, Replay, ISO, Aux, TSL | gebaut, nur teilweise getestet | PR #7, README "Status" (Satz dort abgeschnitten gelesen), Memory |
| DeckLink-Ein/Ausgang | unklar, keine Hardware | Memory |
| NDI | nur Erkennung getestet | README "Status" |
| Live-Untertitel per OSC vom Intercom | gebaut | PR #2; Gegenseite lz-Broadcast-intercom PR #41 |
| CI (ui, renderer, engine) | getestet für Dependabot-PRs, auf main seit PR #7 unklar | ci.yml, gh run list |
| Windows/Linux-Release | unklar | release.yml, Entwürfe |
| ST 2110 | nicht gebaut, nur reserviert | README |

## Abhängigkeiten zu anderen LZ-Repos
- lz-Broadcast-intercom: Live-Untertitel (OSC `/lzvm/caption`), Programm-Kanal, Keyword-Regeln.
- lz-presenter: OGraf-Grafiken (Lyrics) lauffähig.
- lz-switcher-motion: gleiche Easing-Kurven.
- lz-scopes: Scope-Ausgang geplant (#13), LUT-Format (#12).
- lz-camera-bridge / DMF: MXL, TSL-Tally (Memory).

## Offene Punkte (Issues)
#22 Remote-Regie mit redundantem Kameraeingang und Review-Ausgang testen · #21 Videokonferenz-Gäste als ISO-Quellen · #20 ATEM-Protokoll: Bibliotheken, Spezifikation · #19 Vergleich Osee GoStream, Broadcast Browser, ATEM-Easing, Ultranet-FPGA · #18 Web-Multiview auswerten · #17 Vergleich eiviz und ATEM-IP-Patchbay · #13 Scope-Ausgang an LZ Scopes · #12 Farbkorrektur und Crop pro Eingang · #6 Graphics alles mitliefern (nur Bild im Issue, Inhalt unklar).

## Widersprüche Doku/Code
- Memory nennt das Repo "am 28.10.2026 privat", gh zeigt PUBLIC mit MIT-Lizenz (Memory: lz-vision-mixer, gh repo view); Memory oder Sichtbarkeit nicht mehr aktuell.
- Memory nennt "8 Slots", README und PR #3 "beliebig viele Eingänge".
- engine/Cargo.toml 0.1.0, Release v0.4.1 (Cargo.toml, gh release); Release-Notes verweisen auf PR #4, PR #7 steht in keinem Release.
