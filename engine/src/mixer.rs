//! The mixer: one long-running main pipeline, input and output pipelines
//! that come and go, and the state the API shows.
//!
//! Inputs and mics are added and removed while running; each is a bin of its
//! own in the main pipeline. Per input n: intervideosrc in<n> → tee → five pads:
//!   programme compositor  sink_<10n>      (the on-air layer)
//!   graphics compositor   sink_<10n+1>    (overlay 1, keyed, if this slot is chosen)
//!   graphics compositor   sink_<10n+2>    (overlay 2)
//!   multiview compositor  sink_<10n>      (tile, with its label)
//!   multiview compositor  sink_<10n+1>    (big preview, if this slot is on preview)
//! Overlays sit in the graphics stage because only there alpha survives: a
//! keyed overlay needs it. A valve keeps the overlay branches of every input
//! that is not chosen shut, so their conversion and keyer cost nothing.
//! The key bus — overlays and graphics on transparent, for fill/key outputs —
//! is a pipeline of its own that only runs while a key output exists.
//! and its audio into the audio mixer at sink_<n>; mic m at sink_<MIC_PAD+m>.
//! Programme sink_1 is a black live source that keeps the compositor ticking
//! with no inputs; multiview sink_0 is the programme; fade to black sits in
//! the graphics stage. Switching is only ever a change of pad properties — nothing is
//! relinked while on air, and a pad with alpha 0 costs the compositor nothing.

use crate::easing::{ease, Easing};
use crate::keyer;
use crate::production::{self as prod, Folders, Macro, MacroActivity, MacroStep, Snapshot, Take, Timer};
use crate::format::Format;
use crate::layout::{self, Pad};
use crate::player::{self, Player};
use crate::runner::{seek_media, EosAction, Event, Runner};
use crate::devices;
use crate::specs::{self, AUDIO_CAPS, INTER_AUDIO, VIDEO_FORMAT};
use crate::vfa::Vfa;
use crate::state::*;
use anyhow::{anyhow, bail, Context, Result};
use bytes::Bytes;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

pub const MV_W: i32 = 1280;
pub const MV_H: i32 = 720;
const MV_FPS: i32 = 25;
const Z_PROGRAM: u32 = 10;
const Z_COMING: u32 = 11;
const Z_TR: u32 = 20;
const Z_OVERLAY: u32 = 40;
const Z_GFX: u32 = 60;
const Z_STINGER: u32 = 80;
const GFX_STINGER: usize = 8;
const FOREVER: u64 = u64::MAX;
const Z_FTB: u32 = 90;
/// Multiview tiles are scaled to this size before their label is drawn, so
/// labels look the same however many tiles there are.
const TILE_W: i32 = 320;
const TILE_H: i32 = 180;
/// Tally frame around a multiview tile, in pixels.
const TALLY_BORDER: i32 = 3;
const MV_RED: usize = 2;
const MV_GREEN: usize = 3;
const GFX_FTB: usize = 9;
const MAX_DELAY_MS: u32 = 500;
const MIC_PAD: usize = 100_000;

fn p_main(n: usize) -> usize {
    n * 10
}
fn p_overlay(n: usize, index: usize) -> usize {
    n * 10 + index
}
/// Graphics-stage pad of an input during a wipe.
fn p_tr(n: usize) -> usize {
    n * 10 + 3
}
fn p_tile(n: usize) -> usize {
    n * 10
}
fn p_pvw(n: usize) -> usize {
    n * 10 + 1
}
const TICK: Duration = Duration::from_millis(4);
const RETRY: Duration = Duration::from_secs(3);

struct SlotRt {
    info: Slot,
    runner: Option<Runner>,
    /// Bumped whenever the source changes, so a stale retry or bus message
    /// from an old pipeline cannot touch the new one.
    epoch: u64,
}

struct OverlayRt {
    o: Overlay,
    /// 0 = off, 1 = in place; between while moving.
    level: f64,
    epoch: u64,
}

struct OutputRt {
    out: Output,
    runner: Option<Runner>,
    route: crate::buses::Route,
    /// Its own branch of the programme audio: an inter-audio channel hands
    /// every sample to one reader only, so outputs cannot share one.
    tap: Option<gst::Bin>,
}

struct Core {
    slots: Vec<SlotRt>,
    program: Option<usize>,
    preview: Option<usize>,
    transition: Transition,
    /// Running transition: generation, eased progress, and whether it is
    /// driven by the T-bar.
    trans_epoch: u64,
    in_transition: bool,
    trans_k: f64,
    /// Lever position 0..1, like the T-bar of a panel.
    tbar: f64,
    /// After every completed transition the lever's far end becomes its
    /// start: the next transition runs the other way.
    tbar_inverted: bool,
    ftb: bool,
    ftb_level: f64,
    ftb_epoch: u64,
    overlays: Vec<OverlayRt>,
    outputs: Vec<OutputRt>,
    master: Master,
    next_output: u64,
    mics: Vec<MicRt>,
    devices: Vec<devices::Found>,
    out_devices: Vec<devices::Found>,
    video_devices: Vec<devices::Found>,
    vfa: Vfa,
    gfx: Vec<GraphicsLayer>,
    library: Vec<GraphicInfo>,
    renderer: Option<(u64, mpsc::UnboundedSender<String>)>,
    renderer_epoch: u64,
    osc_targets: Vec<String>,
    /// Highest input / mic number ever used in this run: numbers are not reused.
    last_slot: usize,
    last_mic: usize,
    snapshots: BTreeMap<usize, Snapshot>,
    macros: BTreeMap<usize, Macro>,
    recording: Option<Recording>,
    /// Macro running: number and current step (1-based).
    running_macro: Option<(usize, usize)>,
    macro_epoch: u64,
    timer: Timer,
    failsafe: Option<usize>,
    tally_targets: Vec<String>,
    triggers: Vec<crate::triggers::Trigger>,
    aux: Vec<crate::buses::AuxBus>,
    replay: crate::replay::ReplayState,
    stills: Vec<prod::MediaFile>,
    clips: Vec<prod::MediaFile>,
    shows: Vec<String>,
}

struct Recording {
    number: usize,
    name: String,
    steps: Vec<MacroStep>,
    last: Instant,
}

/// The key bus pipeline: overlays and graphics on transparent.
struct KeyBus {
    runner: Runner,
    comp: gst::Element,
    /// Input each overlay source reads ("in3"), to switch only on change.
    chan: [String; OVERLAYS],
    /// Last overlay pads before fade to black.
    ov: [Pad; OVERLAYS],
    gfx_on: [bool; GFX_LAYERS],
    ftb: f64,
}

struct MicRt {
    info: Mic,
    runner: Option<Runner>,
    epoch: u64,
}

impl Core {
    /// Index of input `slot` in the list (numbers stay stable when others go).
    fn si(&self, slot: usize) -> Result<usize> {
        self.slots.iter().position(|s| s.info.slot == slot).ok_or_else(|| anyhow!("no input {slot}"))
    }
    fn mi(&self, mic: usize) -> Result<usize> {
        self.mics.iter().position(|m| m.info.mic == mic).ok_or_else(|| anyhow!("no mic {mic}"))
    }
    fn slot_numbers(&self) -> Vec<usize> {
        self.slots.iter().map(|s| s.info.slot).collect()
    }
}

fn new_slot(n: usize) -> SlotRt {
    SlotRt {
        info: Slot {
            slot: n,
            name: format!("Input {n}"),
            spec: None,
            status: SlotStatus::Empty,
            error: None,
            audio: SlotAudio::default(),
            player: None,
        },
        runner: None,
        epoch: 0,
    }
}

