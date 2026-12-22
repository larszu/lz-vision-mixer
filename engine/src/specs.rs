//! Source and output specs → GStreamer launch descriptions.
//!
//! Every input runs in a pipeline of its own that ends in an inter sink; the
//! mixer reads it back with an inter source. That is the frame sync: the
//! mixer runs on its own clock, repeats or drops frames of a source that runs
//! fast or slow, and shows black if a source dies — without the source being
//! able to stall the programme. Outputs work the same way in reverse.

use crate::format::Format;
use anyhow::{bail, Result};

/// Inter-audio buffering. The default (1 s buffer) lets audio fall a second
/// behind the picture; measured 1.15 s at 1080p50 before this was set.
pub const INTER_AUDIO: &str = "buffer-time=50000000 latency-time=20000000 period-time=10000000";
pub const AUDIO_CAPS: &str = "audio/x-raw,format=F32LE,rate=48000,channels=2,layout=interleaved";
/// Internal picture format. 8-bit 4:2:0 for now; 10-bit 4:2:2 is planned.
pub const VIDEO_FORMAT: &str = "I420";

/// Quotes a value for a launch line.
pub fn q(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn video_tail(f: &Format, slot: usize) -> String {
    format!(
        "videoconvert ! videoscale add-borders=true ! videorate ! {} ! queue max-size-buffers=3 leaky=downstream ! intervideosink channel=in{slot} async=false",
        f.caps(VIDEO_FORMAT)
    )
}

pub fn audio_tail(slot: usize) -> String {
    format!(
        "audioconvert ! audioresample ! {AUDIO_CAPS} ! queue ! interaudiosink channel=ain{slot} async=false"
    )
}

pub fn silence(slot: usize) -> String {
    format!("audiotestsrc is-live=true wave=silence ! {}", audio_tail(slot))
}

#[derive(Debug, Clone, PartialEq)]
pub struct InputPlan {
    pub launch: String,
    /// Seek back to the start on end of stream.
    pub looping: bool,
    /// Try again after an error (live sources that may come back).
    pub retry: bool,
    /// Suggested slot name.
    pub name: String,
}

pub fn input(spec: &str, f: &Format, slot: usize, has: impl Fn(&str) -> bool) -> Result<InputPlan> {
    let (kind, rest) = spec.split_once(':').unwrap_or((spec, ""));
    let v = video_tail(f, slot);
    let a = audio_tail(slot);
    let plan = |launch: String, looping, retry, name: String| Ok(InputPlan { launch, looping, retry, name });
    match kind {
        "test" => {
            let (pattern, tone) = match rest {
                "smpte" | "" => ("smpte", true),
                "bars" => ("smpte100", true),
                "ball" => ("ball", false),
                "black" => ("black", false),
                "snow" => ("snow", false),
                other => bail!("unknown test pattern '{other}'"),
            };
            let audio = if tone {
                format!("audiotestsrc is-live=true wave=sine freq=1000 volume=0.125 ! {a}")
            } else {
                silence(slot)
            };
            plan(
                format!("videotestsrc is-live=true pattern={pattern} ! {v} {audio}"),
                false,
                false,
                format!("Test {}", if rest.is_empty() { "smpte" } else { rest }),
            )
        }
        "decklink" => {
            if !has("decklinkvideosrc") {
                bail!("DeckLink support is not available (GStreamer decklink plugin missing)");
            }
            let n: u32 = rest.parse().map_err(|_| anyhow::anyhow!("decklink:<device number>"))?;
            plan(
                format!(
                    "decklinkvideosrc device-number={n} mode=auto connection=auto ! {v} decklinkaudiosrc device-number={n} channels=2 ! {a}"
                ),
                false,
                true,
                format!("DeckLink {}", n + 1),
            )
        }
        "ndi" => {
            if !has("ndisrc") {
                bail!("NDI is not available: install the NDI runtime from ndi.video");
            }
            if rest.is_empty() {
                bail!("ndi:<source name>");
            }
            plan(
                format!(
                    "ndisrc ndi-name={} ! ndisrcdemux name=d d.video ! queue ! {v} d.audio ! queue ! {a}",
                    q(rest)
                ),
                false,
                true,
                rest.to_string(),
            )
        }
        "file" | "image" => {
            let path = std::path::Path::new(rest);
            if !path.exists() {
                bail!("file not found: {rest}");
            }
            let uri = gstreamer::glib::filename_to_uri(path, None)?.to_string();
            let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            if kind == "image" {
                plan(
                    format!("uridecodebin3 uri={} name=d d. ! imagefreeze is-live=true ! {v} {}", q(&uri), silence(slot)),
                    false,
                    false,
                    name,
                )
            } else {
                // Delayed links: uridecodebin's pads appear later; videoconvert
                // and audioconvert only accept their kind, so each pad finds
                // the right branch. A file without audio leaves that branch
                // unlinked, which the async=false sink tolerates.
                plan(format!("uridecodebin3 uri={} name=d d. ! {v} d. ! {a}", q(&uri)), true, false, name)
            }
        }
        "screen" => {
            // Whole display; window capture has no portable GStreamer source.
            let n: u32 = if rest.is_empty() { 0 } else { rest.parse().map_err(|_| anyhow::anyhow!("screen:<display number>"))? };
            let src = if has("avfvideosrc") {
                format!("avfvideosrc capture-screen=true capture-screen-cursor=true device-index={n}")
            } else if has("d3d11screencapturesrc") {
                format!("d3d11screencapturesrc monitor-index={n} show-cursor=true ! d3d11download")
            } else if has("pipewiresrc") {
                "pipewiresrc".to_string()
            } else if has("ximagesrc") {
                "ximagesrc use-damage=false show-pointer=true".to_string()
            } else {
                bail!("no screen capture available on this system");
            };
            plan(format!("{src} ! {v} {}", silence(slot)), false, true, format!("Screen {}", n + 1))
        }
        "sdp" => {
            // RTP described by an SDP file (also AES67 / ST 2110-30 audio-only streams).
            let path = std::path::Path::new(rest);
            if !path.exists() {
                bail!("SDP file not found: {rest}");
            }
            let uri = gstreamer::glib::filename_to_uri(path, None)?.to_string();
            let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            plan(format!("uridecodebin3 uri={} name=d d. ! {v} d. ! {a}", q(&uri)), false, true, name)
        }
        "whep" => {
            if !has("whepclientsrc") {
                bail!("WebRTC (WHEP) is not available (GStreamer webrtc plugins missing)");
            }
            if rest.is_empty() {
                bail!("whep:<endpoint URL>");
            }
            plan(
                format!("whepclientsrc signaller::whep-endpoint={} name=d d. ! {v} d. ! {a}", q(rest)),
                false,
                true,
                "WebRTC".into(),
            )
        }
        "web" => {
            // A web page, rendered by the graphics app and streamed back as raw BGRA over TCP.
            if !(rest.starts_with("http://") || rest.starts_with("https://")) {
                bail!("web:<http(s) URL>");
            }
            // Pages paint only when they change: no clock sync, the newest picture counts
            // (stamped at the frame rate, slow pages would otherwise be dropped as late).
            let v = v.replace("async=false", "async=false sync=false");
            plan(
                format!(
                    "tcpserversrc name=websrc host=127.0.0.1 port=0 ! rawvideoparse format=bgra width={} height={} framerate={}/{} ! {v} {}",
                    f.width, f.height, f.fps_n, f.fps_d, silence(slot)
                ),
                false,
                true,
                rest.split("//").nth(1).unwrap_or(rest).split(['/', '?']).next().unwrap_or(rest).to_string(),
            )
        }
        "folder" => {
            // Newest still image in a folder; the mixer reloads when a newer one arrives.
            let Some(img) = newest_image(std::path::Path::new(rest)) else {
                bail!("no image in folder {rest}");
            };
            let uri = gstreamer::glib::filename_to_uri(&img, None)?.to_string();
            let name = std::path::Path::new(rest).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            plan(
                format!("uridecodebin3 uri={} name=d d. ! imagefreeze is-live=true ! {v} {}", q(&uri), silence(slot)),
                false,
                false,
                name,
            )
        }
        "srt" | "rtmp" | "rtmps" | "rtsp" | "rtsps" | "http" | "https" | "udp" => {
            if kind == "srt" && !has("srtsrc") {
                bail!("SRT support is not available (GStreamer srt plugin missing)");
            }
            plan(
                format!("uridecodebin3 uri={} name=d d. ! {v} d. ! {a}", q(spec)),
                false,
                true,
                spec.split("//").nth(1).unwrap_or(spec).split(['/', '?']).next().unwrap_or(spec).to_string(),
            )
        }
        "replay" => {
            // Fed by the mixer from a replay ring (appsrc); it holds its last frame at the end.
            plan(
                format!(
                    "appsrc name=rsrc format=time is-live=false caps=video/x-h264,stream-format=byte-stream,alignment=au ! h264parse ! decodebin ! {v} {}",
                    silence(slot)
                ),
                false,
                false,
                "Replay".into(),
            )
        }
        "st2110" => bail!(
            "SMPTE ST 2110 input needs the Intel Media Transport Library GStreamer plugin; not wired up yet"
        ),
        _ => bail!("unknown source '{spec}'"),
    }
}

const IMAGE_EXT: [&str; 7] = ["png", "jpg", "jpeg", "tif", "tiff", "bmp", "webp"];

/// Newest image file (by modification time) directly in `dir`.
pub fn newest_image(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| IMAGE_EXT.contains(&x.to_lowercase().as_str()))
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutputPlan {
    pub launch: String,
    /// Needs end-of-stream before stopping so the file gets finalised.
    pub needs_eos: bool,
}

fn video_in(f: &Format, channel: &str) -> String {
    format!("intervideosrc channel={channel} ! {} ! queue", f.caps(VIDEO_FORMAT))
}

/// Head of an output's audio chain reading an inter-audio channel.
pub fn audio_chain(channel: &str) -> String {
    format!("interaudiosrc channel={channel} {INTER_AUDIO} ! {AUDIO_CAPS} ! queue")
}

/// First available element of a list, with its settings for a given bitrate.
fn h264(has: &impl Fn(&str) -> bool, kbps: u32, f: &Format) -> Result<String> {
    h264_gop(has, kbps, (f.fps * 2.0).round() as u32)
}

/// H.264 encoder with a keyframe every `gop` frames (replay wants short GOPs).
pub fn h264_gop(has: &impl Fn(&str) -> bool, kbps: u32, gop: u32) -> Result<String> {
    if has("vtenc_h264_hw") {
        return Ok(format!(
            "vtenc_h264_hw realtime=true allow-frame-reordering=false bitrate={kbps} max-keyframe-interval={gop}"
        ));
    }
    if has("nvh264enc") {
        return Ok(format!("nvh264enc bitrate={kbps} gop-size={gop} zerolatency=true"));
    }
    if has("qsvh264enc") {
        return Ok(format!("qsvh264enc bitrate={kbps} gop-size={gop} low-latency=true"));
    }
    // Windows Media Foundation (hardware or Microsoft software encoder; part of the Windows installer)
    if has("mfh264enc") {
        return Ok(format!("mfh264enc rc-mode=cbr bitrate={kbps} gop-size={gop} bframes=0 low-latency=true"));
    }
    if has("x264enc") {
        return Ok(format!(
            "x264enc tune=zerolatency speed-preset=veryfast bitrate={kbps} key-int-max={gop}"
        ));
    }
    // Cisco OpenH264 (BSD): software fallback of the macOS and Windows installers, which ship no x264 (GPL)
    if has("openh264enc") {
        return Ok(format!(
            "openh264enc usage-type=camera rate-control=bitrate complexity=low bitrate={} gop-size={gop}",
            kbps * 1000
        ));
    }
    bail!("no H.264 encoder available")
}

fn aac(has: &impl Fn(&str) -> bool) -> Result<String> {
    for e in ["avenc_aac", "fdkaacenc", "voaacenc", "faac"] {
        if has(e) {
            return Ok(format!("{e} bitrate=192000"));
        }
    }
    bail!("no AAC encoder available")
}

/// One MP4 recording (H.264/AAC) of a video and an audio inter channel; the
/// muxer is named `m<tag>`. The index is refreshed every 5 s like `record:`.
fn mp4_branch(path: &str, video: &str, audio: &str, tag: &str, f: &Format, has: &impl Fn(&str) -> bool) -> Result<String> {
    Ok(format!(
        "mp4mux name=m{tag} reserved-max-duration=43200000000000 reserved-moov-update-period=5000000000 ! filesink location={} \
         intervideosrc channel={video} ! {} ! queue ! videoconvert ! {} ! h264parse ! queue ! m{tag}. \
         interaudiosrc channel={audio} {INTER_AUDIO} ! {AUDIO_CAPS} ! queue ! audioconvert ! {} ! aacparse ! queue ! m{tag}. ",
        q(path),
        f.caps(VIDEO_FORMAT),
        h264(has, 20000, f)?,
        aac(has)?
    ))
}

/// ISO recording into `folder`: one file per input and one of the programme,
/// all in one pipeline so they start and stop together. Names:
/// `iso-<stamp>-<nn>-<input name>.mp4` and `iso-<stamp>-PGM.mp4`.
pub fn iso(folder: &str, inputs: &[(usize, String)], f: &Format, has: impl Fn(&str) -> bool, pgm_audio: &str, stamp: u64) -> Result<OutputPlan> {
    if folder.trim().is_empty() {
        bail!("iso:<folder>");
    }
    let dir = std::path::Path::new(folder.trim());
    std::fs::create_dir_all(dir).map_err(|e| anyhow::anyhow!("cannot create {}: {e}", dir.display()))?;
    if inputs.is_empty() {
        bail!("no input has a source to record");
    }
    let clean = |s: &str| -> String {
        s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect::<String>()
    };
    let mut launch = String::new();
    for (n, name) in inputs {
        let path = dir.join(format!("iso-{stamp}-{n:02}-{}.mp4", clean(name)));
        launch.push_str(&mp4_branch(&path.to_string_lossy(), &format!("in{n}"), &format!("aiso{n}"), &n.to_string(), f, &has)?);
    }
    let path = dir.join(format!("iso-{stamp}-PGM.mp4"));
    launch.push_str(&mp4_branch(&path.to_string_lossy(), "pgm", pgm_audio, "pgm", f, &has)?);
    Ok(OutputPlan { launch, needs_eos: true })
}

pub fn encoders(has: impl Fn(&str) -> bool) -> Vec<String> {
    ["vtenc_h264_hw", "nvh264enc", "qsvh264enc", "mfh264enc", "x264enc", "openh264enc", "vtenc_prores", "avenc_prores_ks", "avenc_aac", "fdkaacenc", "voaacenc"]
        .into_iter()
        .filter(|e| has(e))
        .map(String::from)
        .collect()
}

/// `audio` is the head of the audio chain (see `audio_chain`), `video` the
/// inter-video channel of the picture (programme, clean feed or an aux bus).
pub fn output(spec: &str, f: &Format, has: impl Fn(&str) -> bool, audio: &str, video: &str) -> Result<OutputPlan> {
    let (kind, rest) = spec.split_once(':').unwrap_or((spec, ""));
    let plan = |launch: String, needs_eos| Ok(OutputPlan { launch, needs_eos });
    match kind {
        "decklink" | "decklink-mv" => {
            if !has("decklinkvideosink") {
                bail!("DeckLink support is not available (GStreamer decklink plugin missing)");
            }
            let n: u32 = rest.parse().map_err(|_| anyhow::anyhow!("{kind}:<device number>"))?;
            let mode = f.decklink_mode();
            let video = if kind == "decklink" {
                video_in(f, video)
            } else {
                // The multiview runs at 1280×720/25; scale it up to the output mode.
                format!(
                    "intervideosrc channel=mv ! video/x-raw,format={VIDEO_FORMAT},width=1280,height=720,framerate=25/1 ! queue ! videoscale ! videorate ! {}",
                    f.caps(VIDEO_FORMAT)
                )
            };
            plan(
                format!(
                    "{video} ! videoconvert ! decklinkvideosink device-number={n} mode={mode} {} ! audioconvert ! decklinkaudiosink device-number={n}",
                    audio.to_string()
                ),
                false,
            )
        }
        "ndi" => {
            if !has("ndisink") {
                bail!("NDI is not available: install the NDI runtime from ndi.video");
            }
            let name = if rest.is_empty() { "LZ Vision Mixer" } else { rest };
            plan(
                format!(
                    "ndisinkcombiner name=c ! ndisink ndi-name={} {} ! videoconvert ! video/x-raw,format=UYVY ! c.video {} ! audioconvert ! c.audio",
                    q(name),
                    video_in(f, video),
                    audio.to_string()
                ),
                false,
            )
        }
        "srt" => {
            if !has("srtsink") {
                bail!("SRT support is not available (GStreamer srt plugin missing)");
            }
            plan(
                format!(
                    "mpegtsmux name=m alignment=7 ! srtsink uri={} wait-for-connection=false {} ! videoconvert ! {} ! h264parse config-interval=-1 ! queue ! m. {} ! audioconvert ! {} ! aacparse ! queue ! m.",
                    q(spec),
                    video_in(f, video),
                    h264(&has, 6000, f)?,
                    audio.to_string(),
                    aac(&has)?
                ),
                false,
            )
        }
        "rtmp" | "rtmps" => plan(
            format!(
                "flvmux name=m streamable=true ! rtmp2sink location={} {} ! videoconvert ! {} ! h264parse ! queue ! m. {} ! audioconvert ! {} ! aacparse ! queue ! m.",
                q(spec),
                video_in(f, video),
                h264(&has, 6000, f)?,
                audio.to_string(),
                aac(&has)?
            ),
            false,
        ),
        "record" => {
            if rest.is_empty() {
                bail!("record:<file path>");
            }
            let prores = if has("vtenc_prores") {
                // Apple's hardware ProRes keeps up with 1080p50; the software one does not.
                Some("videoconvert ! video/x-raw,format=UYVY ! vtenc_prores realtime=true ! video/x-prores,variant=hq")
            } else if has("avenc_prores_ks") {
                Some("videoconvert ! video/x-raw,format=Y444_10LE ! avenc_prores_ks profile=hq threads=0")
            } else {
                None
            };
            if let (true, Some(prores)) = (rest.to_lowercase().ends_with(".mov"), prores) {
                plan(
                    format!(
                        "qtmux name=m ! filesink location={} {} ! {prores} ! queue ! m. {} ! audioconvert ! audio/x-raw,format=S24LE ! queue ! m.",
                        q(rest),
                        video_in(f, video),
                        audio.to_string()
                    ),
                    true,
                )
            } else {
                // The index is written ahead and refreshed every 5 s: a crash leaves a
                // playable file. Fragmented MP4 lost the start offset of the video
                // track (audio 150 ms late in players), this does not.
                plan(
                    format!(
                        "mp4mux name=m reserved-max-duration=43200000000000 reserved-moov-update-period=5000000000 ! filesink location={} {} ! videoconvert ! {} ! h264parse ! queue ! m. {} ! audioconvert ! {} ! aacparse ! queue ! m.",
                        q(rest),
                        video_in(f, video),
                        h264(&has, 20000, f)?,
                        audio.to_string(),
                        aac(&has)?
                    ),
                    true,
                )
            }
        }
        "display" | "display-mv" => {
            display_check(rest)?;
            let video = if kind == "display" {
                video_in(f, video)
            } else {
                format!("intervideosrc channel=mv ! video/x-raw,format={VIDEO_FORMAT},width=1280,height=720,framerate=25/1 ! queue")
            };
            plan(format!("{video} ! {}", display_tail()), false)
        }
        "decklink-key" => {
            // Fill on the first connector, key on the second: the card's own external keyer.
            if !has("decklinkvideosink") {
                bail!("DeckLink support is not available (GStreamer decklink plugin missing)");
            }
            let n: u32 = rest.parse().map_err(|_| anyhow::anyhow!("decklink-key:<device number>"))?;
            plan(
                format!(
                    "{} ! videoconvert ! video/x-raw,format=BGRA ! decklinkvideosink device-number={n} mode={} keyer-mode=external keyer-level=255",
                    key_in(f),
                    f.decklink_mode()
                ),
                false,
            )
        }
        "ndi-alpha" => {
            if !has("ndisink") {
                bail!("NDI is not available: install the NDI runtime from ndi.video");
            }
            let name = if rest.is_empty() { "LZ Vision Mixer Key" } else { rest };
            plan(format!("{} ! videoconvert ! video/x-raw,format=BGRA ! ndisink ndi-name={}", key_in(f), q(name)), false)
        }
        "key" => {
            let (_, target) = split_key_spec(rest)?;
            let head = format!("{} ! lzkeyout name=ko ! videoconvert", key_in(f));
            let (tkind, trest) = target.split_once(':').unwrap_or((target, ""));
            let tail = match tkind {
                "decklink" => {
                    if !has("decklinkvideosink") {
                        bail!("DeckLink support is not available (GStreamer decklink plugin missing)");
                    }
                    let n: u32 = trest.parse().map_err(|_| anyhow::anyhow!("key:<signal>:decklink:<device number>"))?;
                    format!("decklinkvideosink device-number={n} mode={}", f.decklink_mode())
                }
                "ndi" => {
                    if !has("ndisink") {
                        bail!("NDI is not available: install the NDI runtime from ndi.video");
                    }
                    let name = if trest.is_empty() { "LZ Vision Mixer Key" } else { trest };
                    format!("video/x-raw,format=UYVY ! ndisink ndi-name={}", q(name))
                }
                "display" => {
                    display_check(trest)?;
                    display_tail()
                }
                other => bail!("unknown key output target '{other}': decklink, ndi or display"),
            };
            plan(format!("{head} ! {tail}"), false)
        }
        "st2110" => bail!(
            "SMPTE ST 2110 output needs the Intel Media Transport Library GStreamer plugin; not wired up yet"
        ),
        _ => bail!("unknown output '{spec}'"),
    }
}

/// The key bus: overlays and graphics with their alpha.
fn key_in(f: &Format) -> String {
    format!("intervideosrc channel=key ! {} ! queue", f.caps("AYUV"))
}

/// Screen outputs end in JPEGs the engine serves as /output/<name>.mjpg.
/// Through RGB, so black is black on a computer screen: JPEG is full range,
/// the mixer works in studio range (16–235).
fn display_tail() -> String {
    "videoconvert ! video/x-raw,format=RGB ! jpegenc quality=92 ! appsink name=disp max-buffers=1 drop=true sync=false".to_string()
}

fn display_check(name: &str) -> Result<&str> {
    let ok = !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        bail!("screen output name: letters, digits, - and _ (got '{name}')");
    }
    Ok(name)
}

