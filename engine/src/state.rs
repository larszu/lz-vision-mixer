//! State and commands as they travel over the API (see docs/api.md).

use crate::easing::Easing;
use crate::format::Format;
use crate::vfa::{VfaConfig, VfaRule, VfaTransition};
use serde::{Deserialize, Serialize};

pub const OVERLAYS: usize = 2;
pub const GFX_LAYERS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlotStatus {
    Empty,
    Starting,
    Running,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotAudio {
    pub volume: f64,
    pub muted: bool,
    pub afv: bool,
    /// Lip-sync delay, 0..=500 ms.
    #[serde(default)]
    pub delay_ms: u32,
}

impl Default for SlotAudio {
    fn default() -> Self {
        SlotAudio { volume: 1.0, muted: false, afv: true, delay_ms: 0 }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Slot {
    pub slot: usize,
    pub name: String,
    pub spec: Option<String>,
    pub status: SlotStatus,
    pub error: Option<String>,
    pub audio: SlotAudio,
    /// Transport and playlist of a clip input.
    pub player: Option<crate::player::Player>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionKind {
    Cut,
    Mix,
    Dip,
    PushLeft,
    PushRight,
    SlideLeft,
    SlideRight,
    Zoom,
    /// Shaped wipe, see `Transition.wipe`.
    Wipe,
    /// Alpha video over everything; cuts underneath at its cut point.
    Stinger,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration_ms: u64,
    pub easing: Easing,
    #[serde(default)]
    pub wipe: crate::wipe::Wipe,
    #[serde(default)]
    pub stinger: Option<Stinger>,
}

impl Default for Transition {
    fn default() -> Self {
        Transition { kind: TransitionKind::Mix, duration_ms: 1000, easing: Easing::default(), wipe: Default::default(), stinger: None }
    }
}

/// Stinger transition: a clip with alpha (`clip:<name>` or `file:<path>`);
/// the programme cuts underneath at `cut_ms`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stinger {
    pub clip: String,
    pub cut_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const FULL: Rect = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OverlayTransition {
    Cut,
    Fade,
    FlyLeft,
    FlyRight,
    FlyTop,
    FlyBottom,
    Zoom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overlay {
    pub index: usize,
    pub slot: Option<usize>,
    pub on_air: bool,
    pub rect: Rect,
    pub transition: OverlayTransition,
    pub duration_ms: u64,
    /// Chroma or luma key on this overlay's source.
    #[serde(default)]
    pub keyer: crate::keyer::Keyer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputStatus {
    Starting,
    Running,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub struct Output {
    pub id: String,
    pub spec: String,
    pub status: OutputStatus,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Master {
    pub volume: f64,
    pub muted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Capabilities {
    pub decklink: bool,
    pub ndi: bool,
    pub screen: bool,
    pub whep: bool,
    pub srt: bool,
    pub st2110: bool,
    pub encoders: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub version: String,
    pub format: Format,
    pub slots: Vec<Slot>,
    pub program: Option<usize>,
    pub preview: Option<usize>,
    pub transition: Transition,
    pub in_transition: bool,
    pub tbar: f64,
    /// The lever rests at the bottom (1) and the next transition runs upwards.
    pub tbar_inverted: bool,
    pub ftb: bool,
    pub overlays: Vec<Overlay>,
    pub outputs: Vec<Output>,
    pub master: Master,
    pub capabilities: Capabilities,
    pub audio_devices: Vec<AudioDevice>,
    pub audio_outputs: Vec<AudioDevice>,
    pub video_devices: Vec<VideoDevice>,
    pub mics: Vec<Mic>,
    pub vfa: VfaState,
    pub graphics: Graphics,
    pub osc: OscState,
    pub multiview: MultiviewLayout,
    pub snapshots: Vec<SnapshotInfo>,
    pub macros: Vec<crate::production::Macro>,
    /// Macro being recorded, with the number of steps so far.
    pub recording: Option<crate::production::MacroActivity>,
    /// Macro running now, with its current step.
    pub running_macro: Option<crate::production::MacroActivity>,
    pub shows: Vec<String>,
    pub stills: Vec<crate::production::MediaFile>,
    pub clips: Vec<crate::production::MediaFile>,
    pub media: MediaFolders,
    pub timer: crate::production::TimerState,
    /// Input that goes on air by itself when the programme source fails.
    pub failsafe: Option<usize>,
    /// TSL UMD targets for tally and labels.
    pub tally_targets: Vec<String>,
    /// Screen outputs by name: /display/<name> shows them full screen.
    pub displays: Vec<String>,
    pub triggers: Vec<crate::triggers::Trigger>,
    pub aux: Vec<crate::buses::AuxBus>,
    pub replay: crate::replay::ReplayState,
}

#[derive(Debug, Clone, Serialize)]
pub struct SnapshotInfo {
    pub number: usize,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MediaFolders {
    pub stills: String,
    pub clips: String,
    pub shows: String,
}

/// Where a still is captured from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", untagged)]
pub enum StillSource {
    Slot(usize),
    Named(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplayPoint {
    In,
    Out,
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimerAction {
    Start,
    Stop,
    Reset,
    Toggle,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Tile {
    pub slot: usize,
    #[serde(flatten)]
    pub area: Area,
}

/// Where things sit in the multiview picture (pixels of width × height).
#[derive(Debug, Clone, Serialize)]
pub struct MultiviewLayout {
    pub width: i32,
    pub height: i32,
    pub preview: Area,
    pub program: Area,
    pub tiles: Vec<Tile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OscState {
    /// Address the engine receives OSC on, or null when off.
    pub listen: Option<String>,
    /// "host:port" targets that get tally and status feedback.
    pub targets: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoDevice {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub channels: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mic {
    pub mic: usize,
    pub name: String,
    pub device: Option<String>,
    pub channel: u32,
    /// Channel and channel + 1 as a stereo pair (line inputs, music).
    #[serde(default)]
    pub stereo: bool,
    #[serde(skip_deserializing, default = "empty_status")]
    pub status: SlotStatus,
    #[serde(skip_deserializing)]
    pub error: Option<String>,
    pub volume: f64,
    pub muted: bool,
    pub in_program: bool,
    #[serde(default)]
    pub delay_ms: u32,
    #[serde(default)]
    pub strip: crate::dsp::StripParams,
}

fn empty_status() -> SlotStatus {
    SlotStatus::Empty
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VfaState {
    #[serde(flatten)]
    pub config: VfaConfig,
    pub speaking: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAction {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphicInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub schema: Option<serde_json::Value>,
    #[serde(default = "one")]
    pub step_count: i64,
    #[serde(default)]
    pub custom_actions: Vec<CustomAction>,
}

fn one() -> i64 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GfxStatus {
    Empty,
    Loading,
    Ready,
    Playing,
    Stopped,
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphicsLayer {
    pub layer: usize,
    pub graphic_id: Option<String>,
    pub data: serde_json::Value,
    pub status: GfxStatus,
    pub step: i64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Graphics {
    pub renderer_connected: bool,
    pub library: Vec<GraphicInfo>,
    pub layers: Vec<GraphicsLayer>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Levels {
    pub slots: std::collections::BTreeMap<usize, [f64; 2]>,
    pub master: [f64; 2],
    pub mics: std::collections::BTreeMap<usize, f64>,
    /// Pre-fader RMS per video-follows-audio source ("slot:3", "mic:2").
    pub speech: std::collections::BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase")]
pub enum Command {
    AddInput { spec: Option<String>, name: Option<String> },
    RemoveInput { slot: usize },
    AddMic { name: Option<String> },
    RemoveMic { mic: usize },
    SetInput { slot: usize, spec: String, name: Option<String> },
    ClearInput { slot: usize },
    RenameInput { slot: usize, name: String },
    Preview { slot: usize },
    Program { slot: usize },
    Cut,
    Auto,
    #[serde(rename_all = "camelCase")]
    SetTransition {
        kind: Option<TransitionKind>,
        duration_ms: Option<u64>,
        easing: Option<Easing>,
        wipe: Option<crate::wipe::Wipe>,
        #[serde(default, deserialize_with = "double_option_stinger", skip_serializing_if = "Option::is_none")]
        stinger: Option<Option<Stinger>>,
    },
    Tbar { value: f64 },
    Ftb,
    #[serde(rename_all = "camelCase")]
    Overlay {
        index: usize,
        #[serde(default, deserialize_with = "double_option", skip_serializing_if = "Option::is_none")]
        slot: Option<Option<usize>>,
        rect: Option<Rect>,
        transition: Option<OverlayTransition>,
        duration_ms: Option<u64>,
        keyer: Option<crate::keyer::Keyer>,
    },
    OverlayOn { index: usize, on: bool },
    #[serde(rename_all = "camelCase")]
    Audio { slot: usize, volume: Option<f64>, muted: Option<bool>, afv: Option<bool>, delay_ms: Option<u32> },
    Master { volume: Option<f64>, muted: Option<bool> },
    AddOutput { spec: String },
    RemoveOutput { id: String },
    SetMic { mic: usize, device: String, channel: u32, name: Option<String>, stereo: Option<bool> },
    ClearMic { mic: usize },
    RenameMic { mic: usize, name: String },
    #[serde(rename_all = "camelCase")]
    MicAudio { mic: usize, volume: Option<f64>, muted: Option<bool>, in_program: Option<bool>, delay_ms: Option<u32> },
    /// Partial strip settings; missing fields stay as they are.
    MicStrip { mic: usize, strip: serde_json::Value },
    RefreshDevices,
    #[serde(rename_all = "camelCase")]
    SetVfa {
        enabled: Option<bool>,
        rules: Option<Vec<VfaRule>>,
        #[serde(default, deserialize_with = "double_option", skip_serializing_if = "Option::is_none")]
        wide_slot: Option<Option<usize>>,
        threshold_db: Option<f64>,
        dominance_db: Option<f64>,
        attack_ms: Option<u64>,
        min_shot_ms: Option<u64>,
        silence_ms: Option<u64>,
        max_shot_ms: Option<u64>,
        wide_break_ms: Option<u64>,
        transition: Option<VfaTransition>,
    },
    #[serde(rename_all = "camelCase")]
    GfxLoad { layer: usize, graphic_id: String, data: Option<serde_json::Value> },
    #[serde(rename_all = "camelCase")]
    GfxPlay { layer: usize, delta: Option<i64>, goto: Option<i64>, skip_animation: Option<bool> },
    #[serde(rename_all = "camelCase")]
    GfxStop { layer: usize, skip_animation: Option<bool> },
    GfxUpdate { layer: usize, data: serde_json::Value },
    GfxCustom { layer: usize, id: String, payload: Option<serde_json::Value> },
    GfxClear { layer: usize },
    GfxRescan,
    SetOscTargets { targets: Vec<String> },
    /// Stores the current state as snapshot `number` (replaces it).
    SaveSnapshot { number: usize, name: Option<String> },
    /// Brings back snapshot `number`; `take` says how its programme goes on air.
    RecallSnapshot { number: usize, take: Option<crate::production::Take> },
    DeleteSnapshot { number: usize },
    /// Starts recording macro `number`: every following command becomes a step.
    RecordMacro { number: usize, name: Option<String> },
    StopRecording,
    /// Writes a macro (edited steps) in full.
    SetMacro { number: usize, name: String, steps: Vec<crate::production::MacroStep> },
    RunMacro { number: usize },
    StopMacro,
    DeleteMacro { number: usize },
    /// Saves everything (inputs, mics, snapshots, macros …) as a show file.
    SaveShow { name: String },
    LoadShow { name: String },
    DeleteShow { name: String },
    /// One frame of an input ("slot": 3), "program" or "preview" into the stills store.
    CaptureStill { source: StillSource, name: Option<String> },
    DeleteStill { name: String },
    /// Takes the key colour of overlay `index` from its source at (x, y), each 0..1.
    PickKeyColor { index: usize, x: f64, y: f64 },
    #[serde(rename_all = "camelCase")]
    Timer {
        action: Option<TimerAction>,
        /// Count down from this many milliseconds; null counts up.
        #[serde(default, deserialize_with = "double_option_u64", skip_serializing_if = "Option::is_none")]
        countdown_ms: Option<Option<u64>>,
    },
    SetFailsafe {
        #[serde(default, deserialize_with = "double_option", skip_serializing_if = "Option::is_none")]
        slot: Option<Option<usize>>,
    },
    SetTally { targets: Vec<String> },
    SetTriggers { triggers: Vec<crate::triggers::Trigger> },
    SetAux { index: usize, source: Option<crate::buses::AuxSource>, muted: Option<bool> },
    /// Replay: which inputs are recorded, how many seconds, which input plays replays.
    #[serde(rename_all = "camelCase")]
    SetReplay {
        cameras: Option<Vec<usize>>,
        buffer_s: Option<u64>,
        #[serde(default, deserialize_with = "double_option", skip_serializing_if = "Option::is_none")]
        slot: Option<Option<usize>>,
        speed: Option<f64>,
    },
    /// Mark in or out at this moment, or clear the marks.
    ReplayMark { point: ReplayPoint },
    /// Play a replay: between the marks, or the last `seconds`; camera = first by default.
    ReplayPlay { camera: Option<usize>, speed: Option<f64>, seconds: Option<f64> },
    ReplayStop,
    /// Remember the marked stretch (or the last `seconds`) for the highlight reel.
    ReplayAddClip { camera: Option<usize>, seconds: Option<f64> },
    ReplayClearClips,
    /// Play every remembered stretch, one after the other.
    ReplayReel { speed: Option<f64> },
    /// Stream blanker: the aux bus shows a pause still (or black) and goes silent; off brings it back.
    AuxBlank { index: usize, on: bool, still: Option<String> },
    #[serde(rename_all = "camelCase")]
    Transport { slot: usize, action: crate::player::Action, position_ms: Option<u64>, index: Option<usize> },
    /// Player settings; `items` replaces the playlist and cues its first clip.
    #[serde(rename_all = "camelCase")]
    SetPlayer {
        slot: usize,
        items: Option<Vec<String>>,
        loop_clip: Option<bool>,
        loop_list: Option<bool>,
        #[serde(default, deserialize_with = "double_option_u64", skip_serializing_if = "Option::is_none")]
        in_ms: Option<Option<u64>>,
        #[serde(default, deserialize_with = "double_option_u64", skip_serializing_if = "Option::is_none")]
        out_ms: Option<Option<u64>>,
        play_on_program: Option<bool>,
        #[serde(default, deserialize_with = "double_option", skip_serializing_if = "Option::is_none")]
        end_cut_to: Option<Option<usize>>,
    },
}

fn double_option_stinger<'de, D>(d: D) -> Result<Option<Option<Stinger>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::deserialize(d)?))
}

fn double_option_u64<'de, D>(d: D) -> Result<Option<Option<u64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::deserialize(d)?))
}

/// Tells "slot": null (clear) apart from a missing "slot" (leave as is).
fn double_option<'de, D>(d: D) -> Result<Option<Option<usize>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::deserialize(d)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_parse_from_api_json() {
        let c: Command = serde_json::from_str(r#"{"cmd":"setInput","slot":2,"spec":"test:bars"}"#).unwrap();
        assert!(matches!(c, Command::SetInput { slot: 2, .. }));
        let c: Command =
            serde_json::from_str(r#"{"cmd":"setTransition","kind":"pushLeft","durationMs":500}"#).unwrap();
        assert!(matches!(
            c,
            Command::SetTransition { kind: Some(TransitionKind::PushLeft), duration_ms: Some(500), .. }
        ));
        let c: Command = serde_json::from_str(r#"{"cmd":"overlay","index":1,"slot":null}"#).unwrap();
        assert!(matches!(c, Command::Overlay { slot: Some(None), .. }));
        let c: Command = serde_json::from_str(r#"{"cmd":"overlay","index":1}"#).unwrap();
        assert!(matches!(c, Command::Overlay { slot: None, .. }));
        let c: Command = serde_json::from_str(r#"{"cmd":"captureStill","source":"program"}"#).unwrap();
        assert!(matches!(c, Command::CaptureStill { source: StillSource::Named(_), .. }));
        let c: Command = serde_json::from_str(r#"{"cmd":"captureStill","source":3}"#).unwrap();
        assert!(matches!(c, Command::CaptureStill { source: StillSource::Slot(3), .. }));
        let c: Command = serde_json::from_str(r#"{"cmd":"timer","countdownMs":null}"#).unwrap();
        assert!(matches!(c, Command::Timer { countdown_ms: Some(None), .. }));
    }

    #[test]
    fn recorded_commands_keep_their_meaning() {
        // A recorded command goes out as JSON and back in when the macro runs.
        for json in [
            r#"{"cmd":"overlay","index":1}"#,
            r#"{"cmd":"overlay","index":1,"slot":null}"#,
            r#"{"cmd":"overlay","index":2,"slot":3}"#,
            r#"{"cmd":"setFailsafe","slot":null}"#,
            r#"{"cmd":"preview","slot":2}"#,
        ] {
            let c: Command = serde_json::from_str(json).unwrap();
            let back: Command = serde_json::from_value(serde_json::to_value(&c).unwrap()).unwrap();
            assert_eq!(back, c, "{json}");
        }
    }
}