fn new_mic(m: usize) -> MicRt {
    MicRt {
        info: Mic {
            mic: m,
            name: format!("Mic {m}"),
            device: None,
            channel: 0,
            stereo: false,
            status: SlotStatus::Empty,
            error: None,
            volume: 1.0,
            muted: false,
            in_program: true,
            delay_ms: 0,
            strip: Default::default(),
        },
        runner: None,
        epoch: 0,
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Saved {
    slots: Vec<SavedSlot>,
    transition: Option<Transition>,
    overlays: Vec<Overlay>,
    master: Option<Master>,
    program: Option<usize>,
    preview: Option<usize>,
    #[serde(default)]
    mics: Vec<Mic>,
    #[serde(default)]
    vfa: Option<crate::vfa::VfaConfig>,
    #[serde(default)]
    osc_targets: Vec<String>,
    /// Learned cost per input and per mic (percent of one core).
    #[serde(default)]
    costs: Option<(f64, f64)>,
    #[serde(default)]
    snapshots: Vec<Snapshot>,
    #[serde(default)]
    macros: Vec<Macro>,
    #[serde(default)]
    failsafe: Option<usize>,
    #[serde(default)]
    tally_targets: Vec<String>,
    #[serde(default)]
    triggers: Vec<crate::triggers::Trigger>,
    #[serde(default)]
    aux: Vec<crate::buses::AuxBus>,
    #[serde(default)]
    replay: Option<crate::replay::ReplayState>,
}

#[derive(Serialize, Deserialize)]
struct SavedSlot {
    slot: usize,
    name: String,
    spec: Option<String>,
    audio: SlotAudio,
    #[serde(default)]
    player: Option<Player>,
}

pub struct Mixer {
    pub format: Format,
    main: gst::Pipeline,
    pgm: gst::Element,
    gfx: gst::Element,
    mv: gst::Element,
    core: Mutex<Core>,
    /// Per graphics layer: a frame has arrived since the renderer connected.
    gfx_seen: [Arc<AtomicBool>; GFX_LAYERS],
    gfx_runners: Mutex<Vec<Option<Runner>>>,
    pub frame_ports: Vec<u16>,
    pub osc_listen: Mutex<Option<String>>,
    /// Main-pipeline branches of inputs and mics, by number.
    slot_bins: Mutex<BTreeMap<usize, gst::Bin>>,
    mic_bins: Mutex<BTreeMap<usize, gst::Bin>>,
    caps: Capabilities,
    config: Option<PathBuf>,
    pub changed: watch::Sender<u64>,
    pub levels: watch::Sender<Levels>,
    pub jpeg: watch::Sender<Bytes>,
    pub perf: watch::Sender<crate::perf::Perf>,
    frames: Arc<std::sync::atomic::AtomicU64>,
    model: Mutex<crate::perf::Model>,
    folders: Folders,
    keybus: Mutex<Option<KeyBus>>,
    /// Screen outputs: latest JPEG per name, for /output/<name>.mjpg.
    pub displays: Mutex<BTreeMap<String, watch::Sender<Bytes>>>,
    /// Label text drawn on each multiview tile.
    labels: Mutex<BTreeMap<usize, String>>,
    /// Replay rings and their recorders, by camera input.
    replay_rings: Arc<Mutex<BTreeMap<usize, crate::replay::Ring>>>,
    replay_recs: Mutex<BTreeMap<usize, Runner>>,
    /// What the replay input plays next: frames and speed; more for a reel.
    replay_queue: Mutex<std::collections::VecDeque<(Vec<crate::replay::Frame>, f64)>>,
    /// Aux bus pipelines, by bus.
    aux_runners: Mutex<Vec<Option<Runner>>>,
    /// Stinger clip, prerolled and paused at its start, ready to go.
    stinger: Mutex<Option<Runner>>,
    /// Web inputs: input → (URL, frame port) the graphics app renders into.
    web: Mutex<BTreeMap<usize, (String, u16)>>,
    /// Last frame per input (or when it was started): a source that stalls
    /// without an error is caught by this, not by its bus.
    last_frame: Arc<Mutex<BTreeMap<usize, Instant>>>,
    me: Weak<Mixer>,
}

fn has(name: &str) -> bool {
    if name.starts_with("ndi") && !ndi_runtime() {
        return false;
    }
    gst::ElementFactory::find(name).is_some()
}

/// The NDI plugin registers its elements even without the NDI runtime and
/// only fails when started ("Failed loading NDI SDK"). Try once, up front.
fn ndi_runtime() -> bool {
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OK.get_or_init(|| {
        let Ok(e) = gst::ElementFactory::make("ndisink").build() else { return false };
        let ok = e.set_state(gst::State::Ready).is_ok();
        let _ = e.set_state(gst::State::Null);
        ok
    })
}

fn main_launch(f: &Format) -> String {
    let caps = f.caps(VIDEO_FORMAT);
    // Graphics carry per-pixel alpha; only a compositor that outputs a format
    // with alpha keeps it, so the graphics get a stage of their own in AYUV.
    let caps_a = f.caps("AYUV");
    let mv_rate = format!("videorate ! video/x-raw,framerate={MV_FPS}/1");
    let leaky = "queue leaky=downstream max-size-buffers=3";
    let lvl = "interval=100000000 post-messages=true";
    let mut s = format!(
        "compositor name=pgm background=black ! {caps} ! tee name=cleant ! queue ! gfx.sink_0 \
         cleant. ! {leaky} ! intervideosink channel=clean sync=false \
         compositor name=gfx background=black ! {caps_a} ! videoconvert ! {caps} ! queue ! tee name=pgmt \
         pgmt. ! queue ! intervideosink channel=pgm sync=false \
         pgmt. ! {leaky} ! {mv_rate} ! mv.sink_0 \
         videotestsrc is-live=true pattern=black ! {caps} ! queue ! gfx.sink_{GFX_FTB} \
         intervideosrc channel=stinger timeout={FOREVER} ! {caps_a} ! queue ! gfx.sink_{GFX_STINGER} \
         videotestsrc is-live=true pattern=black ! {caps} ! queue ! pgm.sink_1 \
         compositor name=mv background=black ! video/x-raw,format={VIDEO_FORMAT},width={MV_W},height={MV_H},framerate={MV_FPS}/1 ! queue ! tee name=mvt \
         mvt. ! queue \
           ! textoverlay text=PREVIEW halignment=position valignment=position xpos=0.01 ypos=0.46 font-desc=\"Sans Bold 7\" shaded-background=true \
           ! textoverlay text=PROGRAMME halignment=position valignment=position xpos=0.51 ypos=0.46 font-desc=\"Sans Bold 7\" shaded-background=true \
           ! clockoverlay halignment=center valignment=top time-format=\"%H:%M:%S\" font-desc=\"Sans Bold 9\" ypad=8 shaded-background=true \
           ! textoverlay name=mvtimer text=\"\" halignment=center valignment=top ypad=48 font-desc=\"Sans Bold 9\" shaded-background=true \
           ! queue ! intervideosink channel=mv sync=false \
         videotestsrc is-live=true pattern=solid-color foreground-color=0xffe0301e ! video/x-raw,format={VIDEO_FORMAT},width=16,height=16,framerate={MV_FPS}/1 ! queue ! mv.sink_{MV_RED} \
         videotestsrc is-live=true pattern=solid-color foreground-color=0xff2fb84a ! video/x-raw,format={VIDEO_FORMAT},width=16,height=16,framerate={MV_FPS}/1 ! queue ! mv.sink_{MV_GREEN} \
         mvt. ! queue leaky=downstream max-size-buffers=1 ! videorate ! video/x-raw,framerate=15/1 ! jpegenc quality=70 ! appsink name=mvjpeg max-buffers=1 drop=true sync=false \
         audiomixer name=amix ! {AUDIO_CAPS} ! volume name=mvol ! level name=lvlm {lvl} ! tee name=pgmat ! queue ! fakesink sync=false async=false \
         audiotestsrc is-live=true wave=silence ! {AUDIO_CAPS} ! amix.sink_0 "
    );
    for l in 1..=GFX_LAYERS {
        // A layer holds its last frame for good: the renderer only sends
        // frames when the picture changes.
        s.push_str(&format!(
            "intervideosrc channel=gfx{l} timeout={} ! {caps_a} ! queue ! gfx.sink_{l} ",
            u64::MAX
        ));
    }
    s
}

/// Elements of one input inside the main pipeline. The queues at the ends
/// get ghost pads (pgm, ov1, ov2, tile, pvw, audio) linked to the mixers.
fn slot_branch(f: &Format, n: usize) -> String {
    let caps = f.caps(VIDEO_FORMAT);
    let caps_a = f.caps("AYUV");
    let mv_rate = format!("videorate ! video/x-raw,framerate={MV_FPS}/1");
    let leaky = "queue leaky=downstream max-size-buffers=3";
    let lvl = "interval=100000000 post-messages=true";
    let ov = |i: usize| {
        format!("t{n}. ! valve name=v_ov{i}_{n} drop=true ! {leaky} ! videoconvert ! {caps_a} ! lzkey name=k_ov{i}_{n} ! queue name=q_ov{i}_{n}")
    };
    format!(
        "intervideosrc name=vin{n} channel=in{n} ! {caps} ! tee name=t{n} \
         t{n}. ! {leaky} name=q_pgm_{n} \
         {} \
         {} \
         t{n}. ! valve name=v_tr_{n} drop=true ! {leaky} ! videoconvert ! {caps_a} ! lzwipe name=w_{n} ! queue name=q_tr_{n} \
         t{n}. ! {leaky} ! {mv_rate} ! videoscale ! video/x-raw,width={TILE_W},height={TILE_H},pixel-aspect-ratio=1/1 ! textoverlay name=lbl{n} text=\"\" halignment=left valignment=bottom xpad=6 ypad=4 font-desc=\"Sans Bold 20\" shaded-background=true ! queue name=q_tile_{n} \
         t{n}. ! {leaky} ! {mv_rate} ! queue name=q_pvw_{n} \
         interaudiosrc channel=ain{n} {INTER_AUDIO} ! {AUDIO_CAPS} ! level name=pre{n} {lvl} ! tee name=at{n} ! volume name=vol{n} volume=0 ! level name=lvl{n} {lvl} ! tee name=pt{n} ! queue name=q_audio_{n} \
         pt{n}. ! queue leaky=downstream max-size-buffers=50 ! interaudiosink channel=apost{n} sync=false async=false \
         at{n}. ! queue leaky=downstream max-size-buffers=50 ! interaudiosink channel=aiso{n} sync=false async=false",
        ov(1),
        ov(2)
    )
}

/// Key bus: overlay 1 and 2 (each read from its input and keyed again) and
/// the graphics layers, on transparent.
fn keybus_launch(f: &Format) -> String {
    let caps = f.caps(VIDEO_FORMAT);
    let caps_a = f.caps("AYUV");
    let mut s = format!(
        "compositor name=kb background=transparent ! {caps_a} ! queue ! intervideosink channel=key sync=false \
         videotestsrc is-live=true pattern=black ! {caps_a} ! queue ! kb.sink_0 "
    );
    for i in 1..=OVERLAYS {
        s.push_str(&format!(
            "intervideosrc name=kin{i} channel=none ! {caps} ! videoconvert ! {caps_a} ! lzkey name=kk{i} ! queue ! kb.sink_{i} "
        ));
    }
    for l in 1..=GFX_LAYERS {
        s.push_str(&format!(
            "intervideosrc channel=gfx{l} timeout={} ! {caps_a} ! queue ! kb.sink_{} ",
            u64::MAX,
            10 + l
        ));
    }
    s
}

/// Tile area without and with tally frame.
fn inset(a: (i32, i32, i32, i32), b: i32) -> (i32, i32, i32, i32) {
    (a.0 + b, a.1 + b, (a.2 - 2 * b).max(1), (a.3 - 2 * b).max(1))
}

fn mic_branch(m: usize) -> String {
    let lvl = "interval=100000000 post-messages=true";
    format!(
        "interaudiosrc channel=mic{m} {INTER_AUDIO} ! {AUDIO_CAPS} ! level name=micpre{m} {lvl} ! volume name=micvol{m} volume=0 ! level name=miclvl{m} {lvl} ! tee name=mt{m} ! queue name=q_mic_{m} \
         mt{m}. ! queue leaky=downstream max-size-buffers=50 ! interaudiosink channel=mpost{m} sync=false async=false"
    )
}

/// Multiview layout: preview and programme on top, then every input as a
/// tile, in as many columns as it takes to fit the lower half.
pub fn mv_layout(count: usize) -> Vec<(i32, i32, i32, i32)> {
    let mut cols = 4usize;
    loop {
        let w = MV_W / cols as i32;
        let h = w * 9 / 16;
        let rows = count.div_ceil(cols).max(1) as i32;
        if rows * h <= MV_H / 2 || cols >= count.max(4) {
            return (0..count)
                .map(|i| ((i % cols) as i32 * w, MV_H / 2 + (i / cols) as i32 * h, w, h))
                .collect();
        }
        cols += 1;
    }
}

fn db(v: f64) -> f64 {
    if v.is_finite() { v.max(-90.0) } else { -90.0 }
}

impl Mixer {
    pub fn new(format: Format, config: Option<PathBuf>, frame_port: u16) -> Result<Arc<Mixer>> {
        let main = gst::parse::launch(&main_launch(&format))
            .context("cannot build the main pipeline")?
            .downcast::<gst::Pipeline>()
            .map_err(|_| anyhow!("main is not a pipeline"))?;
        let pgm = main.by_name("pgm").context("pgm")?;
        let mv = main.by_name("mv").context("mv")?;
        let gfx = main.by_name("gfx").context("gfx")?;
        let caps = Capabilities {
            decklink: has("decklinkvideosrc"),
            ndi: has("ndisrc"),
            screen: ["avfvideosrc", "d3d11screencapturesrc", "pipewiresrc", "ximagesrc"].iter().any(|e| has(e)),
            whep: has("whepclientsrc"),
            srt: has("srtsrc"),
            st2110: has("mtl_st20p_rx"),
            encoders: specs::encoders(has),
        };
        let slots = Vec::new();
        let overlays = (1..=OVERLAYS)
            .map(|i| OverlayRt {
                o: Overlay {
                    index: i,
                    slot: None,
                    on_air: false,
                    rect: if i == 1 { Rect::FULL } else { Rect { x: 0.68, y: 0.06, w: 0.28, h: 0.28 } },
                    transition: if i == 1 { OverlayTransition::Fade } else { OverlayTransition::FlyRight },
                    duration_ms: 500,
                    keyer: Default::default(),
                },
                level: 0.0,
                epoch: 0,
            })
            .collect();
        let core = Core {
            slots,
            program: None,
            preview: None,
            transition: Transition::default(),
            trans_epoch: 0,
            in_transition: false,
            trans_k: 0.0,
            tbar: 0.0,
            tbar_inverted: false,
            ftb: false,
            ftb_level: 0.0,
            ftb_epoch: 0,
            overlays,
            outputs: Vec::new(),
            master: Master { volume: 1.0, muted: false },
            next_output: 1,
            mics: Vec::new(),
            devices: devices::list(),
            out_devices: devices::list_outputs(),
            video_devices: devices::list_video(),
            vfa: Vfa::default(),
            gfx: (1..=GFX_LAYERS)
                .map(|l| GraphicsLayer {
                    layer: l,
                    graphic_id: None,
                    data: serde_json::json!({}),
                    status: GfxStatus::Empty,
                    step: 0,
                    error: None,
                })
                .collect(),
            library: Vec::new(),
            renderer: None,
            renderer_epoch: 0,
            osc_targets: Vec::new(),
            last_slot: 0,
            last_mic: 0,
            snapshots: BTreeMap::new(),
            macros: BTreeMap::new(),
            recording: None,
            running_macro: None,
            macro_epoch: 0,
            timer: Timer::default(),
            failsafe: None,
            tally_targets: Vec::new(),
            triggers: Vec::new(),
            aux: (1..=crate::buses::AUX_BUSES).map(crate::buses::AuxBus::new).collect(),
            replay: Default::default(),
            stills: Vec::new(),
            clips: Vec::new(),
            shows: Vec::new(),
        };
        // Media live next to the settings file; without one, in a temporary folder.
        let media_root = config
            .as_ref()
            .and_then(|c| c.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| std::env::temp_dir().join("lz-vision-mixer"));
        let folders = Folders::under(&media_root);
        let (changed, _) = watch::channel(0u64);
        let (levels, _) = watch::channel(Levels { slots: BTreeMap::new(), master: [-90.0, -90.0], mics: BTreeMap::new(), speech: BTreeMap::new() });
        let (jpeg, _) = watch::channel(Bytes::new());
        let (perf, _) = watch::channel(crate::perf::Perf::default());
        let mixer = Arc::new_cyclic(|me| Mixer {
            format,
            main,
            pgm,
            gfx,
            mv,
            core: Mutex::new(core),
            gfx_seen: std::array::from_fn(|_| Arc::new(AtomicBool::new(false))),
            gfx_runners: Mutex::new((0..GFX_LAYERS).map(|_| None).collect()),
            frame_ports: (0..GFX_LAYERS as u16).map(|i| frame_port + i).collect(),
            osc_listen: Mutex::new(None),
            slot_bins: Mutex::new(BTreeMap::new()),
            mic_bins: Mutex::new(BTreeMap::new()),
            caps,
            config,
            changed,
            levels,
            jpeg,
            perf,
            frames: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            model: Mutex::new(crate::perf::Model::default()),
            folders,
            keybus: Mutex::new(None),
            displays: Mutex::new(BTreeMap::new()),
            labels: Mutex::new(BTreeMap::new()),
            last_frame: Arc::new(Mutex::new(BTreeMap::new())),
            web: Mutex::new(BTreeMap::new()),
            stinger: Mutex::new(None),
            aux_runners: Mutex::new((0..crate::buses::AUX_BUSES).map(|_| None).collect()),
            replay_rings: Arc::new(Mutex::new(BTreeMap::new())),
            replay_recs: Mutex::new(BTreeMap::new()),
            replay_queue: Mutex::new(Default::default()),
            me: me.clone(),
        });
        mixer.rescan_media();
        mixer.init_pads();
        mixer.attach_jpeg()?;
        mixer.watch_main_bus();
        mixer.main.set_state(gst::State::Playing).context("main pipeline refused to start")?;
        // Branches added while the pipeline is still changing state can be
        // left behind (the multiview stalled that way); wait until it runs.
        let _ = mixer.main.state(gst::ClockTime::from_seconds(5));
        mixer.restore();
        for l in 1..=GFX_LAYERS {
            mixer.start_frames(l);
        }
        for i in 1..=crate::buses::AUX_BUSES {
            mixer.start_aux(i);
        }
        mixer.start_replay_recorders();
        mixer.watch_folders();
        mixer.watch_load();
        mixer.watch_players();
        Ok(mixer)
    }

    // ── pads ────────────────────────────────────────────────────────────

    fn pad(&self, comp: &gst::Element, n: usize) -> Option<gst::Pad> {
        comp.static_pad(&format!("sink_{n}"))
    }

    fn set_pad(&self, comp: &gst::Element, n: usize, p: Pad, zorder: u32) {
        let Some(pad) = self.pad(comp, n) else { return };
        if p.alpha <= 0.0 {
            pad.set_property("alpha", 0.0f64);
            return;
        }
        pad.set_property("xpos", p.x);
        pad.set_property("ypos", p.y);
        pad.set_property("width", p.w.max(1));
        pad.set_property("height", p.h.max(1));
        pad.set_property("zorder", zorder);
        pad.set_property("alpha", p.alpha.min(1.0));
    }

    fn init_pads(&self) {
        let (w, h) = (self.format.width, self.format.height);
        self.set_pad(&self.pgm, 1, Pad::HIDDEN, 0);
        self.set_pad(&self.gfx, GFX_FTB, Pad::HIDDEN, Z_FTB);
        if let Some(p) = self.pad(&self.gfx, GFX_FTB) {
            p.set_property("zorder", Z_FTB);
        }
        self.set_pad(&self.gfx, 0, Pad::full(w, h), 1);
        for l in 1..=GFX_LAYERS {
            self.set_pad(&self.gfx, l, Pad::HIDDEN, Z_GFX + l as u32);
            if let Some(p) = self.pad(&self.gfx, l) {
                p.set_property("zorder", Z_GFX + l as u32);
            }
        }
        self.set_pad(&self.mv, 0, Pad { alpha: 1.0, x: MV_W / 2, y: 0, w: MV_W / 2, h: MV_H / 2 }, 1);
        self.set_pad(&self.gfx, GFX_STINGER, Pad::HIDDEN, Z_STINGER);
        if let Some(p) = self.pad(&self.gfx, GFX_STINGER) {
            p.set_property("zorder", Z_STINGER);
        }
        self.set_pad(&self.mv, MV_RED, Pad::HIDDEN, 0);
        self.set_pad(&self.mv, MV_GREEN, Pad::HIDDEN, 0);
        let _ = (w, h);
    }

    /// Programme layers when no transition runs.
    fn apply_program(&self, c: &Core) {
        let (w, h) = (self.format.width, self.format.height);
        for n in c.slot_numbers() {
            let p = if c.program == Some(n) { Pad::full(w, h) } else { Pad::HIDDEN };
            self.set_pad(&self.pgm, p_main(n), p, Z_PROGRAM);
        }
        self.apply_wipe(c, None);
        self.apply_tiles(c);
    }

    /// The wipe branch: open for the preview input while a wipe is selected
    /// (so the first frame is there when it starts), shown during the wipe.
    fn apply_wipe(&self, c: &Core, k: Option<f64>) {
        let wiping = c.transition.kind == TransitionKind::Wipe;
        let full = Pad::full(self.format.width, self.format.height);
        for n in c.slot_numbers() {
            let coming = wiping && c.preview == Some(n);
            if let Some(v) = self.main.by_name(&format!("v_tr_{n}")) {
                if v.property::<bool>("drop") == coming {
                    v.set_property("drop", !coming);
                }
            }
            let shown = match k {
                Some(k) if coming && k > 0.0 && k < 1.0 => {
                    if let Some(e) = self.main.by_name(&format!("w_{n}")) {
                        crate::wipe::apply(&e, c.transition.wipe, k);
                    }
                    full
                }
                _ => Pad::HIDDEN,
            };
            self.set_pad(&self.gfx, p_tr(n), shown, Z_TR);
        }
    }

    fn apply_transition(&self, c: &Core, kind: TransitionKind, k: f64) {
        let (w, h) = (self.format.width, self.format.height);
        self.apply_wipe(c, (kind == TransitionKind::Wipe).then_some(k));
        let (a, b) = layout::transition(kind, k, w, h);
        for n in c.slot_numbers() {
            if c.program == Some(n) {
                self.set_pad(&self.pgm, p_main(n), a, Z_PROGRAM);
            } else if c.preview == Some(n) {
                self.set_pad(&self.pgm, p_main(n), b, Z_COMING);
            } else {
                self.set_pad(&self.pgm, p_main(n), Pad::HIDDEN, Z_PROGRAM);
            }
        }
    }

    fn apply_preview(&self, c: &Core) {
        for n in c.slot_numbers() {
            let p = if c.preview == Some(n) {
                Pad { alpha: 1.0, x: 0, y: 0, w: MV_W / 2, h: MV_H / 2 }
            } else {
                Pad::HIDDEN
            };
            self.set_pad(&self.mv, p_pvw(n), p, 2);
        }
        if !c.in_transition {
            self.apply_wipe(c, None);
        }
        self.apply_tiles(c);
    }

    /// Tiles for all inputs, in list order. The programme tile gets a red
    /// frame, the preview tile a green one: a coloured pad under the tile,
    /// which shrinks by the frame width.
    fn apply_tiles(&self, c: &Core) {
        let nums = c.slot_numbers();
        let (mut red, mut green) = (Pad::HIDDEN, Pad::HIDDEN);
        for (n, cell) in nums.iter().zip(mv_layout(nums.len())) {
            let tallied = c.program == Some(*n) || c.preview == Some(*n);
            let (x, y, w, h) = if tallied { inset(cell, TALLY_BORDER) } else { cell };
            self.set_pad(&self.mv, p_tile(*n), Pad { alpha: 1.0, x, y, w, h }, 1);
            let frame = Pad { alpha: 1.0, x: cell.0, y: cell.1, w: cell.2, h: cell.3 };
            if c.program == Some(*n) {
                red = frame;
            } else if c.preview == Some(*n) {
                green = frame;
            }
        }
        self.set_pad(&self.mv, MV_RED, red, 0);
        self.set_pad(&self.mv, MV_GREEN, green, 0);
    }

    /// Tile labels: the input's name, set only when it changed.
    fn apply_labels(&self) {
        let names: Vec<(usize, String)> = {
            let c = self.core.lock().unwrap();
            c.slots.iter().map(|s| (s.info.slot, format!("{}  {}", s.info.slot, s.info.name))).collect()
        };
        let mut labels = self.labels.lock().unwrap();
        labels.retain(|n, _| names.iter().any(|(m, _)| m == n));
        for (n, name) in names {
            if labels.get(&n) == Some(&name) {
                continue;
            }
            if let Some(e) = self.main.by_name(&format!("lbl{n}")) {
                e.set_property("text", &name);
                labels.insert(n, name);
            }
        }
    }

    fn apply_overlay(&self, slots: &[usize], o: &OverlayRt) {
        let (w, h) = (self.format.width, self.format.height);
        let i = o.o.index;
        let geometry = if o.level > 0.0 { layout::overlay(o.o.transition, o.level, o.o.rect, w, h) } else { Pad::HIDDEN };
        for &n in slots {
            let chosen = o.o.slot == Some(n);
            if let Some(v) = self.main.by_name(&format!("v_ov{i}_{n}")) {
                if v.property::<bool>("drop") == chosen {
                    v.set_property("drop", !chosen);
                }
            }
            if chosen {
                if let Some(k) = self.main.by_name(&format!("k_ov{i}_{n}")) {
                    keyer::apply(&k, &o.o.keyer);
                }
            }
            let p = if chosen { geometry } else { Pad::HIDDEN };
            self.set_pad(&self.gfx, p_overlay(n, i), p, Z_OVERLAY + i as u32);
        }
        self.kb_overlay(o, geometry);
    }

    fn apply_ftb(&self, c: &Core) {
        let p = Pad { alpha: c.ftb_level, ..Pad::full(self.format.width, self.format.height) };
        self.set_pad(&self.gfx, GFX_FTB, p, Z_FTB);
        self.kb_ftb(c.ftb_level);
    }

    // ── key bus ─────────────────────────────────────────────────────────

    fn kb_set(&self, kb: &KeyBus, pad: usize, p: Pad, z: u32) {
        let Some(sp) = kb.comp.static_pad(&format!("sink_{pad}")) else { return };
        let p = Pad { alpha: p.alpha * (1.0 - kb.ftb), ..p };
        if p.alpha <= 0.0 {
            sp.set_property("alpha", 0.0f64);
            return;
        }
        sp.set_property("xpos", p.x);
        sp.set_property("ypos", p.y);
        sp.set_property("width", p.w.max(1));
        sp.set_property("height", p.h.max(1));
        sp.set_property("zorder", z);
        sp.set_property("alpha", p.alpha.min(1.0));
    }

    fn kb_overlay(&self, o: &OverlayRt, geometry: Pad) {
        let mut g = self.keybus.lock().unwrap();
        let Some(kb) = g.as_mut() else { return };
        let i = o.o.index;
        let chan = o.o.slot.map(|n| format!("in{n}")).unwrap_or_else(|| "none".into());
        if kb.chan[i - 1] != chan {
            // An inter source reads its channel when it starts: restart it on the new one.
            if let Some(src) = kb.runner.pipeline.by_name(&format!("kin{i}")) {
                let _ = src.set_state(gst::State::Null);
                src.set_property("channel", &chan);
                let _ = src.sync_state_with_parent();
            }
            kb.chan[i - 1] = chan;
        }
        if let Some(k) = kb.runner.pipeline.by_name(&format!("kk{i}")) {
            keyer::apply(&k, &o.o.keyer);
        }
        let p = if o.o.slot.is_some() { geometry } else { Pad::HIDDEN };
        kb.ov[i - 1] = p;
        let kb = &*kb;
        self.kb_set(kb, i, p, Z_OVERLAY + i as u32);
    }

    fn kb_ftb(&self, level: f64) {
        let mut g = self.keybus.lock().unwrap();
        let Some(kb) = g.as_mut() else { return };
        kb.ftb = level;
        let kb = &*kb;
        self.kb_all(kb);
    }

    fn kb_gfx(&self, layer: usize, on: bool) {
        let mut g = self.keybus.lock().unwrap();
        let Some(kb) = g.as_mut() else { return };
        kb.gfx_on[layer - 1] = on;
        let kb = &*kb;
        self.kb_all(kb);
    }

    fn kb_all(&self, kb: &KeyBus) {
        let full = Pad::full(self.format.width, self.format.height);
        self.kb_set(kb, 0, Pad::HIDDEN, 0);
        for i in 1..=OVERLAYS {
            self.kb_set(kb, i, kb.ov[i - 1], Z_OVERLAY + i as u32);
        }
        for l in 1..=GFX_LAYERS {
            let p = if kb.gfx_on[l - 1] { full } else { Pad::HIDDEN };
            self.kb_set(kb, 10 + l, p, Z_GFX + l as u32);
        }
    }

    /// Starts the key bus if it is not running, set up from the current state.
    fn keybus_up(&self) -> Result<()> {
        if self.keybus.lock().unwrap().is_some() {
            return Ok(());
        }
        let runner = Runner::start(&keybus_launch(&self.format), false, false, |ev| {
            if let Event::Error(e) = ev {
                tracing::error!("key bus: {e}");
            }
        })?;
        let comp = runner.pipeline.by_name("kb").context("kb")?;
        let kb = KeyBus {
            runner,
            comp,
            chan: std::array::from_fn(|_| "none".to_string()),
            ov: [Pad::HIDDEN; OVERLAYS],
            gfx_on: std::array::from_fn(|l| self.gfx_seen[l].load(Ordering::Relaxed)),
            ftb: 0.0,
        };
        *self.keybus.lock().unwrap() = Some(kb);
        let (ovs, ftb) = {
            let c = self.core.lock().unwrap();
            (c.overlays.iter().map(|o| OverlayRt { o: o.o.clone(), level: o.level, epoch: o.epoch }).collect::<Vec<_>>(), c.ftb_level)
        };
        let (w, h) = (self.format.width, self.format.height);
        for o in &ovs {
            let g = if o.level > 0.0 { layout::overlay(o.o.transition, o.level, o.o.rect, w, h) } else { Pad::HIDDEN };
            self.kb_overlay(o, g);
        }
        self.kb_ftb(ftb);
        Ok(())
    }

    /// Stops the key bus when no key output needs it any more.
    fn keybus_down_if_unused(&self) {
        let used = self.core.lock().unwrap().outputs.iter().any(|o| specs::uses_key_bus(o.out.spec.split('#').next().unwrap_or_default()));
        if !used {
            if let Some(kb) = self.keybus.lock().unwrap().take() {
                kb.runner.stop();
            }
        }
    }

    fn apply_audio(&self, c: &Core) {
        let k = if c.in_transition { c.trans_k.clamp(0.0, 1.0) } else { 0.0 };
        for s in &c.slots {
            let n = s.info.slot;
            let a = &s.info.audio;
            let follow = if !a.afv {
                1.0
            } else if c.in_transition {
                (if c.program == Some(n) { 1.0 - k } else { 0.0 }) + (if c.preview == Some(n) { k } else { 0.0 })
            } else if c.program == Some(n) {
                1.0
            } else {
                0.0
            };
            let v = if a.muted { 0.0 } else { a.volume * follow };
            if let Some(e) = self.main.by_name(&format!("vol{n}")) {
                e.set_property("volume", v.clamp(0.0, 10.0));
            }
        }
        for m in &c.mics {
            let i = &m.info;
            let v = if i.muted || !i.in_program || i.device.is_none() { 0.0 } else { i.volume };
            if let Some(e) = self.main.by_name(&format!("micvol{}", i.mic)) {
                e.set_property("volume", v.clamp(0.0, 10.0));
            }
        }
        if let Some(e) = self.main.by_name("mvol") {
            let v = if c.master.muted { 0.0 } else { c.master.volume * (1.0 - c.ftb_level) };
            e.set_property("volume", v.clamp(0.0, 10.0));
        }
    }

    // ── state out ───────────────────────────────────────────────────────

    pub fn state(&self) -> State {
        let c = self.core.lock().unwrap();
        State {
            version: env!("CARGO_PKG_VERSION").to_string(),
            format: self.format.clone(),
            slots: c.slots.iter().map(|s| s.info.clone()).collect(),
            program: c.program,
            preview: c.preview,
            transition: c.transition.clone(),
            in_transition: c.in_transition,
            tbar: c.tbar,
            tbar_inverted: c.tbar_inverted,
            ftb: c.ftb,
            overlays: c.overlays.iter().map(|o| o.o.clone()).collect(),
            outputs: c.outputs.iter().map(|o| o.out.clone()).collect(),
            master: c.master.clone(),
            capabilities: self.caps.clone(),
            audio_devices: c.devices.iter().map(|d| d.info.clone()).collect(),
            audio_outputs: c.out_devices.iter().map(|d| d.info.clone()).collect(),
            video_devices: c.video_devices.iter().map(|d| VideoDevice { id: d.info.id.clone(), name: d.info.name.clone() }).collect(),
            mics: c.mics.iter().map(|m| m.info.clone()).collect(),
            vfa: VfaState { config: c.vfa.cfg.clone(), speaking: c.vfa.speaking() },
            graphics: Graphics {
                renderer_connected: c.renderer.is_some(),
                library: c.library.clone(),
                layers: c.gfx.clone(),
            },
            osc: OscState { listen: self.osc_listen.lock().unwrap().clone(), targets: c.osc_targets.clone() },
            multiview: {
                let nums = c.slot_numbers();
                MultiviewLayout {
                    width: MV_W,
                    height: MV_H,
                    preview: Area { x: 0, y: 0, w: MV_W / 2, h: MV_H / 2 },
                    program: Area { x: MV_W / 2, y: 0, w: MV_W / 2, h: MV_H / 2 },
                    tiles: nums
                        .iter()
                        .zip(mv_layout(nums.len()))
                        .map(|(&slot, (x, y, w, h))| Tile { slot, area: Area { x, y, w, h } })
                        .collect(),
                }
            },
            snapshots: c.snapshots.values().map(|s| SnapshotInfo { number: s.number, name: s.name.clone() }).collect(),
            macros: c.macros.values().cloned().collect(),
            recording: c.recording.as_ref().map(|r| MacroActivity { number: r.number, step: r.steps.len() }),
            running_macro: c.running_macro.map(|(number, step)| MacroActivity { number, step }),
            shows: c.shows.clone(),
            stills: c.stills.clone(),
            clips: c.clips.clone(),
            media: MediaFolders {
                stills: self.folders.stills.to_string_lossy().to_string(),
                clips: self.folders.clips.to_string_lossy().to_string(),
                shows: self.folders.shows.to_string_lossy().to_string(),
            },
            timer: c.timer.state(),
            failsafe: c.failsafe,
            tally_targets: c.tally_targets.clone(),
            displays: self.displays.lock().unwrap().keys().cloned().collect(),
            triggers: c.triggers.clone(),
            aux: c.aux.clone(),
            replay: {
                let rings = self.replay_rings.lock().unwrap();
                crate::replay::ReplayState {
                    buffered_s: c.replay.cameras.iter().map(|n| (*n, rings.get(n).map(|r| r.span_ms() as f64 / 1000.0).unwrap_or(0.0))).collect(),
                    now_ms: now_ms(),
                    ..c.replay.clone()
                }
            },
        }
    }

    fn notify(&self) {
        self.changed.send_modify(|v| *v += 1);
    }

    // ── commands ────────────────────────────────────────────────────────

    pub fn handle(&self, cmd: Command) -> Result<()> {
        let persist = !matches!(
            cmd,
            Command::Cut
                | Command::Auto
                | Command::Tbar { .. }
                | Command::Ftb
                | Command::AddOutput { .. }
                | Command::RemoveOutput { .. }
                | Command::RefreshDevices
                | Command::GfxLoad { .. }
                | Command::GfxPlay { .. }
                | Command::GfxStop { .. }
                | Command::GfxUpdate { .. }
                | Command::GfxCustom { .. }
                | Command::GfxClear { .. }
                | Command::GfxRescan
                | Command::CaptureStill { .. }
                | Command::DeleteStill { .. }
                | Command::Timer { .. }
                | Command::RunMacro { .. }
                | Command::StopMacro
                | Command::DeleteShow { .. }
                | Command::SaveShow { .. }
        );
        if matches!(cmd, Command::Program { .. } | Command::Cut | Command::Auto | Command::Tbar { .. }) {
            self.core.lock().unwrap().vfa.manual(now_ms());
        }
        // A macro being recorded gets every command that worked, with the pause before it.
        let record = (self.core.lock().unwrap().recording.is_some() && prod::recordable(&cmd))
            .then(|| serde_json::to_value(&cmd).ok())
            .flatten();
        self.exec(cmd)?;
        if let Some(command) = record {
            let mut c = self.core.lock().unwrap();
            if let Some(r) = c.recording.as_mut() {
                let delay_ms = if r.steps.is_empty() { 0 } else { r.last.elapsed().as_millis() as u64 };
                r.steps.push(MacroStep { delay_ms: delay_ms.min(prod::MAX_STEP_DELAY_MS), command });
                r.last = Instant::now();
            }
        }
        self.notify();
        if persist {
            self.save();
        }
        Ok(())
    }

    /// Carries out one command; no recording, saving or notifying (snapshots
    /// and macros call this for their parts).
    fn exec(&self, cmd: Command) -> Result<()> {
        match cmd {
            Command::AddInput { spec, name } => {
                self.add_input(spec, name)?;
            }
            Command::RemoveInput { slot } => self.remove_input(slot)?,
            Command::AddMic { name } => {
                self.add_mic(name)?;
            }
            Command::RemoveMic { mic } => self.remove_mic(mic)?,
            Command::SetInput { slot, spec, name } => self.set_input(slot, Some(spec), name)?,
            Command::ClearInput { slot } => self.set_input(slot, None, None)?,
            Command::RenameInput { slot, name } => {
                let mut c = self.core.lock().unwrap();
                let i = c.si(slot)?;
                c.slots[i].info.name = name;
            }
            Command::Preview { slot } => {
                let mut c = self.core.lock().unwrap();
                c.si(slot)?;
                if c.in_transition {
                    bail!("a transition is running");
                }
                c.preview = Some(slot);
                self.apply_preview(&c);
            }
            Command::Program { slot } => {
                let mut c = self.core.lock().unwrap();
                c.si(slot)?;
                c.trans_epoch += 1;
                c.in_transition = false;
                c.tbar = if c.tbar_inverted { 1.0 } else { 0.0 };
                if c.preview == Some(slot) {
                    c.preview = c.program;
                }
                c.program = Some(slot);
                self.apply_program(&c);
                self.apply_preview(&c);
                self.apply_audio(&c);
            }
            Command::Cut => self.cut()?,
            Command::Auto => self.auto()?,
            Command::SetTransition { kind, duration_ms, easing, wipe, stinger } => {
                let mut c = self.core.lock().unwrap();
                if c.in_transition && (kind.is_some() || stinger.is_some()) {
                    bail!("a transition is running");
                }
                if let Some(k) = kind {
                    c.transition.kind = k;
                }
                if let Some(w) = wipe {
                    c.transition.wipe = crate::wipe::Wipe { softness: w.softness.clamp(0.0, 0.5), ..w };
                }
                let stinger_changed = stinger.is_some();
                if let Some(st) = stinger {
                    c.transition.stinger = st;
                }
                self.apply_wipe(&c, None);
                let want = (c.transition.kind == TransitionKind::Stinger).then(|| c.transition.stinger.clone()).flatten();
                drop(c);
                if stinger_changed || kind.is_some() {
                    self.prepare_stinger(want)?;
                }
                let mut c = self.core.lock().unwrap();
                if let Some(d) = duration_ms {
                    c.transition.duration_ms = d.min(60_000);
                }
                if let Some(e) = easing {
                    c.transition.easing = e;
                }
            }
            Command::Tbar { value } => self.tbar(value)?,
            Command::Ftb => self.ftb(),
            Command::Overlay { index, slot, rect, transition, duration_ms, keyer } => {
                let i = overlay_idx(index)?;
                let mut c = self.core.lock().unwrap();
                if let Some(Some(s)) = slot {
                    c.si(s)?;
                }
                let nums = c.slot_numbers();
                let o = &mut c.overlays[i];
                if let Some(s) = slot {
                    o.o.slot = s;
                }
                if let Some(r) = rect {
                    o.o.rect = Rect {
                        x: r.x.clamp(-1.0, 2.0),
                        y: r.y.clamp(-1.0, 2.0),
                        w: r.w.clamp(0.01, 2.0),
                        h: r.h.clamp(0.01, 2.0),
                    };
                }
                if let Some(t) = transition {
                    o.o.transition = t;
                }
                if let Some(d) = duration_ms {
                    o.o.duration_ms = d.min(60_000);
                }
                if let Some(k) = keyer {
                    o.o.keyer = k.clamped();
                }
                let snapshot = OverlayRt { o: o.o.clone(), level: o.level, epoch: o.epoch };
                self.apply_overlay(&nums, &snapshot);
            }
            Command::OverlayOn { index, on } => self.overlay_on(overlay_idx(index)?, on),
            Command::Audio { slot, volume, muted, afv, delay_ms } => {
                let mut c = self.core.lock().unwrap();
                let i = c.si(slot)?;
                let a = &mut c.slots[i].info.audio;
                if let Some(v) = volume {
                    a.volume = v.clamp(0.0, 2.0);
                }
                if let Some(m) = muted {
                    a.muted = m;
                }
                if let Some(f) = afv {
                    a.afv = f;
                }
                if let Some(d) = delay_ms {
                    a.delay_ms = d.min(MAX_DELAY_MS);
                }
                self.apply_audio(&c);
                self.apply_delays(&c);
            }
            Command::Master { volume, muted } => {
                let mut c = self.core.lock().unwrap();
                if let Some(v) = volume {
                    c.master.volume = v.clamp(0.0, 2.0);
                }
                if let Some(m) = muted {
                    c.master.muted = m;
                }
                self.apply_audio(&c);
            }
            Command::AddOutput { spec } => self.add_output(spec)?,
            Command::RemoveOutput { id } => self.remove_output(&id)?,
            Command::SetMic { mic, device, channel, name, stereo } => {
                if let Some(st) = stereo {
                    let mut c = self.core.lock().unwrap();
                    let i = c.mi(mic)?;
                    c.mics[i].info.stereo = st;
                }
                self.set_mic(mic, Some((device, channel)), name)?
            }
            Command::ClearMic { mic } => self.set_mic(mic, None, None)?,
            Command::RenameMic { mic, name } => {
                let mut c = self.core.lock().unwrap();
                let i = c.mi(mic)?;
                c.mics[i].info.name = name;
            }
            Command::MicStrip { mic, strip } => self.mic_strip(mic, strip)?,
            Command::MicAudio { mic, volume, muted, in_program, delay_ms } => {
                let mut c = self.core.lock().unwrap();
                let i = c.mi(mic)?;
                let m = &mut c.mics[i].info;
                if let Some(v) = volume {
                    m.volume = v.clamp(0.0, 2.0);
                }
                if let Some(x) = muted {
                    m.muted = x;
                }
                if let Some(x) = in_program {
                    m.in_program = x;
                }
                if let Some(d) = delay_ms {
                    m.delay_ms = d.min(MAX_DELAY_MS);
                }
                self.apply_audio(&c);
                self.apply_delays(&c);
            }
            Command::RefreshDevices => {
                let (found, outs, video) = (devices::list(), devices::list_outputs(), devices::list_video());
                let mut c = self.core.lock().unwrap();
                c.devices = found;
                c.out_devices = outs;
                c.video_devices = video;
            }
            Command::SetVfa {
                enabled,
                rules,
                wide_slot,
                threshold_db,
                dominance_db,
                attack_ms,
                min_shot_ms,
                silence_ms,
                max_shot_ms,
                wide_break_ms,
                transition,
            } => {
                let mut c = self.core.lock().unwrap();
                let slot_nums = c.slot_numbers();
                let mic_nums: Vec<usize> = c.mics.iter().map(|m| m.info.mic).collect();
                let has_slot = |n: usize| -> Result<()> {
                    if slot_nums.contains(&n) { Ok(()) } else { bail!("no input {n}") }
                };
                let v = &mut c.vfa;
                let cfg = &mut v.cfg;
                if let Some(r) = rules {
                    for rule in &r {
                        has_slot(rule.camera)?;
                        let ok = rule
                            .source
                            .split_once(':')
                            .and_then(|(k, n)| n.parse::<usize>().ok().map(|n| (k, n)))
                            .is_some_and(|(k, n)| match k {
                                "slot" => slot_nums.contains(&n),
                                "mic" => mic_nums.contains(&n),
                                _ => false,
                            });
                        if !ok {
                            bail!("unknown audio source '{}'", rule.source);
                        }
                    }
                    cfg.rules = r;
                }
                if let Some(w) = wide_slot {
                    if let Some(n) = w {
                        has_slot(n)?;
                    }
                    cfg.wide_slot = w;
                }
                if let Some(x) = threshold_db {
                    cfg.threshold_db = x.clamp(-90.0, 0.0);
                }
                if let Some(x) = dominance_db {
                    cfg.dominance_db = x.clamp(0.0, 40.0);
                }
                if let Some(x) = attack_ms {
                    cfg.attack_ms = x.min(10_000);
                }
                if let Some(x) = min_shot_ms {
                    cfg.min_shot_ms = x.min(120_000);
                }
                if let Some(x) = silence_ms {
                    cfg.silence_ms = x.min(120_000);
                }
                if let Some(x) = max_shot_ms {
                    cfg.max_shot_ms = x.min(600_000);
                }
                if let Some(x) = wide_break_ms {
                    cfg.wide_break_ms = x.min(120_000);
                }
                if let Some(x) = transition {
                    cfg.transition = x;
                }
                if let Some(e) = enabled {
                    if e && !cfg.enabled {
                        v.reset();
                    }
                    v.cfg.enabled = e;
                }
            }
            Command::GfxLoad { layer, graphic_id, data } => {
                let i = gfx_idx(layer)?;
                let data = data.unwrap_or_else(|| serde_json::json!({}));
                self.to_renderer(serde_json::json!({"type":"load","layer":layer,"graphicId":graphic_id,"data":data}))?;
                let mut c = self.core.lock().unwrap();
                let l = &mut c.gfx[i];
                l.graphic_id = Some(graphic_id);
                l.data = data;
                l.status = GfxStatus::Loading;
                l.error = None;
                l.step = 0;
            }
            Command::GfxPlay { layer, delta, goto, skip_animation } => {
                gfx_idx(layer)?;
                let mut params = serde_json::Map::new();
                if let Some(d) = delta {
                    params.insert("delta".into(), d.into());
                }
                if let Some(g) = goto {
                    params.insert("goto".into(), g.into());
                }
                if let Some(s) = skip_animation {
                    params.insert("skipAnimation".into(), s.into());
                }
                self.to_renderer(serde_json::json!({"type":"play","layer":layer,"params":params}))?;
            }
            Command::GfxStop { layer, skip_animation } => {
                gfx_idx(layer)?;
                let params = match skip_animation {
                    Some(s) => serde_json::json!({"skipAnimation": s}),
                    None => serde_json::json!({}),
                };
                self.to_renderer(serde_json::json!({"type":"stop","layer":layer,"params":params}))?;
            }
            Command::GfxUpdate { layer, data } => {
                let i = gfx_idx(layer)?;
                self.to_renderer(serde_json::json!({"type":"update","layer":layer,"data":data}))?;
                self.core.lock().unwrap().gfx[i].data = data;
            }
            Command::GfxCustom { layer, id, payload } => {
                gfx_idx(layer)?;
                let payload = payload.unwrap_or_else(|| serde_json::json!({}));
                self.to_renderer(serde_json::json!({"type":"custom","layer":layer,"id":id,"payload":payload}))?;
            }
            Command::GfxClear { layer } => {
                let i = gfx_idx(layer)?;
                self.to_renderer(serde_json::json!({"type":"clear","layer":layer}))?;
                let mut c = self.core.lock().unwrap();
                let l = &mut c.gfx[i];
                l.graphic_id = None;
                l.status = GfxStatus::Empty;
                l.step = 0;
                l.error = None;
            }
            Command::GfxRescan => self.to_renderer(serde_json::json!({"type":"rescan"}))?,
            Command::SetOscTargets { targets } => {
                let mut clean = Vec::new();
                for t in targets {
                    let t = t.trim().to_string();
                    let ok = t.rsplit_once(':').is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok());
                    if !ok {
                        bail!("OSC target must be host:port, got '{t}'");
                    }
                    if !clean.contains(&t) {
                        clean.push(t);
                    }
                }
                self.core.lock().unwrap().osc_targets = clean;
            }
            Command::SaveSnapshot { number, name } => self.save_snapshot(number, name)?,
            Command::RecallSnapshot { number, take } => self.recall_snapshot(number, take.unwrap_or_default())?,
            Command::DeleteSnapshot { number } => {
                self.core.lock().unwrap().snapshots.remove(&number).ok_or_else(|| anyhow!("no snapshot {number}"))?;
            }
            Command::RecordMacro { number, name } => {
                if number == 0 {
                    bail!("macro numbers start at 1");
                }
                let mut c = self.core.lock().unwrap();
                if c.running_macro.is_some() {
                    bail!("a macro is running");
                }
                let name = name
                    .filter(|n| !n.trim().is_empty())
                    .or_else(|| c.macros.get(&number).map(|m| m.name.clone()))
                    .unwrap_or_else(|| format!("Macro {number}"));
                c.recording = Some(Recording { number, name, steps: Vec::new(), last: Instant::now() });
            }
            Command::StopRecording => {
                let mut c = self.core.lock().unwrap();
                let r = c.recording.take().ok_or_else(|| anyhow!("nothing is being recorded"))?;
                c.macros.insert(r.number, Macro { number: r.number, name: r.name, steps: r.steps });
            }
            Command::SetMacro { number, name, steps } => {
                if number == 0 {
                    bail!("macro numbers start at 1");
                }
                let m = Macro { number, name: if name.trim().is_empty() { format!("Macro {number}") } else { name }, steps };
                m.check()?;
                self.core.lock().unwrap().macros.insert(number, m);
            }
            Command::RunMacro { number } => self.run_macro(number)?,
            Command::StopMacro => {
                let mut c = self.core.lock().unwrap();
                c.macro_epoch += 1;
                c.running_macro = None;
            }
            Command::DeleteMacro { number } => {
                self.core.lock().unwrap().macros.remove(&number).ok_or_else(|| anyhow!("no macro {number}"))?;
            }
            Command::SaveShow { name } => self.save_show(&name)?,
            Command::LoadShow { name } => self.load_show(&name)?,
            Command::DeleteShow { name } => {
                let path = Folders::inside(&self.folders.shows, &format!("{}.json", name.trim()))?;
                std::fs::remove_file(&path).with_context(|| format!("cannot delete show '{name}'"))?;
                self.rescan_media();
            }
            Command::CaptureStill { source, name } => self.capture_still(source, name)?,
            Command::PickKeyColor { index, x, y } => self.pick_key_color(index, x, y)?,
            Command::DeleteStill { name } => {
                let path = Folders::inside(&self.folders.stills, &name)?;
                std::fs::remove_file(&path).with_context(|| format!("cannot delete still '{name}'"))?;
                self.rescan_media();
            }
            Command::Timer { action, countdown_ms } => {
                let mut c = self.core.lock().unwrap();
                if let Some(cd) = countdown_ms {
                    c.timer.countdown_ms = cd.map(|v| v.min(86_400_000));
                }
                match action {
                    Some(TimerAction::Start) => c.timer.start(),
                    Some(TimerAction::Stop) => c.timer.stop(),
                    Some(TimerAction::Reset) => c.timer.reset(),
                    Some(TimerAction::Toggle) => {
                        if c.timer.state().running {
                            c.timer.stop()
                        } else {
                            c.timer.start()
                        }
                    }
                    None => {}
                }
                let text = c.timer.state().text;
                drop(c);
                self.show_timer(&text);
            }
            Command::SetFailsafe { slot } => {
                let mut c = self.core.lock().unwrap();
                if let Some(s) = slot {
                    if let Some(n) = s {
                        c.si(n)?;
                    }
                    c.failsafe = s;
                }
            }
            Command::Transport { slot, action, position_ms, index } => {
                if action == player::Action::Item {
                    let playing = {
                        let c = self.core.lock().unwrap();
                        let i = c.si(slot)?;
                        c.slots[i].info.player.as_ref().map(|p| p.playing).ok_or_else(|| anyhow!("input {slot} plays no clip"))?
                    };
                    self.start_item(slot, index.ok_or_else(|| anyhow!("item needs index"))?, playing)?
                } else {
                    self.transport(slot, action, position_ms)?
                }
            }
            Command::SetPlayer { slot, items, loop_clip, loop_list, in_ms, out_ms, play_on_program, end_cut_to } => {
                let restart = {
                    let mut c = self.core.lock().unwrap();
                    let i = c.si(slot)?;
                    if let Some(Some(t)) = end_cut_to {
                        c.si(t)?;
                    }
                    if let Some(it) = &items {
                        if it.is_empty() || !it.iter().all(|x| player::is_media(x)) {
                            bail!("playlist items must be clip:<name> or file:<path>");
                        }
                    }
                    let p = c.slots[i].info.player.get_or_insert_with(|| Player { items: Vec::new(), ..Player::single("") });
                    if let Some(v) = loop_clip {
                        p.loop_clip = v;
                    }
                    if let Some(v) = loop_list {
                        p.loop_list = v;
                    }
                    if let Some(v) = in_ms {
                        p.in_ms = v;
                    }
                    if let Some(v) = out_ms {
                        p.out_ms = v;
                    }
                    if let Some(v) = play_on_program {
                        p.play_on_program = v;
                    }
                    if let Some(v) = end_cut_to {
                        p.end_cut_to = v;
                    }
                    if let Some(it) = items {
                        p.items = it;
                        true
                    } else {
                        p.items.is_empty()
                    }
                };
                if restart {
                    self.start_item(slot, 0, false)?;
                }
            }
            Command::SetAux { index, source, muted } => {
                let restart = {
                    let mut c = self.core.lock().unwrap();
                    if let Some(crate::buses::AuxSource::Input { slot }) = &source {
                        c.si(*slot)?;
                    }
                    let a = c.aux.get_mut(index.wrapping_sub(1)).ok_or_else(|| anyhow!("aux bus must be 1..{}", crate::buses::AUX_BUSES))?;
                    if let Some(m) = muted {
                        a.muted = m;
                    }
                    match source {
                        Some(s) if s != a.source => {
                            a.source = s;
                            a.resume = None;
                            true
                        }
                        _ => false,
                    }
                };
                if restart {
                    self.start_aux(index);
                }
                self.apply_aux_mute();
            }
            Command::AuxBlank { index, on, still } => {
                {
                    let mut c = self.core.lock().unwrap();
                    let a = c.aux.get_mut(index.wrapping_sub(1)).ok_or_else(|| anyhow!("aux bus must be 1..{}", crate::buses::AUX_BUSES))?;
                    if on {
                        if a.resume.is_none() {
                            a.resume = Some((a.source.clone(), a.muted));
                        }
                        a.source = match still.filter(|s| !s.trim().is_empty()) {
                            Some(name) => crate::buses::AuxSource::Still { name },
                            None => crate::buses::AuxSource::Black,
                        };
                        a.muted = true;
                    } else if let Some((src, muted)) = a.resume.take() {
                        a.source = src;
                        a.muted = muted;
                    }
                }
                self.start_aux(index);
                self.apply_aux_mute();
            }
            Command::SetReplay { cameras, buffer_s, slot, speed } => {
                let restart = {
                    let mut c = self.core.lock().unwrap();
                    if let Some(cams) = &cameras {
                        for n in cams {
                            c.si(*n)?;
                        }
                    }
                    if let Some(Some(n)) = slot {
                        c.si(n)?;
                    }
                    let r = &mut c.replay;
                    let mut restart = false;
                    if let Some(cams) = cameras {
                        restart |= cams != r.cameras;
                        r.cameras = cams;
                    }
                    if let Some(b) = buffer_s {
                        r.buffer_s = b.clamp(5, 600);
                    }
                    if let Some(s) = slot {
                        r.slot = s;
                    }
                    if let Some(v) = speed {
                        r.speed = v.clamp(0.1, 2.0);
                    }
                    restart
                };
                if restart {
                    self.start_replay_recorders();
                }
            }
            Command::ReplayMark { point } => {
                let mut c = self.core.lock().unwrap();
                let now = now_ms();
                match point {
                    ReplayPoint::In => {
                        c.replay.mark_in = Some(now);
                        c.replay.mark_out = None;
                    }
                    ReplayPoint::Out => c.replay.mark_out = Some(now),
                    ReplayPoint::Clear => {
                        c.replay.mark_in = None;
                        c.replay.mark_out = None;
                    }
                }
            }
            Command::ReplayPlay { camera, speed, seconds } => {
                let (cam, from, to, speed) = self.replay_range(camera, seconds, speed)?;
                let frames = self.replay_rings.lock().unwrap().get(&cam).map(|r| r.select(from, to)).unwrap_or_default();
                if frames.is_empty() {
                    bail!("nothing recorded there yet");
                }
                *self.replay_queue.lock().unwrap() = [(frames, speed)].into();
                self.replay_next()?;
            }
            Command::ReplayStop => {
                self.replay_queue.lock().unwrap().clear();
                let pipeline = {
                    let mut c = self.core.lock().unwrap();
                    c.replay.playing = false;
                    let slot = c.replay.slot;
                    slot.and_then(|s| c.si(s).ok()).and_then(|i| c.slots[i].runner.as_ref().map(|r| r.pipeline.clone()))
                };
                // Stands on the current frame.
                if let Some(p) = pipeline {
                    let _ = p.set_state(gst::State::Paused);
                }
            }
            Command::ReplayAddClip { camera, seconds } => {
                let (cam, from, to, _) = self.replay_range(camera, seconds, None)?;
                self.core.lock().unwrap().replay.clips.push(crate::replay::Clip { camera: cam, from_ms: from, to_ms: to });
            }
            Command::ReplayClearClips => self.core.lock().unwrap().replay.clips.clear(),
            Command::ReplayReel { speed } => {
                let (clips, speed) = {
                    let c = self.core.lock().unwrap();
                    (c.replay.clips.clone(), speed.unwrap_or(c.replay.speed).clamp(0.1, 2.0))
                };
                let rings = self.replay_rings.lock().unwrap();
                let queue: std::collections::VecDeque<_> = clips
                    .iter()
                    .filter_map(|cl| rings.get(&cl.camera).map(|r| r.select(cl.from_ms, cl.to_ms)))
                    .filter(|f| !f.is_empty())
                    .map(|f| (f, speed))
                    .collect();
                drop(rings);
                if queue.is_empty() {
                    bail!("no clips in the reel (or they have left the buffer)");
                }
                *self.replay_queue.lock().unwrap() = queue;
                self.replay_next()?;
            }
            Command::SetTriggers { triggers } => {
                if triggers.iter().any(|t| t.macro_number == 0) {
                    bail!("macro numbers start at 1");
                }
                self.core.lock().unwrap().triggers = triggers;
            }
            Command::SetTally { targets } => {
                let mut clean = Vec::new();
                for t in targets {
                    let t = t.trim().to_string();
                    crate::tsl::parse_target(&t)?;
                    if !clean.contains(&t) {
                        clean.push(t);
                    }
                }
                self.core.lock().unwrap().tally_targets = clean;
            }
        }
        Ok(())
    }

    // ── inputs and mics come and go ─────────────────────────────────────

    /// Builds an input's branch in the main pipeline and links it to the
    /// mixers. `n` must not be in use.
    fn add_slot_branch(&self, n: usize) -> Result<()> {
        let bin = gst::parse::bin_from_description(&slot_branch(&self.format, n), false)?;
        bin.set_property("name", format!("slot{n}"));
        let amix = self.main.by_name("amix").context("amix")?;
        let links: [(&str, &gst::Element, usize); 7] = [
            ("pgm", &self.pgm, p_main(n)),
            ("tr", &self.gfx, p_tr(n)),
            ("ov1", &self.gfx, p_overlay(n, 1)),
            ("ov2", &self.gfx, p_overlay(n, 2)),
            ("tile", &self.mv, p_tile(n)),
            ("pvw", &self.mv, p_pvw(n)),
            ("audio", &amix, n),
        ];
        for (name, ..) in &links {
            let q = bin.by_name(&format!("q_{name}_{n}")).context("branch queue")?;
            let ghost = gst::GhostPad::with_target(&q.static_pad("src").context("queue src")?)?;
            ghost.set_property("name", name.to_string());
            bin.add_pad(&ghost)?;
        }
        self.main.add(&bin)?;
        for (name, mixer, pad) in &links {
            let sink = mixer
                .request_pad_simple(&format!("sink_{pad}"))
                .with_context(|| format!("{} has no pad sink_{pad}", mixer.name()))?;
            // Hidden until the mixer decides otherwise; tiles get placed below.
            if *name != "audio" {
                sink.set_property("alpha", 0.0f64);
            }
            if name.starts_with("ov") {
                sink.set_property("zorder", Z_OVERLAY + if *name == "ov1" { 1 } else { 2 });
            }
            if *name == "tr" {
                sink.set_property("zorder", Z_TR);
            }
            bin.static_pad(name).context("ghost")?.link(&sink)?;
        }
        bin.sync_state_with_parent()?;
        self.slot_bins.lock().unwrap().insert(n, bin);
        Ok(())
    }

    /// Takes a branch out while everything runs. The mixer inputs go first:
    /// a queue may be blocked pushing into a full mixer pad, and stopping the
    /// bin before would wait for that thread forever. Releasing the mixer pad
    /// flushes it and lets the push return.
    fn remove_branch(&self, bin: gst::Bin) {
        for ghost in bin.src_pads() {
            if let Some(peer) = ghost.peer() {
                if let Some(parent) = peer.parent_element() {
                    parent.release_request_pad(&peer);
                }
            }
        }
        let _ = bin.set_state(gst::State::Null);
        let _ = self.main.remove(&bin);
    }

    fn add_mic_branch(&self, m: usize) -> Result<()> {
        let bin = gst::parse::bin_from_description(&mic_branch(m), false)?;
        bin.set_property("name", format!("mic{m}"));
        let q = bin.by_name(&format!("q_mic_{m}")).context("mic queue")?;
        let ghost = gst::GhostPad::with_target(&q.static_pad("src").context("queue src")?)?;
        bin.add_pad(&ghost)?;
        self.main.add(&bin)?;
        let amix = self.main.by_name("amix").context("amix")?;
        let sink = amix.request_pad_simple(&format!("sink_{}", MIC_PAD + m)).context("amix pad")?;
        ghost.link(&sink)?;
        bin.sync_state_with_parent()?;
        self.mic_bins.lock().unwrap().insert(m, bin);
        Ok(())
    }

    /// New input with the next free number; optionally with a source.
    fn add_input(&self, spec: Option<String>, name: Option<String>) -> Result<usize> {
        let n = {
            let mut c = self.core.lock().unwrap();
            c.last_slot = c.last_slot.max(c.slots.iter().map(|s| s.info.slot).max().unwrap_or(0)) + 1;
            c.last_slot
        };
        self.add_slot_branch(n)?;
        {
            let mut c = self.core.lock().unwrap();
            c.slots.push(new_slot(n));
            self.apply_tiles(&c);
            self.apply_audio(&c);
        }
        if spec.is_some() {
            self.set_input(n, spec, name)?;
        } else if let Some(nm) = name {
            let mut c = self.core.lock().unwrap();
            let i = c.si(n)?;
            c.slots[i].info.name = nm;
        }
        Ok(n)
    }

    fn remove_input(&self, slot: usize) -> Result<()> {
        let mut aux_back = Vec::new();
        let rt = {
            let mut c = self.core.lock().unwrap();
            let i = c.si(slot)?;
            if c.in_transition && (c.program == Some(slot) || c.preview == Some(slot)) {
                bail!("input {slot} is in a running transition");
            }
            let rt = c.slots.remove(i);
            if c.program == Some(slot) {
                c.program = None;
            }
            if c.preview == Some(slot) {
                c.preview = None;
            }
            for o in &mut c.overlays {
                if o.o.slot == Some(slot) {
                    o.o.slot = None;
                    o.o.on_air = false;
                    o.level = 0.0;
                    o.epoch += 1;
                }
            }
            if c.vfa.cfg.wide_slot == Some(slot) {
                c.vfa.cfg.wide_slot = None;
            }
            if c.failsafe == Some(slot) {
                c.failsafe = None;
            }
            c.replay.cameras.retain(|n| *n != slot);
            if c.replay.slot == Some(slot) {
                c.replay.slot = None;
            }
            for a in &mut c.aux {
                if a.source == (crate::buses::AuxSource::Input { slot }) {
                    a.source = crate::buses::AuxSource::Program;
                    aux_back.push(a.index);
                }
            }
            c.vfa.cfg.rules.retain(|r| r.camera != slot && r.source != format!("slot:{slot}"));
            rt
        };
        if let Some(r) = rt.runner {
            r.stop();
        }
        if let Some(bin) = self.slot_bins.lock().unwrap().remove(&slot) {
            self.remove_branch(bin);
        }
        self.web_stopped(slot);
        for i in aux_back {
            self.start_aux(i);
        }
        let c = self.core.lock().unwrap();
        self.apply_tiles(&c);
        self.apply_program(&c);
        self.apply_preview(&c);
        Ok(())
    }

    fn add_mic(&self, name: Option<String>) -> Result<usize> {
        let m = {
            let mut c = self.core.lock().unwrap();
            c.last_mic = c.last_mic.max(c.mics.iter().map(|m| m.info.mic).max().unwrap_or(0)) + 1;
            c.last_mic
        };
        self.add_mic_branch(m)?;
        let mut c = self.core.lock().unwrap();
        let mut rt = new_mic(m);
        if let Some(nm) = name.filter(|n| !n.trim().is_empty()) {
            rt.info.name = nm;
        }
        c.mics.push(rt);
        self.apply_audio(&c);
        Ok(m)
    }

    fn remove_mic(&self, mic: usize) -> Result<()> {
        let rt = {
            let mut c = self.core.lock().unwrap();
            let i = c.mi(mic)?;
            c.vfa.cfg.rules.retain(|r| r.source != format!("mic:{mic}"));
            c.mics.remove(i)
        };
        if let Some(r) = rt.runner {
            r.stop();
        }
        if let Some(bin) = self.mic_bins.lock().unwrap().remove(&mic) {
            self.remove_branch(bin);
        }
        Ok(())
    }

    fn set_input(&self, slot: usize, spec: Option<String>, name: Option<String>) -> Result<()> {
        let old = {
            let mut c = self.core.lock().unwrap();
            let i = c.si(slot)?;
            let s = &mut c.slots[i];
            s.epoch += 1;
            // A clip keeps its player (playlist, in/out) while it stays the current item.
            s.info.player = match &spec {
                Some(sp) if player::is_media(sp) => Some(match &s.info.player {
                    Some(p) if p.current() == Some(sp.as_str()) => p.clone(),
                    _ => Player::single(sp),
                }),
                _ => None,
            };
            s.info.spec = spec.clone();
            s.info.error = None;
            s.info.status = if spec.is_some() { SlotStatus::Starting } else { SlotStatus::Empty };
            if spec.is_none() {
                s.info.name = format!("Input {slot}");
            }
            s.runner.take()
        };
        // Stopping can take a moment; never under the lock.
        if let Some(r) = old {
            r.stop();
        }
        self.web_stopped(slot);
        if let Some(spec) = spec {
            self.start_input(slot, &spec, name);
        }
        Ok(())
    }

    fn start_input(&self, slot: usize, spec: &str, name: Option<String>) {
        let epoch = {
            let c = self.core.lock().unwrap();
            let Ok(i) = c.si(slot) else { return };
            c.slots[i].epoch
        };
        // Capture devices come from the device monitor and are built in code.
        let mut prebuilt: Option<gst::Pipeline> = None;
        let plan = match devices::parse_capture_spec(spec) {
            Some((vid, aid)) => {
                let mut c = self.core.lock().unwrap();
                if !c.video_devices.iter().any(|d| d.info.id == vid) {
                    c.video_devices = devices::list_video();
                }
                let built = match c.video_devices.iter().find(|d| d.info.id == vid) {
                    None => Err(anyhow!("capture device '{vid}' not found")),
                    Some(v) => {
                        let a = aid.and_then(|a| c.devices.iter().find(|d| d.info.id == a));
                        if aid.is_some() && a.is_none() {
                            Err(anyhow!("audio device '{}' not found", aid.unwrap_or_default()))
                        } else {
                            devices::capture_pipeline(v, a, &self.format, slot)
                        }
                    }
                };
                built.map(|p| {
                    prebuilt = Some(p);
                    specs::InputPlan { launch: String::new(), looping: false, retry: true, name: vid.to_string() }
                })
            }
            None => self.media_spec(spec).and_then(|s| specs::input(&s, &self.format, slot, has)),
        };
        let mut c = self.core.lock().unwrap();
        // The input may have been removed or changed meanwhile.
        let Ok(i) = c.si(slot) else { return };
        if c.slots[i].epoch != epoch {
            return;
        }
        let plan = match plan {
            Ok(p) => p,
            Err(e) => {
                let s = &mut c.slots[i].info;
                s.status = SlotStatus::Error;
                s.error = Some(e.to_string());
                return;
            }
        };
        if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
            c.slots[i].info.name = n;
        } else if c.slots[i].info.name.starts_with("Input ") {
            c.slots[i].info.name = plan.name.clone();
        }
        let me = self.me.clone();
        let retry = plan.retry;
        let spec_owned = spec.to_string();
        let on_event = move |ev| {
            if let Some(m) = me.upgrade() {
                m.input_event(slot, epoch, retry, &spec_owned, ev);
            }
        };
        if player::is_media(spec) && c.slots[i].info.player.is_none() {
            c.slots[i].info.player = Some(Player::single(spec));
        }
        let media = c.slots[i].info.player.clone();
        let replay = spec == "replay";
        // A paused clip (or an ended replay) holds its frame: the mixer's reader must not fall back to black.
        if let Some(v) = self.main.by_name(&format!("vin{slot}")) {
            v.set_property("timeout", if media.is_some() || replay { u64::MAX } else { 1_000_000_000u64 });
        }
        let started = match (prebuilt, &media) {
            (Some(p), _) => Runner::start_pipeline(p, false, false, on_event),
            (None, Some(_)) => gst::parse::launch(&plan.launch)
                .map_err(anyhow::Error::from)
                .and_then(|e| e.downcast::<gst::Pipeline>().map_err(|_| anyhow!("not a pipeline")))
                .and_then(|p| {
                    // The end is taken from the picture (see below): the pipeline only ends when
                    // every sink has, and a clip without sound never feeds its audio branch.
                    let me = self.me.clone();
                    let weak = p.downgrade();
                    on_video_eos(&p, &format!("in{slot}"), move || {
                        let (Some(m), Some(p)) = (me.upgrade(), weak.upgrade()) else { return };
                        if let EosAction::Seek(ms) = m.player_end(slot, epoch) {
                            seek_media(&p, ms, true);
                        }
                    });
                    Runner::start_media(p, false, on_event, || EosAction::Hold)
                }),
            (None, None) if replay => gst::parse::launch(&plan.launch)
                .map_err(anyhow::Error::from)
                .and_then(|e| e.downcast::<gst::Pipeline>().map_err(|_| anyhow!("not a pipeline")))
                .and_then(|p| {
                    let me = self.me.clone();
                    on_video_eos(&p, &format!("in{slot}"), move || {
                        if let Some(m) = me.upgrade() {
                            m.replay_ended(slot, epoch);
                        }
                    });
                    Runner::start_media(p, false, on_event, || EosAction::Hold)
                }),
            (None, None) => Runner::start(&plan.launch, plan.looping, false, on_event),
        };
        if let (Ok(r), true) = (&started, replay) {
            let next = self.replay_queue.lock().unwrap().pop_front();
            self.feed_replay(r, next);
        }
        if let (Ok(r), Some(url)) = (&started, spec.strip_prefix("web:")) {
            // The core is locked here; the port and the message to the app come from elsewhere.
            let (me, pipeline, url) = (self.me.clone(), r.pipeline.clone(), url.to_string());
            std::thread::spawn(move || {
                if let Some(m) = me.upgrade() {
                    m.web_started(&pipeline, slot, &url, epoch);
                }
            });
        }
        if let (Ok(r), Some(p)) = (&started, &media) {
            // Cued: stand on the in point; playing: start from there.
            let pipeline = r.pipeline.clone();
            let (play, start) = (p.playing, p.start_ms());
            if !play {
                let _ = pipeline.set_state(gst::State::Paused);
            }
            if start > 0 {
                std::thread::spawn(move || {
                    let _ = pipeline.state(gst::ClockTime::from_seconds(3));
                    seek_media(&pipeline, start, play);
                });
            }
        }
        self.last_frame.lock().unwrap().insert(slot, Instant::now());
        if let Ok(r) = &started {
            self.watch_frames(r, slot);
        }
        match started {
            Ok(r) => c.slots[i].runner = Some(r),
            Err(e) => {
                let s = &mut c.slots[i].info;
                s.status = SlotStatus::Error;
                s.error = Some(if spec.starts_with("decklink:") {
                    // The element only says it "failed to change state"; the usual cause is this.
                    match spec[9..].parse::<u32>() {
                        Ok(n) => format!("DeckLink {} (device {n}) not found: card or Desktop Video driver missing", n + 1),
                        Err(_) => format!("{e:#}"),
                    }
                } else {
                    format!("{e:#}")
                });
            }
        }
    }

    fn input_event(&self, slot: usize, epoch: u64, retry: bool, spec: &str, ev: Event) {
        let old = {
            let mut c = self.core.lock().unwrap();
            let Ok(i) = c.si(slot) else { return };
            if c.slots[i].epoch != epoch {
                return;
            }
            let s = &mut c.slots[i];
            let old = match ev {
                Event::Running => {
                    s.info.status = SlotStatus::Running;
                    s.info.error = None;
                    None
                }
                Event::Error(e) => {
                    s.info.status = SlotStatus::Error;
                    s.info.error = Some(e);
                    s.runner.take()
                }
                Event::Eos => {
                    s.info.status = SlotStatus::Error;
                    s.info.error = Some("source ended".into());
                    s.runner.take()
                }
            };
            if old.is_some() {
                self.failsafe_take(&mut c, slot);
            }
            old
        };
        self.notify();
        if let Some(r) = old {
            // The bus thread calls us; stop the pipeline from elsewhere.
            let me = self.me.clone();
            let spec = spec.to_string();
            std::thread::spawn(move || {
                r.stop();
                if !retry {
                    return;
                }
                std::thread::sleep(RETRY);
                let Some(m) = me.upgrade() else { return };
                {
                    let mut c = m.core.lock().unwrap();
                    let Ok(i) = c.si(slot) else { return };
                    if c.slots[i].epoch != epoch {
                        return;
                    }
                    c.slots[i].info.status = SlotStatus::Starting;
                }
                m.notify();
                m.start_input(slot, &spec, None);
                m.notify();
            });
        }
    }

    fn cut(&self) -> Result<()> {
        let mut c = self.core.lock().unwrap();
        let Some(next) = c.preview else { bail!("nothing on preview") };
        c.trans_epoch += 1;
        c.in_transition = false;
        c.tbar = if c.tbar_inverted { 1.0 } else { 0.0 };
        c.preview = c.program;
        c.program = Some(next);
        self.apply_program(&c);
        self.apply_preview(&c);
        self.apply_audio(&c);
        Ok(())
    }

    fn auto(&self) -> Result<()> {
        let (epoch, t) = {
            let mut c = self.core.lock().unwrap();
            if c.in_transition {
                return Ok(()); // like a hardware mixer: a second AUTO does not restart it
            }
            if c.preview.is_none() || c.preview == c.program {
                bail!("nothing new on preview");
            }
            if c.transition.kind == TransitionKind::Stinger && c.program.is_some() {
                drop(c);
                return self.run_stinger();
            }
            if c.transition.kind == TransitionKind::Cut || c.transition.duration_ms == 0 || c.program.is_none() {
                drop(c);
                return self.cut();
            }
            c.trans_epoch += 1;
            c.in_transition = true;
            c.trans_k = 0.0;
            (c.trans_epoch, c.transition.clone())
        };
        let me = self.me.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            let dur = t.duration_ms as f64;
            // The UI follows the T-bar along; 20 updates a second are plenty.
            let mut last_notify = Instant::now();
            loop {
                let Some(m) = me.upgrade() else { return };
                let p = (start.elapsed().as_secs_f64() * 1000.0 / dur).min(1.0);
                let k = ease(t.easing, p);
                {
                    let mut c = m.core.lock().unwrap();
                    if c.trans_epoch != epoch {
                        return;
                    }
                    c.trans_k = k;
                    c.tbar = if c.tbar_inverted { 1.0 - p } else { p };
                    m.apply_transition(&c, t.kind, k);
                    m.apply_audio(&c);
                }
                if p >= 1.0 {
                    m.finish_transition(epoch);
                    return;
                }
                if last_notify.elapsed() >= Duration::from_millis(50) {
                    last_notify = Instant::now();
                    m.notify();
                }
                drop(m);
                std::thread::sleep(TICK);
            }
        });
        Ok(())
    }

    fn finish_transition(&self, epoch: u64) {
        {
            let mut c = self.core.lock().unwrap();
            if c.trans_epoch != epoch {
                return;
            }
            c.in_transition = false;
            c.trans_k = 0.0;
            c.tbar_inverted = !c.tbar_inverted;
            c.tbar = if c.tbar_inverted { 1.0 } else { 0.0 };
            let next = c.preview;
            c.preview = c.program;
            c.program = next;
            self.apply_program(&c);
            self.apply_preview(&c);
            self.apply_audio(&c);
        }
        self.notify();
    }

    /// The T-bar drives the selected transition by hand, without easing:
    /// the hand is the curve.
    fn tbar(&self, value: f64) -> Result<()> {
        let v = value.clamp(0.0, 1.0);
        let (epoch, k) = {
            let mut c = self.core.lock().unwrap();
            if c.preview.is_none() || c.preview == c.program || c.program.is_none() {
                bail!("nothing new on preview");
            }
            // Progress counts from whichever end the lever rests at.
            let k = if c.tbar_inverted { 1.0 - v } else { v };
            c.tbar = v;
            if !c.in_transition {
                if k <= 0.0 {
                    return Ok(());
                }
                c.trans_epoch += 1;
                c.in_transition = true;
            }
            let kind = match c.transition.kind {
                TransitionKind::Cut | TransitionKind::Stinger => TransitionKind::Mix,
                k => k,
            };
            c.trans_k = k;
            if k <= 0.0 {
                // Back to the start: nothing changes on air.
                c.in_transition = false;
                c.trans_k = 0.0;
                self.apply_program(&c);
                self.apply_audio(&c);
                return Ok(());
            }
            self.apply_transition(&c, kind, k);
            self.apply_audio(&c);
            (c.trans_epoch, k)
        };
        if k >= 1.0 {
            self.finish_transition(epoch);
        }
        Ok(())
    }

    fn ftb(&self) {
        let (epoch, from, to, t) = {
            let mut c = self.core.lock().unwrap();
            c.ftb = !c.ftb;
            c.ftb_epoch += 1;
            (c.ftb_epoch, c.ftb_level, if c.ftb { 1.0 } else { 0.0 }, c.transition.clone())
        };
        let me = self.me.clone();
        animate(t.duration_ms, t.easing, move |k, _last| {
            let Some(m) = me.upgrade() else { return false };
            let mut c = m.core.lock().unwrap();
            if c.ftb_epoch != epoch {
                return false;
            }
            c.ftb_level = from + (to - from) * k.clamp(0.0, 1.0);
            m.apply_ftb(&c);
            m.apply_audio(&c);
            true
        });
    }

    fn overlay_on(&self, i: usize, on: bool) {
        let (epoch, from, easing, dur) = {
            let mut c = self.core.lock().unwrap();
            let easing = c.transition.easing;
            let o = &mut c.overlays[i];
            o.o.on_air = on;
            o.epoch += 1;
            let dur = if o.o.transition == OverlayTransition::Cut { 0 } else { o.o.duration_ms };
            (o.epoch, o.level, easing, dur)
        };
        let to = if on { 1.0 } else { 0.0 };
        let me = self.me.clone();
        animate(dur, easing, move |k, last| {
            let Some(m) = me.upgrade() else { return false };
            let mut c = m.core.lock().unwrap();
            let nums = c.slot_numbers();
            let o = &mut c.overlays[i];
            if o.epoch != epoch {
                return false;
            }
            // Overshooting curves may carry the level past 1 while flying in;
            // the fly geometry follows, the end lands exactly.
            o.level = if last { to } else { from + (to - from) * k };
            let snap = OverlayRt { o: o.o.clone(), level: o.level, epoch };
            drop(c);
            m.apply_overlay(&nums, &snap);
            true
        });
    }

    fn add_output(&self, full_spec: String) -> Result<()> {
        let (spec, route, audio_route) = crate::buses::split_routing(&full_spec)?;
        let display = specs::display_name(&spec);
        if let Some(d) = &display {
            if self.displays.lock().unwrap().contains_key(d) {
                bail!("a screen output named '{d}' exists already");
            }
        }
        let id = {
            let mut c = self.core.lock().unwrap();
            let id = format!("o{}", c.next_output);
            c.next_output += 1;
            id
        };
        let audio = format!("pgma_{id}");
        // Audio devices are built from the device monitor, not a launch line.
        let device_pipeline = match spec.strip_prefix("audio:") {
            Some(dev_id) => {
                let c = self.core.lock().unwrap();
                let dev = c
                    .out_devices
                    .iter()
                    .find(|d| d.info.id == dev_id)
                    .ok_or_else(|| anyhow!("audio output '{dev_id}' not found"))?;
                Some(devices::output_pipeline(dev, &audio)?)
            }
            None => None,
        };
        // Mix-minus: the programme sound without one input, mixed in the output itself.
        let minus = match audio_route {
            crate::buses::AudioRoute::Program => None,
            crate::buses::AudioRoute::MinusInput(n) => {
                let c = self.core.lock().unwrap();
                c.si(n)?;
                if c.outputs.iter().any(|o| o.out.spec.contains("#audio=minus:")) {
                    bail!("one mix-minus output at a time");
                }
                let inputs = c.slot_numbers();
                let mics: Vec<usize> = c.mics.iter().map(|m| m.info.mic).collect();
                Some(crate::buses::minus_audio(&inputs, &mics, n, specs::INTER_AUDIO, specs::AUDIO_CAPS))
            }
        };
        let audio_head = match &minus {
            Some((head, _)) => head.clone(),
            None => specs::audio_chain(&audio),
        };
        let mut plan = match device_pipeline {
            Some(_) => specs::OutputPlan { launch: String::new(), needs_eos: false },
            None => match spec.strip_prefix("iso:") {
                Some(folder) => self.iso_plan(folder, &audio)?,
                None => specs::output(&spec, &self.format, has, &audio_head, &route.channel())?,
            },
        };
        if let Some((_, branches)) = &minus {
            if plan.launch.contains("audiomixer name=mm") {
                plan.launch.push_str(branches);
            }
        }
        if specs::uses_key_bus(&spec) {
            self.keybus_up()?;
        }
        let tap = if device_pipeline.is_some() || plan.launch.contains(&format!("channel={audio}")) {
            Some(self.add_audio_tap(&audio)?)
        } else {
            None
        };
        self.core.lock().unwrap().outputs.push(OutputRt {
            out: Output { id: id.clone(), spec: full_spec.clone(), status: OutputStatus::Starting, error: None },
            runner: None,
            route: route.clone(),
            tap,
        });
        self.apply_aux_mute();
        let me = self.me.clone();
        let id2 = id.clone();
        let on_event = move |ev| {
            let Some(m) = me.upgrade() else { return };
            {
                let mut c = m.core.lock().unwrap();
                if let Some(o) = c.outputs.iter_mut().find(|o| o.out.id == id2) {
                    match ev {
                        Event::Running => {
                            o.out.status = OutputStatus::Running;
                            o.out.error = None;
                        }
                        Event::Error(e) => {
                            o.out.status = OutputStatus::Error;
                            o.out.error = Some(e);
                        }
                        Event::Eos => {
                            o.out.status = OutputStatus::Error;
                            o.out.error = Some("output ended".into());
                        }
                    }
                }
            }
            m.notify();
        };
        let r = match device_pipeline {
            Some(p) => Runner::start_pipeline(p, false, false, on_event),
            None => Runner::start(&plan.launch, false, plan.needs_eos, on_event),
        };
        if let Ok(r) = &r {
            if let Some(ko) = r.pipeline.by_name("ko") {
                if let (Some(sig), Some(e)) = (specs::key_signal(&spec), ko.downcast_ref::<keyer::LzKeyOut>()) {
                    e.set(sig);
                }
            }
            if let Some(d) = &display {
                self.attach_display(r, d);
            }
        }
        let mut c = self.core.lock().unwrap();
        let o = c.outputs.iter_mut().find(|o| o.out.id == id).unwrap();
        match r {
            Ok(r) => o.runner = Some(r),
            Err(e) => {
                o.out.status = OutputStatus::Error;
                o.out.error = Some(format!("{e:#}"));
            }
        }
        drop(c);
        if specs::uses_key_bus(&spec) {
            self.keybus_down_if_unused();
        }
        Ok(())
    }

    /// ISO recording: every input that has a source, and the programme, each
    /// into a file of its own, started and stopped together.
    fn iso_plan(&self, folder: &str, pgm_audio: &str) -> Result<specs::OutputPlan> {
        let inputs: Vec<(usize, String)> = {
            let c = self.core.lock().unwrap();
            c.slots.iter().filter(|s| s.info.spec.is_some()).map(|s| (s.info.slot, s.info.name.clone())).collect()
        };
        if self.core.lock().unwrap().outputs.iter().any(|o| o.out.spec.starts_with("iso:")) {
            bail!("an ISO recording is running already");
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        specs::iso(folder, &inputs, &self.format, has, pgm_audio, stamp)
    }

    /// A branch of the programme audio into its own inter-audio channel.
    fn add_audio_tap(&self, channel: &str) -> Result<gst::Bin> {
        let bin = gst::parse::bin_from_description(
            &format!("queue leaky=downstream max-size-buffers=50 ! volume name=tapvol ! interaudiosink channel={channel} sync=false async=false"),
            true,
        )?;
        self.main.add(&bin)?;
        let tee = self.main.by_name("pgmat").context("pgmat")?;
        let src = tee.request_pad_simple("src_%u").context("tee pad")?;
        src.link(&bin.static_pad("sink").context("tap sink")?)?;
        bin.sync_state_with_parent()?;
        Ok(bin)
    }

    fn remove_audio_tap(&self, bin: gst::Bin) {
        if let Some(peer) = bin.static_pad("sink").and_then(|p| p.peer()) {
            let _ = peer.unlink(&bin.static_pad("sink").unwrap());
            if let Some(tee) = peer.parent_element() {
                tee.release_request_pad(&peer);
            }
        }
        let _ = bin.set_state(gst::State::Null);
        let _ = self.main.remove(&bin);
    }

    /// Screen output: every JPEG from the pipeline goes to /output/<name>.mjpg.
    fn attach_display(&self, r: &Runner, name: &str) {
        let Some(sink) = r.pipeline.by_name("disp").and_then(|e| e.downcast::<gst_app::AppSink>().ok()) else { return };
        let (tx, _) = watch::channel(Bytes::new());
        let tx2 = tx.clone();
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some(buf) = sample.buffer() {
                        if let Ok(map) = buf.map_readable() {
                            tx2.send_replace(Bytes::copy_from_slice(map.as_slice()));
                        }
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        self.displays.lock().unwrap().insert(name.to_string(), tx);
        self.push_displays();
    }

    /// A web input listens on a free port; the graphics app renders the page into it.
    fn web_started(&self, pipeline: &gst::Pipeline, slot: usize, url: &str, epoch: u64) {
        let Some(src) = pipeline.by_name("websrc") else { return };
        let _ = pipeline.state(gst::ClockTime::from_seconds(2));
        let port = src.property::<i32>("current-port");
        if port <= 0 {
            tracing::error!("web input {slot}: no port");
            return;
        }
        {
            let c = self.core.lock().unwrap();
            if c.si(slot).ok().map(|i| c.slots[i].epoch) != Some(epoch) {
                return;
            }
        }
        self.web.lock().unwrap().insert(slot, (url.to_string(), port as u16));
        let _ = self.to_renderer(serde_json::json!({"type": "web", "slot": slot, "url": url, "port": port}));
    }

    fn web_stopped(&self, slot: usize) {
        if self.web.lock().unwrap().remove(&slot).is_some() {
            let _ = self.to_renderer(serde_json::json!({"type": "webStop", "slot": slot}));
        }
    }

    /// Screen outputs for the graphics app, which can open them full screen on a chosen display.
    fn displays_message(&self) -> String {
        let names: Vec<String> = self.displays.lock().unwrap().keys().cloned().collect();
        serde_json::json!({"type": "displays", "names": names}).to_string()
    }

    fn push_displays(&self) {
        let msg = self.displays_message();
        if let Some((_, tx)) = &self.core.lock().unwrap().renderer {
            let _ = tx.send(msg);
        }
    }

    fn remove_output(&self, id: &str) -> Result<()> {
        let rt = {
            let mut c = self.core.lock().unwrap();
            let i = c.outputs.iter().position(|o| o.out.id == id).ok_or_else(|| anyhow!("no output {id}"))?;
            c.outputs.remove(i)
        };
        if let Some(r) = rt.runner {
            r.stop();
        }
        if let Some(t) = rt.tap {
            self.remove_audio_tap(t);
        }
        if let Some(d) = specs::display_name(rt.out.spec.split('#').next().unwrap_or_default()) {
            self.displays.lock().unwrap().remove(&d);
            self.push_displays();
        }
        self.keybus_down_if_unused();
        Ok(())
    }

    /// Stops every output cleanly (recordings get their index written).
    pub fn shutdown(&self) {
        let outs: Vec<OutputRt> = std::mem::take(&mut self.core.lock().unwrap().outputs);
        for o in outs {
            if let Some(r) = o.runner {
                r.stop();
            }
        }
        if let Some(kb) = self.keybus.lock().unwrap().take() {
            kb.runner.stop();
        }
        if let Some(st) = self.stinger.lock().unwrap().take() {
            st.stop();
        }
        let _ = self.main.set_state(gst::State::Null);
    }

    // ── main bus, multiview JPEG ────────────────────────────────────────

    fn attach_jpeg(&self) -> Result<()> {
        let sink = self
            .main
            .by_name("mvjpeg")
            .context("mvjpeg")?
            .downcast::<gst_app::AppSink>()
            .map_err(|_| anyhow!("mvjpeg is not an appsink"))?;
        let tx = self.jpeg.clone();
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some(buf) = sample.buffer() {
                        if let Ok(map) = buf.map_readable() {
                            tx.send_replace(Bytes::copy_from_slice(map.as_slice()));
                        }
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        Ok(())
    }

    fn watch_main_bus(&self) {
        let Some(bus) = self.main.bus() else { return };
        let me = self.me.clone();
        std::thread::spawn(move || {
            let mut slots: BTreeMap<usize, [f64; 2]> = BTreeMap::new();
            let mut master = [-90.0, -90.0];
            let mut mics: BTreeMap<usize, f64> = BTreeMap::new();
            let mut speech: BTreeMap<String, f64> = BTreeMap::new();
            let mut last_send = Instant::now();
            loop {
                let msg = bus.timed_pop(gst::ClockTime::from_mseconds(100));
                let Some(m) = me.upgrade() else { return };
                if let Some(msg) = msg {
                    match msg.view() {
                        gst::MessageView::Element(e) => {
                            if let (Some(s), Some(src)) = (e.structure(), msg.src()) {
                                if s.name() == "level" {
                                    let name = src.name();
                                    let num = |p: &str| name.strip_prefix(p).and_then(|n| n.parse::<usize>().ok());
                                    if name == "lvlm" {
                                        master = peaks(s);
                                    } else if let Some(n) = num("lvl") {
                                        slots.insert(n, peaks(s));
                                    } else if let Some(n) = num("pre") {
                                        let r = field2(s, "rms");
                                        speech.insert(format!("slot:{n}"), r[0].max(r[1]));
                                    } else if let Some(n) = num("micpre") {
                                        let r = field2(s, "rms");
                                        speech.insert(format!("mic:{n}"), r[0].max(r[1]));
                                    } else if let Some(n) = num("miclvl") {
                                        let p = peaks(s);
                                        mics.insert(n, p[0].max(p[1]));
                                    }
                                }
                            }
                        }
                        gst::MessageView::Error(e) => {
                            tracing::error!("main pipeline: {} {:?}", e.error(), e.debug());
                        }
                        gst::MessageView::Warning(w) => {
                            tracing::warn!(
                                "main pipeline: {} ({}: {:?})",
                                w.error(),
                                msg.src().map(|s| s.path_string().to_string()).unwrap_or_default(),
                                w.debug()
                            );
                        }
                        _ => {}
                    }
                }
                if last_send.elapsed() >= Duration::from_millis(100) {
                    last_send = Instant::now();
                    m.levels.send_replace(Levels {
                        slots: slots.clone(),
                        master,
                        mics: mics.clone(),
                        speech: speech.clone(),
                    });
                    m.vfa_tick(&speech);
                }
            }
        });
    }

    // ── persistence ─────────────────────────────────────────────────────

    fn save(&self) {
        let Some(path) = &self.config else { return };
        let saved = self.saved();
        write_json(path, &saved);
    }

    /// Everything that is kept: the settings file and show files.
    fn saved(&self) -> Saved {
        {
            let c = self.core.lock().unwrap();
            Saved {
                slots: c
                    .slots
                    .iter()
                    .map(|s| SavedSlot {
                        slot: s.info.slot,
                        name: s.info.name.clone(),
                        spec: s.info.spec.clone(),
                        audio: s.info.audio.clone(),
                        player: s.info.player.clone(),
                    })
                    .collect(),
                transition: Some(c.transition.clone()),
                overlays: c.overlays.iter().map(|o| Overlay { on_air: false, ..o.o.clone() }).collect(),
                master: Some(c.master.clone()),
                program: c.program,
                preview: c.preview,
                mics: c.mics.iter().map(|m| m.info.clone()).collect(),
                vfa: Some(c.vfa.cfg.clone()),
                osc_targets: c.osc_targets.clone(),
                costs: {
                    let (a, b, measured) = self.model.lock().unwrap().costs();
                    measured.then_some((a, b))
                },
                snapshots: c.snapshots.values().cloned().collect(),
                macros: c.macros.values().cloned().collect(),
                failsafe: c.failsafe,
                tally_targets: c.tally_targets.clone(),
                triggers: c.triggers.clone(),
                aux: c
                    .aux
                    .iter()
                    .map(|a| match &a.resume {
                        // Kept un-blanked: after a restart the bus is back on its source.
                        Some((src, muted)) => crate::buses::AuxBus { source: src.clone(), muted: *muted, resume: None, ..a.clone() },
                        None => a.clone(),
                    })
                    .collect(),
                // Marks and clips refer to this run's clock: not kept.
                replay: Some(crate::replay::ReplayState { mark_in: None, mark_out: None, clips: vec![], ..c.replay.clone() }),
            }
        }
    }

    fn load_saved(&self) -> Option<Saved> {
        let path = self.config.as_ref()?;
        let bytes = std::fs::read(path).ok()?;
        match serde_json::from_slice(&bytes) {
            Ok(s) => Some(s),
            Err(e) => {
                tracing::warn!("ignoring unreadable config {}: {e}", path.display());
                None
            }
        }
    }

    /// Inputs and mics from the settings file, or a first-start set of
    /// eight inputs and four mics.
    fn restore(&self) {
        let fresh = Saved {
            slots: (1..=8)
                .map(|n| SavedSlot { slot: n, name: format!("Input {n}"), spec: None, audio: SlotAudio::default(), player: None })
                .collect(),
            mics: (1..=4).map(|m| new_mic(m).info).collect(),
            ..Default::default()
        };
        let saved = self.load_saved().unwrap_or(fresh);
        self.restore_from(saved);
    }

    /// Builds inputs, mics and settings from a settings file or a show.
    /// Expects no inputs or mics to exist.
    fn restore_from(&self, saved: Saved) {
        for s in &saved.slots {
            if let Err(e) = self.add_slot_branch(s.slot) {
                tracing::error!("input {}: {e:#}", s.slot);
            }
        }
        for m in &saved.mics {
            if let Err(e) = self.add_mic_branch(m.mic) {
                tracing::error!("mic {}: {e:#}", m.mic);
            }
        }
        let mut start = Vec::new();
        {
            let mut c = self.core.lock().unwrap();
            let built: Vec<usize> = self.slot_bins.lock().unwrap().keys().copied().collect();
            for s in saved.slots {
                if !built.contains(&s.slot) {
                    continue;
                }
                let mut rt = new_slot(s.slot);
                rt.info.name = s.name;
                rt.info.audio = s.audio;
                rt.info.player = s.player.map(|mut p| {
                    // A single looping background clip plays on as before; a playlist comes back cued.
                    p.playing = p.items.len() == 1 && p.loop_clip && !p.play_on_program;
                    p
                });
                if let Some(spec) = s.spec {
                    rt.info.spec = Some(spec.clone());
                    rt.info.status = SlotStatus::Starting;
                    start.push((s.slot, spec));
                }
                c.slots.push(rt);
            }
            if let Some(t) = saved.transition {
                c.transition = t;
                let want = (c.transition.kind == TransitionKind::Stinger).then(|| c.transition.stinger.clone()).flatten();
                let me = self.me.clone();
                std::thread::spawn(move || {
                    if let Some(m) = me.upgrade() {
                        if let Err(e) = m.prepare_stinger(want) {
                            tracing::warn!("stinger: {e:#}");
                        }
                    }
                });
            }
            for o in saved.overlays {
                if let Some(rt) = c.overlays.get_mut(o.index.wrapping_sub(1)) {
                    rt.o = Overlay { on_air: false, ..o };
                }
            }
            if let Some(m) = saved.master {
                c.master = m;
            }
            let built: Vec<usize> = self.mic_bins.lock().unwrap().keys().copied().collect();
            for m in saved.mics {
                if built.contains(&m.mic) {
                    let mut rt = new_mic(m.mic);
                    rt.info = Mic { status: SlotStatus::Empty, error: None, ..m };
                    c.mics.push(rt);
                }
            }
            if let Some(v) = saved.vfa {
                // Never come back cutting on its own: the operator switches it on.
                c.vfa = Vfa::new(crate::vfa::VfaConfig { enabled: false, ..v });
            }
            c.osc_targets = saved.osc_targets;
            c.snapshots = saved.snapshots.into_iter().map(|s| (s.number, s)).collect();
            c.macros = saved.macros.into_iter().filter(|m| m.check().is_ok()).map(|m| (m.number, m)).collect();
            c.tally_targets = saved.tally_targets.into_iter().filter(|t| crate::tsl::parse_target(t).is_ok()).collect();
            c.triggers = saved.triggers;
            if let Some(r) = saved.replay {
                c.replay = r;
            }
            for a in saved.aux {
                if let Some(slot) = c.aux.get_mut(a.index.wrapping_sub(1)) {
                    *slot = a;
                }
            }
            if saved.costs.is_some() {
                self.model.lock().unwrap().prior = saved.costs;
            }
            let nums = c.slot_numbers();
            c.program = saved.program.filter(|n| nums.contains(n));
            c.preview = saved.preview.filter(|n| nums.contains(n));
            c.failsafe = saved.failsafe.filter(|n| nums.contains(n));
            let ovs: Vec<OverlayRt> =
                c.overlays.iter().map(|o| OverlayRt { o: o.o.clone(), level: o.level, epoch: o.epoch }).collect();
            for o in &ovs {
                self.apply_overlay(&nums, o);
            }
            self.apply_tiles(&c);
            self.apply_program(&c);
            self.apply_preview(&c);
            self.apply_audio(&c);
            self.apply_delays(&c);
        }
        for (slot, spec) in start {
            let name = {
                let c = self.core.lock().unwrap();
                c.si(slot).map(|i| c.slots[i].info.name.clone()).ok()
            };
            self.start_input(slot, &spec, name);
        }
        let mics: Vec<(usize, String, u32)> = self
            .core
            .lock()
            .unwrap()
            .mics
            .iter()
            .filter_map(|m| m.info.device.clone().map(|d| (m.info.mic, d, m.info.channel)))
            .collect();
        for (mic, dev, ch) in mics {
            let _ = self.set_mic(mic, Some((dev, ch)), None);
        }
        self.notify();
    }
}

impl Mixer {
    // ── microphones ─────────────────────────────────────────────────────

    fn set_mic(&self, mic: usize, source: Option<(String, u32)>, name: Option<String>) -> Result<()> {
        let (old, epoch) = {
            let mut c = self.core.lock().unwrap();
            let i = c.mi(mic)?;
            let m = &mut c.mics[i];
            m.epoch += 1;
            m.info.error = None;
            if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
                m.info.name = n;
            }
            match &source {
                Some((dev, ch)) => {
                    m.info.device = Some(dev.clone());
                    m.info.channel = *ch;
                    m.info.status = SlotStatus::Starting;
                }
                None => {
                    m.info.device = None;
                    m.info.status = SlotStatus::Empty;
                }
            }
            let epoch = m.epoch;
            let old = m.runner.take();
            self.apply_audio(&c);
            (old, epoch)
        };
        if let Some(r) = old {
            r.stop();
        }
        let Some((dev, ch)) = source else { return Ok(()) };
        let mut c = self.core.lock().unwrap();
        if !c.devices.iter().any(|d| d.info.id == dev) {
            // Plugged in after start: look again once.
            c.devices = devices::list();
        }
        let i = c.mi(mic)?;
        let built = match c.devices.iter().find(|d| d.info.id == dev) {
            Some(d) => devices::mic_pipeline(d, ch, c.mics[i].info.stereo, mic, &c.mics[i].info.strip),
            None => Err(anyhow!("audio device '{dev}' not found")),
        };
        let me = self.me.clone();
        let result = built.and_then(|p| {
            Runner::start_pipeline(p, false, false, move |ev| {
                let Some(m) = me.upgrade() else { return };
                {
                    let mut c = m.core.lock().unwrap();
                    let Ok(i) = c.mi(mic) else { return };
                    let rt = &mut c.mics[i];
                    if rt.epoch != epoch {
                        return;
                    }
                    match ev {
                        Event::Running => {
                            rt.info.status = SlotStatus::Running;
                            rt.info.error = None;
                        }
                        Event::Error(e) => {
                            rt.info.status = SlotStatus::Error;
                            rt.info.error = Some(e);
                        }
                        Event::Eos => {
                            rt.info.status = SlotStatus::Error;
                            rt.info.error = Some("device stopped".into());
                        }
                    }
                }
                m.notify();
            })
        });
        let rt = &mut c.mics[i];
        match result {
            Ok(r) => rt.runner = Some(r),
            Err(e) => {
                rt.info.status = SlotStatus::Error;
                rt.info.error = Some(format!("{e:#}"));
            }
        }
        Ok(())
    }

    /// Merges partial strip settings. Denoising changes the pipeline and
    /// restarts the mic; everything else is changed while it runs.
    fn mic_strip(&self, mic: usize, patch: serde_json::Value) -> Result<()> {
        let (restart, device) = {
            let mut c = self.core.lock().unwrap();
            let i = c.mi(mic)?;
            let m = &mut c.mics[i];
            let mut v = serde_json::to_value(&m.info.strip)?;
            if let (Some(obj), Some(p)) = (v.as_object_mut(), patch.as_object()) {
                for (k, x) in p {
                    obj.insert(k.clone(), x.clone());
                }
            }
            let new: crate::dsp::StripParams = serde_json::from_value(v).map_err(|e| anyhow!("strip: {e}"))?;
            let new = new.clamped();
            let restart = new.denoise != m.info.strip.denoise;
            m.info.strip = new.clone();
            if !restart {
                if let Some(e) = m
                    .runner
                    .as_ref()
                    .and_then(|r| r.pipeline.by_name("strip"))
                    .and_then(|e| e.downcast::<crate::strip_element::LzStrip>().ok())
                {
                    e.set_params(new);
                }
            }
            (restart, m.info.device.clone().map(|d| (d, m.info.channel)))
        };
        if restart && device.is_some() {
            self.set_mic(mic, device, None)?;
        }
        Ok(())
    }

    /// Lip-sync delay per source: the mixer pad shifts the running time of
    /// that source; the queue in front of it holds the extra audio.
    fn apply_delays(&self, c: &Core) {
        let Some(amix) = self.main.by_name("amix") else { return };
        let ns = |ms: u32| ms as i64 * 1_000_000;
        for s in &c.slots {
            if let Some(p) = amix.static_pad(&format!("sink_{}", s.info.slot)) {
                p.set_offset(ns(s.info.audio.delay_ms));
            }
        }
        for m in &c.mics {
            if let Some(p) = amix.static_pad(&format!("sink_{}", MIC_PAD + m.info.mic)) {
                p.set_offset(ns(m.info.delay_ms));
            }
        }
    }

    /// Folder inputs show the newest image; look once a second for a newer one.
    fn watch_folders(&self) {
        let me = self.me.clone();
        std::thread::spawn(move || {
            let mut seen: std::collections::HashMap<usize, (std::path::PathBuf, Option<std::time::SystemTime>)> =
                Default::default();
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let Some(m) = me.upgrade() else { return };
                // The stores are folders: files dropped in show up by themselves.
                if m.rescan_media() {
                    m.notify();
                }
                let folders: Vec<(usize, String, String)> = m
                    .core
                    .lock()
                    .unwrap()
                    .slots
                    .iter()
                    .filter_map(|s| {
                        let spec = s.info.spec.clone()?;
                        spec.starts_with("folder:").then(|| (s.info.slot, spec, s.info.name.clone()))
                    })
                    .collect();
                seen.retain(|slot, _| folders.iter().any(|f| f.0 == *slot));
                for (slot, spec, name) in folders {
                    let Some(img) = specs::newest_image(std::path::Path::new(&spec[7..])) else { continue };
                    let mtime = std::fs::metadata(&img).and_then(|m| m.modified()).ok();
                    let now = (img, mtime);
                    match seen.get(&slot) {
                        Some(prev) if *prev == now => {}
                        Some(_) => {
                            seen.insert(slot, now);
                            let _ = m.set_input(slot, Some(spec), Some(name));
                            m.notify();
                        }
                        None => {
                            seen.insert(slot, now);
                        }
                    }
                }
            }
        });
    }

    /// Once a second: CPU, memory, programme frame rate and the forecast.
    fn watch_load(&self) {
        // Every programme frame passes the graphics stage once.
        if let Some(src) = self.gfx.static_pad("src") {
            let frames = self.frames.clone();
            src.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
                frames.fetch_add(1, Ordering::Relaxed);
                gst::PadProbeReturn::Ok
            });
        }
        let me = self.me.clone();
        std::thread::spawn(move || {
            use sysinfo::{ProcessesToUpdate, System};
            let mut sys = System::new();
            let pid = sysinfo::get_current_pid().ok();
            let mut last_frames = 0u64;
            let mut last_t = Instant::now();
            let mut stable_since = Instant::now();
            let mut last_counts = (usize::MAX, usize::MAX);
            let mut slow_secs = 0;
            let mut sys_avg: std::collections::VecDeque<f64> = Default::default();
            let mut last_timer = String::new();
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let Some(m) = me.upgrade() else { return };
                m.apply_labels();
                m.check_stall();
                let t = m.core.lock().unwrap().timer.state();
                if t.text != last_timer {
                    m.show_timer(&t.text);
                    if t.running {
                        m.notify();
                    }
                    last_timer = t.text;
                }
                sys.refresh_cpu_usage();
                sys.refresh_memory();
                if let Some(pid) = pid {
                    sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
                }
                let cores = sys.cpus().len().max(1);
                let (proc_cpu, proc_mem) = pid
                    .and_then(|p| sys.process(p))
                    .map(|p| (p.cpu_usage() as f64, p.memory() / 1_048_576))
                    .unwrap_or((0.0, 0));
                let frames = m.frames.load(Ordering::Relaxed);
                let dt = last_t.elapsed().as_secs_f64();
                last_t = Instant::now();
                let fps = (frames - last_frames) as f64 / dt.max(0.001);
                last_frames = frames;
                let nominal = m.format.fps;
                slow_secs = if fps < nominal * 0.95 { slow_secs + 1 } else { 0 };
                let overloaded = slow_secs >= 2;
                let (inputs, mics) = {
                    let c = m.core.lock().unwrap();
                    (
                        c.slots.iter().filter(|s| s.info.status == SlotStatus::Running).count(),
                        c.mics.iter().filter(|x| x.info.status == SlotStatus::Running).count(),
                    )
                };
                // Learn only from steady states: counts unchanged for 3 s.
                if (inputs, mics) != last_counts {
                    last_counts = (inputs, mics);
                    stable_since = Instant::now();
                } else if stable_since.elapsed() >= Duration::from_secs(3) && !overloaded {
                    m.model.lock().unwrap().add(inputs, mics, proc_cpu);
                }
                let system = sys.global_cpu_usage() as f64;
                // A 3-sample average keeps the forecast from jumping with every spike.
                sys_avg.push_back(system);
                if sys_avg.len() > 3 {
                    sys_avg.pop_front();
                }
                let system_avg = sys_avg.iter().sum::<f64>() / sys_avg.len() as f64;
                let forecast = crate::perf::forecast(&m.model.lock().unwrap(), cores, system_avg, overloaded);
                m.perf.send_replace(crate::perf::Perf {
                    cpu: (proc_cpu / cores as f64 * 10.0).round() / 10.0,
                    system_cpu: (sys.global_cpu_usage() as f64 * 10.0).round() / 10.0,
                    cores,
                    memory_used_mb: sys.used_memory() / 1_048_576,
                    memory_total_mb: sys.total_memory() / 1_048_576,
                    process_memory_mb: proc_mem,
                    output_fps: (fps * 10.0).round() / 10.0,
                    nominal_fps: nominal,
                    overloaded,
                    running_inputs: inputs,
                    running_mics: mics,
                    forecast,
                });
            }
        });
    }

    // ── video follows audio ─────────────────────────────────────────────

    fn vfa_tick(&self, speech: &BTreeMap<String, f64>) {
        let (cam, transition, changed) = {
            let mut c = self.core.lock().unwrap();
            if !c.vfa.cfg.enabled || c.in_transition {
                return;
            }
            let before = c.vfa.speaking();
            let cam = c.vfa.tick(now_ms(), speech);
            (cam, c.vfa.cfg.transition, before != c.vfa.speaking())
        };
        if let Some(cam) = cam {
            let program = self.core.lock().unwrap().program;
            if program != Some(cam) {
                let r = match transition {
                    crate::vfa::VfaTransition::Cut => self.take(cam),
                    crate::vfa::VfaTransition::Auto => {
                        {
                            let mut c = self.core.lock().unwrap();
                            c.preview = Some(cam);
                            self.apply_preview(&c);
                        }
                        self.auto()
                    }
                };
                if let Err(e) = r {
                    tracing::warn!("video follows audio: {e:#}");
                }
            }
        }
        if cam.is_some() || changed {
            self.notify();
        }
    }

    /// Straight to programme without touching what the operator has on preview.
    fn take(&self, slot: usize) -> Result<()> {
        let mut c = self.core.lock().unwrap();
        c.si(slot)?;
        c.trans_epoch += 1;
        c.in_transition = false;
        c.tbar = if c.tbar_inverted { 1.0 } else { 0.0 };
        c.program = Some(slot);
        self.apply_program(&c);
        self.apply_audio(&c);
        Ok(())
    }

    // ── graphics renderer ───────────────────────────────────────────────

    fn to_renderer(&self, msg: serde_json::Value) -> Result<()> {
        let c = self.core.lock().unwrap();
        let Some((_, tx)) = &c.renderer else { bail!("graphics renderer not connected") };
        tx.send(msg.to_string()).map_err(|_| anyhow!("graphics renderer not connected"))
    }

    /// A renderer connected. The newest one wins; returns its id.
    pub fn renderer_attach(&self, tx: mpsc::UnboundedSender<String>) -> u64 {
        let hello = serde_json::json!({
            "type": "hello",
            "format": { "width": self.format.width, "height": self.format.height, "fps": self.format.fps },
            "layers": GFX_LAYERS,
            "framePorts": self.frame_ports,
        });
        let _ = tx.send(hello.to_string());
        let _ = tx.send(self.displays_message());

        let id = {
            let mut c = self.core.lock().unwrap();
            c.renderer_epoch += 1;
            let id = c.renderer_epoch;
            c.renderer = Some((id, tx));
            id
        };
        // Web inputs start again with a fresh port: the server source does not
        // notice that the old app went away, and serves one connection only.
        let web: Vec<(usize, String)> = {
            let c = self.core.lock().unwrap();
            c.slots.iter().filter_map(|s| s.info.spec.clone().filter(|sp| sp.starts_with("web:")).map(|sp| (s.info.slot, sp))).collect()
        };
        if !web.is_empty() {
            let me = self.me.clone();
            std::thread::spawn(move || {
                let Some(m) = me.upgrade() else { return };
                for (slot, spec) in web {
                    let _ = m.set_input(slot, Some(spec), None);
                }
                m.notify();
            });
        }
        self.notify();
        id
    }

    pub fn renderer_detach(&self, id: u64) {
        {
            let mut c = self.core.lock().unwrap();
            if c.renderer.as_ref().map(|r| r.0) != Some(id) {
                return;
            }
            c.renderer = None;
            for l in &mut c.gfx {
                l.status = GfxStatus::Empty;
                l.graphic_id = None;
                l.step = 0;
            }
        }
        // Without a renderer the held frames are stale: hide the layers.
        for l in 1..=GFX_LAYERS {
            self.gfx_seen[l - 1].store(false, Ordering::Relaxed);
            self.set_pad(&self.gfx, l, Pad::HIDDEN, 10 + l as u32);
        }
        self.notify();
    }

    pub fn renderer_message(&self, text: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return };
        let mut c = self.core.lock().unwrap();
        match v.get("type").and_then(|t| t.as_str()) {
            Some("library") => {
                if let Some(g) = v.get("graphics") {
                    c.library = serde_json::from_value(g.clone()).unwrap_or_default();
                }
            }
            Some("layer") => {
                let Some(i) = v.get("layer").and_then(|l| l.as_u64()).and_then(|l| gfx_idx(l as usize).ok()) else {
                    return;
                };
                let l = &mut c.gfx[i];
                if let Some(id) = v.get("graphicId") {
                    l.graphic_id = id.as_str().map(String::from);
                }
                if let Some(st) = v.get("status").and_then(|s| serde_json::from_value(s.clone()).ok()) {
                    l.status = st;
                }
                if let Some(step) = v.get("step").and_then(|s| s.as_i64()) {
                    l.step = step;
                }
                l.error = v.get("error").and_then(|e| e.as_str()).map(String::from);
            }
            _ => return,
        }
        drop(c);
        self.notify();
    }

    /// Frame input for a graphics layer: the renderer streams raw BGRA over
    /// TCP. When it disconnects the source ends, and we listen again.
    fn start_frames(&self, layer: usize) {
        let f = &self.format;
        let port = self.frame_ports[layer - 1];
        let launch = format!(
            "tcpserversrc host=127.0.0.1 port={port} ! rawvideoparse format=bgra width={} height={} framerate={}/{} ! videoconvert ! {} ! intervideosink name=sink channel=gfx{layer} sync=false async=false",
            f.width,
            f.height,
            f.fps_n,
            f.fps_d,
            f.caps("AYUV")
        );
        let me = self.me.clone();
        let started = Runner::start(&launch, false, false, move |ev| {
            if matches!(ev, Event::Eos | Event::Error(_)) {
                let me = me.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(200));
                    if let Some(m) = me.upgrade() {
                        m.start_frames(layer);
                    }
                });
            }
        });
        match started {
            Ok(r) => {
                // First frame since the renderer connected: show the layer.
                if let (Some(sink), Some(pad)) = (r.pipeline.by_name("sink"), self.pad(&self.gfx, layer)) {
                    let seen = self.gfx_seen[layer - 1].clone();
                    let (w, h) = (f.width, f.height);
                    let me = self.me.clone();
                    if let Some(sinkpad) = sink.static_pad("sink") {
                        sinkpad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
                            if !seen.swap(true, Ordering::Relaxed) {
                                pad.set_property("xpos", 0);
                                pad.set_property("ypos", 0);
                                pad.set_property("width", w);
                                pad.set_property("height", h);
                                pad.set_property("alpha", 1.0f64);
                                // Not from the streaming thread: the key bus lock may be held elsewhere.
                                let me = me.clone();
                                std::thread::spawn(move || {
                                    if let Some(m) = me.upgrade() {
                                        m.kb_gfx(layer, true);
                                    }
                                });
                            }
                            gst::PadProbeReturn::Ok
                        });
                    }
                }
                let old = std::mem::replace(&mut self.gfx_runners.lock().unwrap()[layer - 1], Some(r));
                // The old runner has ended already; dropping it just cleans up.
                drop(old);
            }
            Err(e) => tracing::error!("graphics layer {layer}: cannot listen on port {port}: {e:#}"),
        }
    }
}