/// key:<signal>[:<arg>]:<target> — signal fill, key, luma[:lift] or
/// chroma[:rrggbb]; the target starts at the first decklink:, ndi: or display:.
fn split_key_spec(rest: &str) -> Result<(crate::keyer::KeySignal, &str)> {
    let is_target = |t: &str| ["decklink:", "ndi:", "display:"].iter().any(|p| t.starts_with(p));
    let cut = rest.match_indices(':').map(|(i, _)| i).find(|&i| is_target(&rest[i + 1..]));
    let (signal, target) = match cut {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, ""),
    };
    let sig = crate::keyer::parse_signal(signal)
        .ok_or_else(|| anyhow::anyhow!("unknown key signal '{signal}': fill, key, luma[:lift] or chroma[:rrggbb]"))?;
    if target.is_empty() {
        bail!("key:<signal>:<target> needs a target (decklink:N, ndi:Name or display:Name)");
    }
    Ok((sig, target))
}

/// Outputs that read the key bus.
pub fn uses_key_bus(spec: &str) -> bool {
    ["key:", "decklink-key:", "ndi-alpha:"].iter().any(|p| spec.starts_with(p))
}

/// The signal a key: output turns the key bus into.
pub fn key_signal(spec: &str) -> Option<crate::keyer::KeySignal> {
    split_key_spec(spec.strip_prefix("key:")?).ok().map(|(s, _)| s)
}