impl Mixer {
    // ── snapshots ───────────────────────────────────────────────────────

    fn save_snapshot(&self, number: usize, name: Option<String>) -> Result<()> {
        if number == 0 {
            bail!("snapshot numbers start at 1");
        }
        let mut c = self.core.lock().unwrap();
        let name = name
            .filter(|n| !n.trim().is_empty())
            .or_else(|| c.snapshots.get(&number).map(|s| s.name.clone()))
            .unwrap_or_else(|| format!("Snapshot {number}"));
        let snap = Snapshot {
            number,
            name,
            program: c.program,
            preview: c.preview,
            transition: c.transition.clone(),
            overlays: c.overlays.iter().map(|o| o.o.clone()).collect(),
            graphics: c
                .gfx
                .iter()
                .map(|l| prod::SnapGraphic {
                    layer: l.layer,
                    graphic_id: l.graphic_id.clone(),
                    data: l.data.clone(),
                    playing: l.status == GfxStatus::Playing,
                })
                .collect(),
            audio: c.slots.iter().map(|s| (s.info.slot, s.info.audio.clone())).collect(),
            mics: c
                .mics
                .iter()
                .map(|m| prod::SnapMic { mic: m.info.mic, volume: m.info.volume, muted: m.info.muted, in_program: m.info.in_program })
                .collect(),
            master: c.master.clone(),
        };
        c.snapshots.insert(number, snap);
        Ok(())
    }