/// Name of a screen output, if the spec is one.
pub fn display_name(spec: &str) -> Option<String> {
    let target = if let Some(rest) = spec.strip_prefix("key:") { split_key_spec(rest).ok()?.1 } else { spec };
    let (k, n) = target.split_once(':')?;
    matches!(k, "display" | "display-mv").then(|| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(_: &str) -> bool {
        true
    }
    fn none(_: &str) -> bool {
        false
    }

    #[test]
    fn test_pattern_feeds_its_slot() {
        let f = Format::parse("1080p50").unwrap();
        let p = input("test:bars", &f, 3, all).unwrap();
        assert!(p.launch.contains("pattern=smpte100"));
        assert!(p.launch.contains("channel=in3"));
        assert!(p.launch.contains("channel=ain3"));
    }

    #[test]
    fn missing_plugins_are_reported_not_attempted() {
        let f = Format::parse("1080p50").unwrap();
        assert!(input("decklink:0", &f, 1, none).unwrap_err().to_string().contains("DeckLink"));
        assert!(output("ndi:x", &f, none, &audio_chain("pgma"), "pgm").is_err());
    }

    #[test]
    fn quoting_survives_spaces_and_quotes() {
        assert_eq!(q(r#"Cam "A" 1"#), r#""Cam \"A\" 1""#);
    }

    #[test]
    fn decklink_output_uses_the_mixer_mode() {
        let f = Format::parse("1080p59.94").unwrap();
        let p = output("decklink:1", &f, all, &audio_chain("pgma"), "pgm").unwrap();
        assert!(p.launch.contains("device-number=1 mode=1080p5994"));
    }

    #[test]
    fn newest_image_wins() {
        let dir = std::env::temp_dir().join(format!("lzvm-folder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), b"x").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("b.jpg"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        assert_eq!(newest_image(&dir).unwrap().file_name().unwrap(), "b.jpg");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn screen_and_whep_specs() {
        let f = Format::parse("1080p50").unwrap();
        let p = input("screen:1", &f, 2, |e| e == "avfvideosrc").unwrap();
        assert!(p.launch.contains("capture-screen=true") && p.launch.contains("device-index=1"));
        let p = input("whep:https://x/whep/1", &f, 2, all).unwrap();
        assert!(p.launch.contains("whep-endpoint=\"https://x/whep/1\""));
    }

    #[test]
    fn key_outputs_parse() {
        use crate::keyer::KeySignal;
        let f = Format::parse("1080p50").unwrap();
        let p = output("key:fill:decklink:1", &f, all, &audio_chain("pgma"), "pgm").unwrap();
        assert!(p.launch.contains("channel=key") && p.launch.contains("lzkeyout") && p.launch.contains("device-number=1"));
        assert_eq!(key_signal("key:fill:decklink:1"), Some(KeySignal::FILL));
        assert_eq!(key_signal("key:luma:40:display:wall"), Some(KeySignal::Over { color: [0, 0, 0], lift: 40 }));
        assert_eq!(key_signal("key:chroma:ff00ff:ndi:Key"), Some(KeySignal::Over { color: [255, 0, 255], lift: 0 }));
        assert_eq!(display_name("key:luma:40:display:wall").as_deref(), Some("wall"));
        assert_eq!(display_name("key:key:display:matte").as_deref(), Some("matte"));
        assert_eq!(display_name("display:hdmi2").as_deref(), Some("hdmi2"));
        assert_eq!(display_name("decklink:1"), None);
        assert!(output("key:glow:display:x", &f, all, &audio_chain("pgma"), "pgm").is_err());
        assert!(output("key:fill", &f, all, &audio_chain("pgma"), "pgm").is_err());
        assert!(output("display:bad name", &f, all, &audio_chain("pgma"), "pgm").is_err());
        let p = output("decklink-key:0", &f, all, &audio_chain("pgma"), "pgm").unwrap();
        assert!(p.launch.contains("keyer-mode=external") && p.launch.contains("BGRA"));
        assert!(uses_key_bus("ndi-alpha:Gfx") && !uses_key_bus("display:x"));
        let p = output("display-mv:wall", &f, all, &audio_chain("pgma"), "pgm").unwrap();
        assert!(p.launch.contains("channel=mv") && p.launch.contains("appsink name=disp"));
    }

    #[test]
    fn every_output_reads_its_own_audio() {
        let f = Format::parse("1080p50").unwrap();
        let p = output("record:/tmp/x.mp4", &f, all, &audio_chain("pgma_o7"), "aux1").unwrap();
        assert!(p.launch.contains("interaudiosrc channel=pgma_o7") && p.launch.contains("intervideosrc channel=aux1 "));
    }

    #[test]
    fn iso_records_each_input_and_the_programme() {
        let f = Format::parse("1080p50").unwrap();
        let dir = std::env::temp_dir().join(format!("lzvm-iso-{}", std::process::id()));
        let p = iso(dir.to_str().unwrap(), &[(1, "Cam A".into()), (3, "Gäste/Tisch".into())], &f, all, "pgma_o2", 42).unwrap();
        assert!(p.needs_eos);
        for want in ["channel=in1 ", "channel=aiso1 ", "channel=in3 ", "channel=aiso3 ", "channel=pgm ", "channel=pgma_o2 ", "iso-42-01-Cam_A.mp4", "iso-42-03-Gäste_Tisch.mp4", "iso-42-PGM.mp4"] {
            assert!(p.launch.contains(want), "{want}");
        }
        assert!(iso(dir.to_str().unwrap(), &[], &f, all, "a", 1).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn web_pages_come_back_from_the_graphics_app() {
        let f = Format::parse("720p50").unwrap();
        let p = input("web:https://example.org/scores?x=1", &f, 5, all).unwrap();
        assert!(p.launch.contains("tcpserversrc name=websrc") && p.launch.contains("width=1280") && p.launch.contains("channel=in5"));
        assert!(p.launch.contains("channel=in5 async=false sync=false"));
        assert_eq!(p.name, "example.org");
        assert!(p.retry);
        assert!(input("web:file:///etc/passwd", &f, 5, all).is_err());
    }

    #[test]
    fn network_names_are_short() {
        let f = Format::parse("1080p50").unwrap();
        let p = input("srt://10.0.0.5:9000?mode=caller", &f, 1, all).unwrap();
        assert_eq!(p.name, "10.0.0.5:9000");
        assert!(p.retry);
    }
}