    /// Settings first (audio, transition, overlay sources and keys), then
    /// what goes on air: overlays in or out, the programme source, graphics.
    /// Inputs that no longer exist are left out.
    fn recall_snapshot(&self, number: usize, take: Take) -> Result<()> {
        let snap = self.core.lock().unwrap().snapshots.get(&number).cloned().ok_or_else(|| anyhow!("no snapshot {number}"))?;
        let (nums, overlay_moves, program_now) = {
            let mut c = self.core.lock().unwrap();
            let nums = c.slot_numbers();
            c.transition = snap.transition.clone();
            for (n, a) in &snap.audio {
                if let Ok(i) = c.si(*n) {
                    c.slots[i].info.audio = a.clone();
                }
            }
            for m in &snap.mics {
                if let Ok(i) = c.mi(m.mic) {
                    let x = &mut c.mics[i].info;
                    x.volume = m.volume;
                    x.muted = m.muted;
                    x.in_program = m.in_program;
                }
            }
            c.master = snap.master.clone();
            let mut moves = Vec::new();
            for so in &snap.overlays {
                let Some(i) = c.overlays.iter().position(|o| o.o.index == so.index) else { continue };
                let o = &mut c.overlays[i];
                let on_air = o.o.on_air;
                o.o = Overlay { on_air, slot: so.slot.filter(|n| nums.contains(n)), ..so.clone() };
                let target = so.on_air && o.o.slot.is_some();
                if target != on_air {
                    moves.push((i, target));
                }
            }
            let ovs: Vec<OverlayRt> =
                c.overlays.iter().map(|o| OverlayRt { o: o.o.clone(), level: o.level, epoch: o.epoch }).collect();
            for o in &ovs {
                self.apply_overlay(&nums, o);
            }
            self.apply_audio(&c);
            self.apply_delays(&c);
            (nums, moves, c.program)
        };
        for (i, on) in overlay_moves {
            self.overlay_on(i, on);
        }
        let exists = |n: &usize| nums.contains(n);
        if let Some(p) = snap.program.filter(exists).filter(|p| program_now != Some(*p)) {
            self.exec(Command::Preview { slot: p })?;
            match take {
                Take::Cut => self.cut()?,
                Take::Auto => self.auto()?,
                Take::None => {}
            }
        }
        if take == Take::Cut {
            if let Some(pv) = snap.preview.filter(exists) {
                let _ = self.exec(Command::Preview { slot: pv });
            }
        }
        let layers = self.core.lock().unwrap().gfx.clone();
        for g in &snap.graphics {
            let Some(cur) = layers.iter().find(|l| l.layer == g.layer) else { continue };
            let layer = g.layer;
            let r = match &g.graphic_id {
                None if cur.graphic_id.is_some() => self.exec(Command::GfxClear { layer }),
                None => Ok(()),
                Some(id) => {
                    let mut r = Ok(());
                    if cur.graphic_id.as_ref() != Some(id) || cur.data != g.data {
                        r = self.exec(Command::GfxLoad { layer, graphic_id: id.clone(), data: Some(g.data.clone()) });
                    }
                    let playing = cur.status == GfxStatus::Playing;
                    if r.is_ok() && g.playing && (!playing || cur.graphic_id.as_ref() != Some(id)) {
                        r = self.exec(Command::GfxPlay { layer, delta: None, goto: None, skip_animation: None });
                    } else if r.is_ok() && !g.playing && playing {
                        r = self.exec(Command::GfxStop { layer, skip_animation: None });
                    }
                    r
                }
            };
            if let Err(e) = r {
                tracing::warn!("snapshot {number}, graphics layer {layer}: {e:#}");
            }
        }
        Ok(())
    }

    // ── macros ──────────────────────────────────────────────────────────

    /// Runs a macro's steps in order, each after its pause. A step that runs
    /// another macro hands over to it; StopMacro or a new macro ends this one.
    fn run_macro(&self, number: usize) -> Result<()> {
        let (m, epoch) = {
            let mut c = self.core.lock().unwrap();
            if c.recording.is_some() {
                bail!("a macro is being recorded");
            }
            let m = c.macros.get(&number).cloned().ok_or_else(|| anyhow!("no macro {number}"))?;
            c.macro_epoch += 1;
            c.running_macro = Some((number, 0));
            (m, c.macro_epoch)
        };
        let me = self.me.clone();
        std::thread::spawn(move || {
            let current = |mx: &Mixer| mx.core.lock().unwrap().macro_epoch == epoch;
            for (i, step) in m.steps.iter().enumerate() {
                let until = Instant::now() + Duration::from_millis(step.delay_ms);
                loop {
                    let Some(mx) = me.upgrade() else { return };
                    if !current(&mx) {
                        return;
                    }
                    let now = Instant::now();
                    if now >= until {
                        break;
                    }
                    drop(mx);
                    std::thread::sleep((until - now).min(Duration::from_millis(20)));
                }
                let Some(mx) = me.upgrade() else { return };
                {
                    let mut c = mx.core.lock().unwrap();
                    if c.macro_epoch != epoch {
                        return;
                    }
                    c.running_macro = Some((number, i + 1));
                }
                match serde_json::from_value::<Command>(step.command.clone()) {
                    Ok(Command::RunMacro { number: n }) if n == number => {
                        tracing::warn!("macro {number} step {} runs itself; skipped", i + 1)
                    }
                    Ok(cmd) => {
                        if matches!(cmd, Command::Program { .. } | Command::Cut | Command::Auto) {
                            mx.core.lock().unwrap().vfa.manual(now_ms());
                        }
                        if let Err(e) = mx.exec(cmd) {
                            tracing::warn!("macro {number} step {}: {e:#}", i + 1);
                        }
                    }
                    Err(e) => tracing::warn!("macro {number} step {}: {e}", i + 1),
                }
                mx.notify();
            }
            if let Some(mx) = me.upgrade() {
                {
                    let mut c = mx.core.lock().unwrap();
                    if c.macro_epoch == epoch {
                        c.running_macro = None;
                    }
                }
                mx.notify();
                mx.save();
            }
        });
        Ok(())
    }

    // ── shows ───────────────────────────────────────────────────────────

    fn save_show(&self, name: &str) -> Result<()> {
        let file = format!("{}.json", prod::safe_name(name)?);
        let path = Folders::inside(&self.folders.shows, &file)?;
        if !write_json(&path, &self.saved()) {
            bail!("cannot write {}", path.display());
        }
        self.rescan_media();
        Ok(())
    }

    /// Replaces everything with a show: inputs, mics, snapshots, macros, settings.
    fn load_show(&self, name: &str) -> Result<()> {
        let path = Folders::inside(&self.folders.shows, &format!("{}.json", name.trim()))?;
        let bytes = std::fs::read(&path).with_context(|| format!("no show '{name}'"))?;
        let saved: Saved = serde_json::from_slice(&bytes).with_context(|| format!("show '{name}' is unreadable"))?;
        self.clear_all();
        self.restore_from(saved);
        Ok(())
    }

    fn clear_all(&self) {
        {
            let mut c = self.core.lock().unwrap();
            c.trans_epoch += 1;
            c.in_transition = false;
            c.macro_epoch += 1;
            c.running_macro = None;
            c.recording = None;
        }
        let (slots, mics): (Vec<usize>, Vec<usize>) = {
            let c = self.core.lock().unwrap();
            (c.slot_numbers(), c.mics.iter().map(|m| m.info.mic).collect())
        };
        for n in slots {
            if let Err(e) = self.remove_input(n) {
                tracing::warn!("loading show: input {n}: {e:#}");
            }
        }
        for m in mics {
            let _ = self.remove_mic(m);
        }
        let mut c = self.core.lock().unwrap();
        c.program = None;
        c.preview = None;
        c.failsafe = None;
        for o in &mut c.overlays {
            o.o.on_air = false;
            o.level = 0.0;
            o.epoch += 1;
        }
        c.snapshots.clear();
        c.macros.clear();
    }

    // ── media stores ────────────────────────────────────────────────────

    /// A still from the store, for thumbnails in the UI.
    pub fn still_path(&self, name: &str) -> Option<std::path::PathBuf> {
        Folders::inside(&self.folders.stills, name).ok().filter(|p| p.is_file())
    }

    /// Reads the stills, clips and shows folders; true when something changed.
    fn rescan_media(&self) -> bool {
        let stills = prod::list_media(&self.folders.stills, &prod::STILL_EXT);
        let clips = prod::list_media(&self.folders.clips, &prod::CLIP_EXT);
        let shows: Vec<String> = prod::list_media(&self.folders.shows, &["json"])
            .into_iter()
            .filter_map(|f| f.name.strip_suffix(".json").map(String::from))
            .collect();
        let mut c = self.core.lock().unwrap();
        let changed = c.stills != stills || c.clips != clips || c.shows != shows;
        c.stills = stills;
        c.clips = clips;
        c.shows = shows;
        changed
    }

    /// `still:<name>` and `clip:<name>` point into the stores; the spec stays
    /// portable (shows keep the name, not the path).
    fn media_spec(&self, spec: &str) -> Result<String> {
        if let Some(n) = spec.strip_prefix("still:") {
            let p = Folders::inside(&self.folders.stills, n)?;
            if !p.exists() {
                bail!("still '{n}' is not in the store");
            }
            return Ok(format!("image:{}", p.display()));
        }
        if let Some(n) = spec.strip_prefix("clip:") {
            let p = Folders::inside(&self.folders.clips, n)?;
            if !p.exists() {
                bail!("clip '{n}' is not in the store");
            }
            return Ok(format!("file:{}", p.display()));
        }
        Ok(spec.to_string())
    }

    /// One frame of an input, the programme or the preview as PNG into the stills store.
    fn capture_still(&self, source: StillSource, name: Option<String>) -> Result<()> {
        let (channel, label) = {
            let c = self.core.lock().unwrap();
            let slot = |n: usize| -> Result<(String, String)> {
                let i = c.si(n)?;
                if c.slots[i].info.status != SlotStatus::Running {
                    bail!("input {n} has no picture");
                }
                Ok((format!("in{n}"), c.slots[i].info.name.clone()))
            };
            match &source {
                StillSource::Slot(n) => slot(*n)?,
                StillSource::Named(s) => match s.as_str() {
                    "program" | "programme" | "pgm" => ("pgm".to_string(), "Programme".to_string()),
                    "preview" | "pvw" => slot(c.preview.ok_or_else(|| anyhow!("nothing on preview"))?)?,
                    other => bail!("unknown still source '{other}': an input number, program or preview"),
                },
            }
        };
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let base = prod::safe_name(&label).unwrap_or_else(|_| "Still".into());
        let file = prod::still_name(name.as_deref(), &base, secs)?;
        let path = Folders::inside(&self.folders.stills, &file)?;
        let launch = format!(
            "intervideosrc channel={channel} num-buffers=1 ! {} ! videoconvert ! pngenc ! filesink location={}",
            self.format.caps(VIDEO_FORMAT),
            specs::q(&path.to_string_lossy())
        );
        let p = gst::parse::launch(&launch)?.downcast::<gst::Pipeline>().map_err(|_| anyhow!("not a pipeline"))?;
        p.set_state(gst::State::Playing).context("still capture refused to start")?;
        let msg = p.bus().and_then(|b| {
            b.timed_pop_filtered(gst::ClockTime::from_seconds(5), &[gst::MessageType::Eos, gst::MessageType::Error])
        });
        let _ = p.set_state(gst::State::Null);
        match msg.as_ref().map(|m| m.view()) {
            Some(gst::MessageView::Eos(_)) => {}
            Some(gst::MessageView::Error(e)) => bail!("still capture: {}", e.error()),
            _ => bail!("still capture timed out"),
        }
        self.rescan_media();
        Ok(())
    }

    /// Key colour from the overlay's source: the average of a small patch
    /// around (x, y), each 0..1. Switches the keyer to chroma.
    fn pick_key_color(&self, index: usize, x: f64, y: f64) -> Result<()> {
        let i = overlay_idx(index)?;
        let slot = self.core.lock().unwrap().overlays[i].o.slot.ok_or_else(|| anyhow!("overlay {index} has no source"))?;
        let (w, h) = (self.format.width, self.format.height);
        let launch = format!(
            "intervideosrc channel=in{slot} num-buffers=1 ! {} ! videoconvert ! video/x-raw,format=RGB ! appsink name=s sync=false",
            self.format.caps(VIDEO_FORMAT)
        );
        let p = gst::parse::launch(&launch)?.downcast::<gst::Pipeline>().map_err(|_| anyhow!("not a pipeline"))?;
        let sink = p.by_name("s").and_then(|e| e.downcast::<gst_app::AppSink>().ok()).context("appsink")?;
        p.set_state(gst::State::Playing)?;
        let sample = sink.try_pull_sample(gst::ClockTime::from_seconds(5));
        let _ = p.set_state(gst::State::Null);
        let sample = sample.ok_or_else(|| anyhow!("no picture from input {slot}"))?;
        let buf = sample.buffer().context("empty sample")?;
        let map = buf.map_readable()?;
        let data = map.as_slice();
        // RGB rows are padded to a multiple of 4 bytes.
        let stride = (w as usize * 3).div_ceil(4) * 4;
        let (cx, cy) = ((x.clamp(0.0, 1.0) * (w - 1) as f64) as i32, (y.clamp(0.0, 1.0) * (h - 1) as f64) as i32);
        let mut sum = [0u64; 3];
        let mut n = 0u64;
        for py in (cy - 4).max(0)..=(cy + 4).min(h - 1) {
            for px in (cx - 4).max(0)..=(cx + 4).min(w - 1) {
                let o = py as usize * stride + px as usize * 3;
                if let Some(rgb) = data.get(o..o + 3) {
                    for c in 0..3 {
                        sum[c] += rgb[c] as u64;
                    }
                    n += 1;
                }
            }
        }
        if n == 0 {
            bail!("point outside the picture");
        }
        let color = sum.map(|v| (v / n) as u8);
        let mut c = self.core.lock().unwrap();
        let nums = c.slot_numbers();
        let o = &mut c.overlays[i];
        o.o.keyer.color = color;
        o.o.keyer.mode = keyer::KeyMode::Chroma;
        let snap = OverlayRt { o: o.o.clone(), level: o.level, epoch: o.epoch };
        drop(c);
        self.apply_overlay(&nums, &snap);
        Ok(())
    }

    // ── instant replay ──────────────────────────────────────────────────

    /// One recorder per replay camera, each into its ring.
    fn start_replay_recorders(&self) {
        let (cams, keep_ms) = {
            let c = self.core.lock().unwrap();
            (c.replay.cameras.clone(), c.replay.buffer_s * 1000)
        };
        let old: Vec<Runner> = std::mem::take(&mut *self.replay_recs.lock().unwrap()).into_values().collect();
        for r in old {
            r.stop();
        }
        self.replay_rings.lock().unwrap().retain(|n, _| cams.contains(n));
        // A keyframe every 10 frames: a replay can start within 0.2 s of its mark.
        let Ok(enc) = specs::h264_gop(&has, 20000, 10) else {
            tracing::error!("replay: no H.264 encoder");
            return;
        };
        for n in cams {
            let launch = format!(
                "intervideosrc channel=in{n} ! {} ! queue ! videoconvert ! {enc} ! h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au ! appsink name=rs sync=false",
                self.format.caps(VIDEO_FORMAT)
            );
            let runner = match Runner::start(&launch, false, false, move |ev| {
                if let Event::Error(e) = ev {
                    tracing::error!("replay recorder {n}: {e}");
                }
            }) {
                Ok(r) => r,
                Err(e) => {
                    tracing::error!("replay recorder {n}: {e:#}");
                    continue;
                }
            };
            if let Some(sink) = runner.pipeline.by_name("rs").and_then(|e| e.downcast::<gst_app::AppSink>().ok()) {
                let rings = self.replay_rings.clone();
                sink.set_callbacks(
                    gst_app::AppSinkCallbacks::builder()
                        .new_sample(move |s| {
                            let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                            if let Some(buf) = sample.buffer() {
                                if let Ok(map) = buf.map_readable() {
                                    let f = crate::replay::Frame {
                                        at_ms: now_ms(),
                                        pts: buf.pts().map(|t| t.nseconds()).unwrap_or(0),
                                        duration: buf.duration().map(|t| t.nseconds()).unwrap_or(20_000_000),
                                        key: !buf.flags().contains(gst::BufferFlags::DELTA_UNIT),
                                        data: Bytes::copy_from_slice(map.as_slice()),
                                    };
                                    rings.lock().unwrap().entry(n).or_default().push(f, keep_ms);
                                }
                            }
                            Ok(gst::FlowSuccess::Ok)
                        })
                        .build(),
                );
            }
            self.replay_recs.lock().unwrap().insert(n, runner);
        }
    }

    /// Camera and stretch for a replay: the marks, or the last seconds.
    fn replay_range(&self, camera: Option<usize>, seconds: Option<f64>, speed: Option<f64>) -> Result<(usize, u64, u64, f64)> {
        let c = self.core.lock().unwrap();
        let r = &c.replay;
        let cam = camera.or_else(|| r.cameras.first().copied()).ok_or_else(|| anyhow!("no replay camera set"))?;
        if !r.cameras.contains(&cam) {
            bail!("input {cam} is not recorded for replay");
        }
        let now = now_ms();
        let (from, to) = match (seconds, r.mark_in) {
            (Some(s), _) => (now.saturating_sub((s.clamp(0.5, 600.0) * 1000.0) as u64), now),
            (None, Some(i)) => (i, r.mark_out.unwrap_or(now)),
            (None, None) => (now.saturating_sub(10_000), now),
        };
        Ok((cam, from, to, speed.unwrap_or(r.speed).clamp(0.1, 2.0)))
    }

    /// Starts the next queued replay on the replay input.
    fn replay_next(&self) -> Result<()> {
        let slot = {
            let mut c = self.core.lock().unwrap();
            let s = c.replay.slot.ok_or_else(|| anyhow!("choose the input that plays replays"))?;
            c.si(s)?;
            c.replay.playing = true;
            s
        };
        self.set_input(slot, Some("replay".into()), None)
    }

    /// Pushes a replay's frames into the replay input, stretched for slow motion.
    fn feed_replay(&self, r: &Runner, next: Option<(Vec<crate::replay::Frame>, f64)>) {
        let Some(src) = r.pipeline.by_name("rsrc").and_then(|e| e.downcast::<gst_app::AppSrc>().ok()) else { return };
        let Some((frames, speed)) = next else {
            let _ = src.end_of_stream();
            return;
        };
        std::thread::spawn(move || {
            for (f, (pts, dur)) in frames.iter().zip(crate::replay::restamp(&frames, speed)) {
                let mut buf = gst::Buffer::from_slice(f.data.clone());
                {
                    let b = buf.get_mut().unwrap();
                    b.set_pts(gst::ClockTime::from_nseconds(pts));
                    b.set_duration(gst::ClockTime::from_nseconds(dur.max(1)));
                    if !f.key {
                        b.set_flags(gst::BufferFlags::DELTA_UNIT);
                    }
                }
                if src.push_buffer(buf).is_err() {
                    return;
                }
            }
            let _ = src.end_of_stream();
        });
    }

    /// A replay reached its end: the next of a reel, or stand on the last frame.
    fn replay_ended(&self, slot: usize, epoch: u64) {
        {
            let c = self.core.lock().unwrap();
            if c.si(slot).ok().map(|i| c.slots[i].epoch) != Some(epoch) {
                return;
            }
        }
        if !self.replay_queue.lock().unwrap().is_empty() {
            let _ = self.replay_next();
        } else {
            self.core.lock().unwrap().replay.playing = false;
        }
        self.notify();
    }

    // ── aux buses ───────────────────────────────────────────────────────

    /// (Re)starts aux bus `index` on its current source.
    fn start_aux(&self, index: usize) {
        let src = {
            let c = self.core.lock().unwrap();
            let Some(a) = c.aux.get(index - 1) else { return };
            a.source.clone()
        };
        let still_uri = match &src {
            crate::buses::AuxSource::Still { name } => self
                .still_path(name)
                .and_then(|p| gst::glib::filename_to_uri(&p, None).ok())
                .map(|u| u.to_string()),
            _ => None,
        };
        let src = match (&src, &still_uri) {
            // A still that is gone: black rather than nothing.
            (crate::buses::AuxSource::Still { .. }, None) => crate::buses::AuxSource::Black,
            _ => src,
        };
        let launch = crate::buses::launch(index, &src, &self.format.caps(VIDEO_FORMAT), still_uri.as_deref());
        let old = self.aux_runners.lock().unwrap()[index - 1].take();
        if let Some(r) = old {
            r.stop();
        }
        match Runner::start(&launch, false, false, move |ev| {
            if let Event::Error(e) = ev {
                tracing::error!("aux {index}: {e}");
            }
        }) {
            Ok(r) => self.aux_runners.lock().unwrap()[index - 1] = Some(r),
            Err(e) => tracing::error!("aux {index}: {e:#}"),
        }
    }

    /// Outputs on a muted aux bus send silence.
    fn apply_aux_mute(&self) {
        let c = self.core.lock().unwrap();
        for o in &c.outputs {
            let muted = match &o.route {
                crate::buses::Route::Aux(i) => c.aux.get(i - 1).is_some_and(|a| a.muted),
                _ => false,
            };
            if let Some(v) = o.tap.as_ref().and_then(|t| t.by_name("tapvol")) {
                v.set_property("volume", if muted { 0.0f64 } else { 1.0 });
            }
        }
    }

    // ── stinger ─────────────────────────────────────────────────────────

    /// Loads the stinger clip and stands it on its first frame (or drops it).
    fn prepare_stinger(&self, st: Option<crate::state::Stinger>) -> Result<()> {
        if let Some(old) = self.stinger.lock().unwrap().take() {
            old.stop();
        }
        let Some(st) = st else { return Ok(()) };
        let spec = self.media_spec(&st.clip)?;
        let path = spec.strip_prefix("file:").ok_or_else(|| anyhow!("a stinger is a clip: clip:<name> or file:<path>"))?;
        let uri = gst::glib::filename_to_uri(path, None)?.to_string();
        // Video with its alpha into the stinger channel; its sound is not used.
        let launch = format!(
            "uridecodebin3 uri={} name=d d. ! videoconvert ! videoscale ! videorate ! {} ! queue ! intervideosink channel=stinger async=false",
            specs::q(&uri),
            self.format.caps("AYUV")
        );
        let pipeline = gst::parse::launch(&launch)?.downcast::<gst::Pipeline>().map_err(|_| anyhow!("not a pipeline"))?;
        let me = self.me.clone();
        // End of the stinger: hide it, back to the start for the next one.
        on_video_eos(&pipeline, "stinger", move || {
            if let Some(m) = me.upgrade() {
                m.stinger_done();
            }
        });
        let runner = Runner::start_media(
            pipeline,
            false,
            |ev| {
                if let Event::Error(e) = ev {
                    tracing::error!("stinger: {e}");
                }
            },
            || EosAction::Hold,
        )?;
        let _ = runner.pipeline.set_state(gst::State::Paused);
        let _ = runner.pipeline.state(gst::ClockTime::from_seconds(3));
        *self.stinger.lock().unwrap() = Some(runner);
        Ok(())
    }

    /// AUTO with a stinger: it plays over everything, the programme cuts
    /// underneath at the cut point.
    fn run_stinger(&self) -> Result<()> {
        let (pipeline, cut_ms, epoch) = {
            let mut c = self.core.lock().unwrap();
            if c.in_transition {
                return Ok(());
            }
            let Some(st) = c.transition.stinger.clone() else {
                drop(c);
                return self.cut();
            };
            let g = self.stinger.lock().unwrap();
            let Some(r) = g.as_ref() else {
                drop(g);
                drop(c);
                tracing::warn!("stinger not ready, cutting");
                return self.cut();
            };
            c.trans_epoch += 1;
            c.in_transition = true;
            (r.pipeline.clone(), st.cut_ms, c.trans_epoch)
        };
        self.set_pad(&self.gfx, GFX_STINGER, Pad::full(self.format.width, self.format.height), Z_STINGER);
        pipeline.set_state(gst::State::Playing)?;
        let me = self.me.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(cut_ms));
            let Some(m) = me.upgrade() else { return };
            {
                let c = m.core.lock().unwrap();
                if c.trans_epoch != epoch {
                    return;
                }
            }
            m.finish_transition(epoch);
        });
        self.notify();
        Ok(())
    }

    fn stinger_done(&self) {
        self.set_pad(&self.gfx, GFX_STINGER, Pad::HIDDEN, Z_STINGER);
        if let Some(r) = self.stinger.lock().unwrap().as_ref() {
            seek_media(&r.pipeline, 0, false);
        }
        self.notify();
    }

    // ── media player ────────────────────────────────────────────────────

    /// End of a clip or its out point: loop, next item, or stand still.
    fn player_end(&self, slot: usize, epoch: u64) -> EosAction {
        let mut c = self.core.lock().unwrap();
        let Ok(i) = c.si(slot) else { return EosAction::End };
        if c.slots[i].epoch != epoch {
            return EosAction::End;
        }
        let Some(p) = c.slots[i].info.player.clone() else { return EosAction::End };
        match player::at_end(&p) {
            player::End::Loop => EosAction::Seek(p.start_ms()),
            player::End::Next(n) => {
                let me = self.me.clone();
                std::thread::spawn(move || {
                    if let Some(m) = me.upgrade() {
                        let _ = m.start_item(slot, n, true);
                        m.notify();
                    }
                });
                EosAction::Hold
            }
            player::End::Hold => {
                if let Some(pl) = c.slots[i].info.player.as_mut() {
                    pl.playing = false;
                    pl.ended = true;
                }
                if let Some(r) = &c.slots[i].runner {
                    let _ = r.pipeline.set_state(gst::State::Paused);
                }
                if let Some(t) = p.end_cut_to.filter(|t| *t != slot && c.si(*t).is_ok()) {
                    if c.program == Some(slot) && !c.in_transition {
                        c.trans_epoch += 1;
                        c.preview = Some(slot);
                        c.program = Some(t);
                        self.apply_program(&c);
                        self.apply_preview(&c);
                        self.apply_audio(&c);
                    }
                }
                drop(c);
                self.notify();
                EosAction::Hold
            }
        }
    }

    /// Starts playlist item `index` on the input, playing or cued.
    fn start_item(&self, slot: usize, index: usize, play: bool) -> Result<()> {
        let (spec, old) = {
            let mut c = self.core.lock().unwrap();
            let i = c.si(slot)?;
            let s = &mut c.slots[i];
            let p = s.info.player.as_mut().ok_or_else(|| anyhow!("input {slot} has no player"))?;
            let spec = p.items.get(index).cloned().ok_or_else(|| anyhow!("no item {}", index + 1))?;
            p.index = index;
            p.playing = play;
            p.ended = false;
            p.position_ms = 0;
            p.duration_ms = None;
            s.epoch += 1;
            s.info.spec = Some(spec.clone());
            s.info.status = SlotStatus::Starting;
            s.info.error = None;
            (spec, s.runner.take())
        };
        if let Some(r) = old {
            r.stop();
        }
        self.start_input(slot, &spec, None);
        Ok(())
    }

    fn transport(&self, slot: usize, action: player::Action, position_ms: Option<u64>) -> Result<()> {
        use player::Action as A;
        let (pipeline, p) = {
            let c = self.core.lock().unwrap();
            let i = c.si(slot)?;
            let p = c.slots[i].info.player.clone().ok_or_else(|| anyhow!("input {slot} plays no clip"))?;
            (c.slots[i].runner.as_ref().map(|r| r.pipeline.clone()), p)
        };

        let set = |playing: bool, ended: bool| {
            let mut c = self.core.lock().unwrap();
            if let Ok(i) = c.si(slot) {
                if let Some(pl) = c.slots[i].info.player.as_mut() {
                    pl.playing = playing;
                    pl.ended = ended;
                }
            }
        };
        let action = match action {
            A::Item => bail!("item: use the transport command with an index"),
            A::Toggle if p.playing => A::Pause,
            A::Toggle => A::Play,
            a => a,
        };
        match action {
            A::Next | A::Prev => {
                let n = player::step(&p, action == A::Next).ok_or_else(|| anyhow!("no {} item", if action == A::Next { "next" } else { "previous" }))?;
                return self.start_item(slot, n, p.playing);
            }
            _ => {}
        }
        let pl = pipeline.ok_or_else(|| anyhow!("input {slot} is not running"))?;
        match action {
            A::Play => {
                if p.ended {
                    seek_media(&pl, p.start_ms(), true);
                } else {
                    pl.set_state(gst::State::Playing)?;
                }
                set(true, false);
            }
            A::Pause => {
                pl.set_state(gst::State::Paused)?;
                set(false, p.ended);
            }
            A::Cue => {
                seek_media(&pl, p.start_ms(), false);
                set(false, false);
            }
            A::Restart => {
                seek_media(&pl, p.start_ms(), true);
                set(true, false);
            }
            A::Seek => {
                let ms = position_ms.ok_or_else(|| anyhow!("seek needs positionMs"))?;
                seek_media(&pl, ms, p.playing);
                set(p.playing, false);
            }
            A::Toggle | A::Next | A::Prev | A::Item => unreachable!(),
        }
        Ok(())
    }

    /// Every 50 ms: clips that play when their input goes on air; four times
    /// a second: positions, and the out point.
    fn watch_players(&self) {
        let me = self.me.clone();
        std::thread::spawn(move || {
            let mut last_program: Option<usize> = None;
            let mut tick = 0u64;
            let mut last_look: Option<crate::triggers::Look> = None;
            let mut fired: BTreeMap<usize, Instant> = BTreeMap::new();
            loop {
                std::thread::sleep(Duration::from_millis(50));
                tick += 1;
                let Some(m) = me.upgrade() else { return };
                // Triggers: what changed since the last look.
                let (look, triggers) = {
                    let c = m.core.lock().unwrap();
                    let t = c.timer.state();
                    (
                        crate::triggers::Look {
                            program: c.program,
                            preview: c.preview,
                            ended: c.slots.iter().filter(|s| s.info.player.as_ref().is_some_and(|p| p.ended)).map(|s| s.info.slot).collect(),
                            overlays: c.overlays.iter().filter(|o| o.o.on_air).map(|o| o.o.index).collect(),
                            ftb: c.ftb,
                            timer_over: t.countdown_ms.is_some_and(|cd| t.elapsed_ms >= cd),
                        },
                        c.triggers.clone(),
                    )
                };
                if let Some(prev) = &last_look {
                    for e in crate::triggers::events(prev, &look) {
                        for n in crate::triggers::macros_for(&triggers, &e) {
                            // A trigger that sets off itself through its macro would spin: twice a second at most.
                            if fired.get(&n).is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
                                continue;
                            }
                            fired.insert(n, Instant::now());
                            match m.run_macro(n) {
                                Ok(()) => tracing::info!("trigger {:?} {:?}: macro {n}", e.kind, e.input),
                                Err(err) => tracing::warn!("trigger {:?}: macro {n}: {err:#}", e.kind),
                            }
                        }
                    }
                }
                last_look = Some(look);
                let program = m.core.lock().unwrap().program;
                if program != last_program {
                    let auto = |slot: Option<usize>| {
                        let c = m.core.lock().unwrap();
                        slot.and_then(|n| c.si(n).ok().and_then(|i| c.slots[i].info.player.as_ref().map(|p| (n, p.play_on_program))))
                    };
                    if let Some((n, true)) = auto(last_program) {
                        let _ = m.transport(n, player::Action::Cue, None);
                    }
                    if let Some((n, true)) = auto(program) {
                        let _ = m.transport(n, player::Action::Restart, None);
                    }
                    last_program = program;
                    m.notify();
                }
                if tick % 5 != 0 {
                    continue;
                }
                let running: Vec<(usize, u64, gst::Pipeline)> = {
                    let c = m.core.lock().unwrap();
                    c.slots
                        .iter()
                        .filter(|s| s.info.player.is_some())
                        .filter_map(|s| s.runner.as_ref().map(|r| (s.info.slot, s.epoch, r.pipeline.clone())))
                        .collect()
                };
                let mut any_playing = false;
                for (slot, epoch, pl) in running {
                    let pos = pl.query_position::<gst::ClockTime>().map(|t| t.mseconds());
                    let dur = pl.query_duration::<gst::ClockTime>().map(|t| t.mseconds());
                    let past_out = {
                        let mut c = m.core.lock().unwrap();
                        let Ok(i) = c.si(slot) else { continue };
                        let Some(p) = c.slots[i].info.player.as_mut() else { continue };
                        if let Some(v) = pos {
                            p.position_ms = v;
                        }
                        if dur.is_some() {
                            p.duration_ms = dur;
                        }
                        any_playing |= p.playing;
                        p.playing && pos.is_some_and(|v| p.past_out(v))
                    };
                    if past_out {
                        if let EosAction::Seek(ms) = m.player_end(slot, epoch) {
                            seek_media(&pl, ms, true);
                        }
                    }
                }
                if any_playing {
                    m.notify();
                }
            }
        });
    }

    // ── fail-safe, multiview timer ──────────────────────────────────────

    /// The programme source failed: put the fail-safe input on air at once.
    fn failsafe_take(&self, c: &mut Core, failed: usize) {
        let Some(fs) = c.failsafe else { return };
        if c.program != Some(failed) || fs == failed || c.si(fs).is_err() {
            return;
        }
        tracing::warn!("input {failed} failed on air: fail-safe to input {fs}");
        c.trans_epoch += 1;
        c.in_transition = false;
        c.tbar = if c.tbar_inverted { 1.0 } else { 0.0 };
        c.preview = Some(failed);
        c.program = Some(fs);
        self.apply_program(c);
        self.apply_preview(c);
        self.apply_audio(c);
    }

    /// Notes every frame an input pipeline hands to the mixer.
    fn watch_frames(&self, r: &Runner, slot: usize) {
        let channel = format!("in{slot}");
        let sink = r.pipeline.iterate_recurse().into_iter().flatten().find(|e| {
            e.factory().is_some_and(|f| f.name() == "intervideosink") && e.property::<String>("channel") == channel
        });
        let Some(pad) = sink.and_then(|e| e.static_pad("sink")) else { return };
        let last = self.last_frame.clone();
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            if let Ok(mut m) = last.try_lock() {
                m.insert(slot, Instant::now());
            }
            gst::PadProbeReturn::Ok
        });
    }

    /// Programme source without a picture for two seconds: fail-safe.
    fn check_stall(&self) {
        let mut c = self.core.lock().unwrap();
        let Some(p) = c.program else { return };
        let Ok(i) = c.si(p) else { return };
        if c.slots[i].info.spec.is_none() || c.failsafe.is_none() {
            return;
        }
        let stalled = self.last_frame.lock().unwrap().get(&p).is_some_and(|t| t.elapsed() > Duration::from_secs(2));
        if stalled {
            self.failsafe_take(&mut c, p);
            drop(c);
            self.notify();
        }
    }

    /// The timer line under the clock; empty while the timer is unused.
    fn show_timer(&self, _text: &str) {
        let st = self.core.lock().unwrap().timer.state();
        let text = if st.running || st.elapsed_ms > 0 || st.countdown_ms.is_some() { st.text } else { String::new() };
        if let Some(e) = self.main.by_name("mvtimer") {
            e.set_property("text", &text);
        }
    }
}

/// Calls `f` (on a thread of its own) whenever the picture of a pipeline ends:
/// end-of-stream reaching its inter video sink on `channel`.
fn on_video_eos(pipeline: &gst::Pipeline, channel: &str, f: impl Fn() + Send + Sync + 'static) {
    let sink = pipeline.iterate_recurse().into_iter().flatten().find(|e| {
        e.factory().is_some_and(|fa| fa.name() == "intervideosink") && e.property::<String>("channel") == channel
    });
    let Some(pad) = sink.and_then(|e| e.static_pad("sink")) else { return };
    let f = Arc::new(f);
    pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |_, info| {
        if let Some(gst::PadProbeData::Event(e)) = &info.data {
            if e.type_() == gst::EventType::Eos {
                let f = f.clone();
                std::thread::spawn(move || f());
            }
        }
        gst::PadProbeReturn::Ok
    });
}

/// Writes JSON next to the target and renames it into place.
fn write_json<T: Serialize>(path: &std::path::Path, value: &T) -> bool {
    let Ok(json) = serde_json::to_vec_pretty(value) else { return false };
    let tmp = path.with_extension("json.tmp");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&tmp, json).is_ok() && std::fs::rename(&tmp, path).is_ok()
}

/// Runs `step(eased_k, last)` every tick for `duration_ms`; stops early when
/// `step` returns false (cancelled by a newer move).
fn animate(duration_ms: u64, easing: Easing, step: impl Fn(f64, bool) -> bool + Send + 'static) {
    std::thread::spawn(move || {
        let start = Instant::now();
        let dur = duration_ms.max(1) as f64;
        loop {
            let p = if duration_ms == 0 { 1.0 } else { (start.elapsed().as_secs_f64() * 1000.0 / dur).min(1.0) };
            let last = p >= 1.0;
            if !step(if last { 1.0 } else { ease(easing, p) }, last) || last {
                return;
            }
            std::thread::sleep(TICK);
        }
    });
}

fn gfx_idx(l: usize) -> Result<usize> {
    if (1..=GFX_LAYERS).contains(&l) {
        Ok(l - 1)
    } else {
        bail!("graphics layer must be 1..{GFX_LAYERS}")
    }
}

/// Milliseconds since the engine started; the clock of video follows audio.
fn now_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn overlay_idx(i: usize) -> Result<usize> {
    if (1..=OVERLAYS).contains(&i) {
        Ok(i - 1)
    } else {
        bail!("overlay must be 1..{OVERLAYS}")
    }
}

/// Peak per channel from a `level` message (first two channels).
fn peaks(s: &gst::StructureRef) -> [f64; 2] {
    field2(s, "peak")
}

fn field2(s: &gst::StructureRef, field: &str) -> [f64; 2] {
    let mut out = [-90.0, -90.0];
    if let Ok(arr) = s.get::<gst::glib::ValueArray>(field) {
        for (i, v) in arr.iter().take(2).enumerate() {
            if let Ok(x) = v.get::<f64>() {
                out[i] = db(x);
            }
        }
        if arr.len() == 1 {
            out[1] = out[0];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiview_tiles_fill_the_lower_half() {
        let l = mv_layout(8);
        assert_eq!((l[0], l[3], l[4], l[7]), ((0, 360, 320, 180), (960, 360, 320, 180), (0, 540, 320, 180), (960, 540, 320, 180)));
        // More inputs: more columns, still inside the lower half.
        for n in [1, 9, 12, 20, 40, 100] {
            let l = mv_layout(n);
            assert_eq!(l.len(), n);
            assert!(l.iter().all(|&(x, y, w, h)| x + w <= MV_W && y + h <= MV_H && w > 0), "{n}");
        }
    }

    #[test]
    fn branches_name_their_ends() {
        let b = slot_branch(&Format::parse("1080p50").unwrap(), 3);
        for q in ["q_pgm_3", "q_ov1_3", "q_ov2_3", "q_tile_3", "q_pvw_3", "q_audio_3"] {
            assert!(b.contains(&format!("name={q}")), "{q}");
        }
        assert!(mic_branch(2).contains("name=q_mic_2"));
    }

}
