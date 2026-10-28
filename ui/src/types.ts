// Mirrors docs/api.md. Keep in sync with the engine.
import type { Easing } from './easing'

export type { EaseFamily, EaseDirection, Easing } from './easing'

export type TransitionKind = 'cut' | 'mix' | 'dip' | 'pushLeft' | 'pushRight' | 'slideLeft' | 'slideRight' | 'zoom' | 'wipe' | 'stinger'

export type WipePattern = 'right' | 'left' | 'down' | 'up' | 'barnDoor' | 'circle' | 'diamond' | 'box'
export interface Wipe {
  pattern: WipePattern
  softness: number
}
/** Alpha clip over everything; the programme cuts underneath at cutMs. */
export interface Stinger {
  clip: string
  cutMs: number
}
export type OverlayTransition = 'cut' | 'fade' | 'flyLeft' | 'flyRight' | 'flyTop' | 'flyBottom' | 'zoom'

export interface Format {
  width: number
  height: number
  fps: number
  name: string
}

export interface Slot {
  slot: number
  name: string
  spec: string | null
  status: 'empty' | 'starting' | 'running' | 'error'
  error: string | null
  audio: { volume: number; muted: boolean; afv: boolean; delayMs: number }
  player?: Player | null
}

/** Transport and playlist of a clip input. */
export interface Player {
  items: string[]
  index: number
  loopClip: boolean
  loopList: boolean
  inMs: number | null
  outMs: number | null
  playOnProgram: boolean
  endCutTo: number | null
  playing: boolean
  positionMs: number
  durationMs: number | null
  ended: boolean
}

export type TransportAction = 'play' | 'pause' | 'toggle' | 'cue' | 'restart' | 'next' | 'prev' | 'seek' | 'item'

export interface Rect {
  x: number
  y: number
  w: number
  h: number
}

export interface Overlay {
  index: number
  slot: number | null
  onAir: boolean
  rect: Rect
  transition: OverlayTransition
  durationMs: number
  keyer: Keyer
}

export type KeyMode = 'none' | 'chroma' | 'luma'

/** Chroma or luma key on an overlay (all values 0..1 except the colour). */
export interface Keyer {
  mode: KeyMode
  color: [number, number, number]
  tolerance: number
  softness: number
  spill: number
  clip: number
  gain: number
  invert: boolean
}

export interface MacroStep {
  delayMs: number
  command: Command
}

export interface Macro {
  number: number
  name: string
  steps: MacroStep[]
}

export interface MacroActivity {
  number: number
  step: number
}

export interface MediaFile {
  name: string
  path: string
  size: number
  modified: number
}

export interface TimerState {
  running: boolean
  elapsedMs: number
  countdownMs: number | null
  text: string
}

export type Take = 'cut' | 'auto' | 'none'

export type TriggerEvent = 'program' | 'programOff' | 'preview' | 'clipEnd' | 'overlayOn' | 'overlayOff' | 'fadeToBlack' | 'fadeUp' | 'timerZero'

/** Runs a macro when something happens; `input` = input or overlay number, null = any. */
export interface Trigger {
  event: TriggerEvent
  input: number | null
  macro: number
  enabled: boolean
}

export interface Output {
  id: string
  spec: string
  status: 'starting' | 'running' | 'error'
  error: string | null
}

export interface Capabilities {
  decklink: boolean
  ndi: boolean
  screen?: boolean
  whep?: boolean
  srt: boolean
  st2110: boolean
  encoders: string[]
}

export interface VideoDevice {
  id: string
  name: string
}

/** Pixel rectangle in the multiview picture. */
export interface Area {
  x: number
  y: number
  w: number
  h: number
}

/** Pixel layout of /mjpeg/multiview, for names and tally drawn on top. */
export interface MultiviewLayout {
  width: number
  height: number
  preview: Area
  program: Area
  /** One per input, in list order. */
  tiles: (Area & { slot: number })[]
}

export interface Forecast {
  /** How many more running inputs fit (machine below 80 % CPU); null = not known. */
  moreInputs: number | null
  moreMics: number | null
  /** Cost of one, % of ONE core. */
  perInput: number
  perMic: number
  /** measured: learned on this machine (also from earlier runs). */
  basis: 'measured' | 'estimate'
}

export interface Perf {
  /** Engine, % of the whole machine. */
  cpu: number
  /** All programs, %. */
  systemCpu: number
  cores: number
  memoryUsedMb: number
  memoryTotalMb: number
  processMemoryMb: number
  /** Programme frames actually produced per second. */
  outputFps: number
  nominalFps: number
  /** Output below 95 % of nominal for 2 s. */
  overloaded: boolean
  runningInputs: number
  runningMics: number
  forecast: Forecast
}

export type PickKind = 'video' | 'image' | 'folder' | 'sdp' | 'save'

export interface AudioDevice {
  id: string
  name: string
  channels: number
}

export interface Mic {
  mic: number
  name: string
  device: string | null
  channel: number
  stereo?: boolean
  status: 'empty' | 'starting' | 'running' | 'error'
  error: string | null
  volume: number
  muted: boolean
  inProgram: boolean
  /** Lip-sync delay 0..500 ms. */
  delayMs: number
  strip: Strip
}

/** Mic channel strip: denoise → high-pass → gate → compressor → makeup. */
export interface Strip {
  /** High-pass corner 20..400 Hz, 0 = off. */
  hpfHz: number
  gate: boolean
  gateThresholdDb: number
  gateRangeDb: number
  comp: boolean
  compThresholdDb: number
  compRatio: number
  compAttackMs: number
  compReleaseMs: number
  makeupDb: number
  /** RNNoise; switching it restarts the mic briefly. */
  denoise: boolean
}

export interface Osc {
  /** Receive address ("127.0.0.1:4210"), null = off. */
  listen: string | null
  /** Feedback targets, "host:port". */
  targets: string[]
}

export interface VfaRule {
  /** "slot:N" or "mic:N" */
  source: string
  camera: number
}

export type VfaTransition = 'cut' | 'auto'

export interface VfaSettings {
  thresholdDb: number
  dominanceDb: number
  attackMs: number
  minShotMs: number
  silenceMs: number
  maxShotMs: number
  wideBreakMs: number
}

export interface Vfa extends VfaSettings {
  enabled: boolean
  rules: VfaRule[]
  wideSlot: number | null
  transition: VfaTransition
  /** Current speaker source, "wide", or null. */
  speaking: string | null
}

/** JSON schema as found in an OGraf manifest (GDD flavoured). Loosely typed on purpose. */
export type JsonSchema = Record<string, unknown>

export interface GraphicAction {
  id: string
  name: string
  description?: string
  schema?: JsonSchema
}

export interface GraphicInfo {
  id: string
  name: string
  description: string
  path: string
  schema: JsonSchema | null
  stepCount: number
  customActions: GraphicAction[]
}

export type GraphicsStatus = 'empty' | 'loading' | 'ready' | 'playing' | 'stopped' | 'error'

export interface GraphicsLayer {
  layer: number
  graphicId: string | null
  data: Record<string, unknown>
  status: GraphicsStatus
  step: number
  error: string | null
}

export interface Graphics {
  rendererConnected: boolean
  library: GraphicInfo[]
  layers: GraphicsLayer[]
}

export interface State {
  version: string
  format: Format
  slots: Slot[]
  program: number | null
  preview: number | null
  transition: { kind: TransitionKind; durationMs: number; easing: Easing; wipe: Wipe; stinger: Stinger | null }
  inTransition: boolean
  tbar: number
  tbarInverted?: boolean
  ftb: boolean
  overlays: Overlay[]
  outputs: Output[]
  master: { volume: number; muted: boolean }
  capabilities: Capabilities
  audioDevices: AudioDevice[]
  /** Audio outputs, for the `audio:<id>` output spec. */
  audioOutputs: AudioDevice[]
  /** Cameras and capture cards, for `device:`. */
  videoDevices: VideoDevice[]
  mics: Mic[]
  vfa: Vfa
  graphics: Graphics
  osc: Osc
  multiview: MultiviewLayout
  snapshots: { number: number; name: string }[]
  macros: Macro[]
  recording: MacroActivity | null
  runningMacro: MacroActivity | null
  shows: string[]
  stills: MediaFile[]
  clips: MediaFile[]
  media: { stills: string; clips: string; shows: string }
  timer: TimerState
  failsafe: number | null
  tallyTargets: string[]
  displays: string[]
  triggers: Trigger[]
  aux: AuxBus[]
  replay: Replay
}

export interface Replay {
  cameras: number[]
  bufferS: number
  slot: number | null
  markIn: number | null
  markOut: number | null
  speed: number
  clips: { camera: number; fromMs: number; toMs: number }[]
  playing: boolean
  /** Seconds in each camera's ring. */
  bufferedS: [number, number][]
  /** Engine clock, the marks are on it. */
  nowMs: number
}

export type AuxSource = { kind: 'program' } | { kind: 'clean' } | { kind: 'input'; slot: number } | { kind: 'still'; name: string } | { kind: 'black' }

/** A picture of its own that outputs can send instead of the programme (#src=aux1). */
export interface AuxBus {
  index: number
  source: AuxSource
  muted: boolean
  /** Blanked: what it goes back to. */
  resume: [AuxSource, boolean] | null
}

export interface Levels {
  slots: Record<number, [number, number]>
  master: [number, number]
  /** Peak dBFS per mic (mono). */
  mics: Record<number, number>
  /** Pre-fader RMS dBFS per VFA source ("slot:3", "mic:2"). */
  speech: Record<string, number>
}

export type Command =
  | { cmd: 'addInput'; spec?: string; name?: string }
  | { cmd: 'removeInput'; slot: number }
  | { cmd: 'addMic'; name?: string }
  | { cmd: 'removeMic'; mic: number }
  | { cmd: 'setInput'; slot: number; spec: string; name?: string }
  | { cmd: 'clearInput'; slot: number }
  | { cmd: 'renameInput'; slot: number; name: string }
  | { cmd: 'preview'; slot: number }
  | { cmd: 'program'; slot: number }
  | { cmd: 'cut' }
  | { cmd: 'auto' }
  | { cmd: 'setTransition'; kind?: TransitionKind; durationMs?: number; easing?: Easing; wipe?: Wipe; stinger?: Stinger | null }
  | { cmd: 'tbar'; value: number }
  | { cmd: 'ftb' }
  | { cmd: 'overlay'; index: number; slot?: number | null; rect?: Rect; transition?: OverlayTransition; durationMs?: number; keyer?: Keyer }
  | { cmd: 'overlayOn'; index: number; on: boolean }
  | { cmd: 'audio'; slot: number; volume?: number; muted?: boolean; afv?: boolean; delayMs?: number }
  | { cmd: 'master'; volume?: number; muted?: boolean }
  | { cmd: 'addOutput'; spec: string }
  | { cmd: 'removeOutput'; id: string }
  | { cmd: 'setMic'; mic: number; device: string; channel: number; name?: string; stereo?: boolean }
  | { cmd: 'clearMic'; mic: number }
  | { cmd: 'renameMic'; mic: number; name: string }
  | { cmd: 'micAudio'; mic: number; volume?: number; muted?: boolean; inProgram?: boolean; delayMs?: number }
  | { cmd: 'micStrip'; mic: number; strip: Partial<Strip> }
  | { cmd: 'refreshDevices' }
  | ({ cmd: 'setVfa'; enabled?: boolean; rules?: VfaRule[]; wideSlot?: number | null; transition?: VfaTransition } & Partial<VfaSettings>)
  | { cmd: 'gfxLoad'; layer: number; graphicId: string; data?: Record<string, unknown> }
  | { cmd: 'gfxPlay'; layer: number; delta?: number; goto?: number; skipAnimation?: boolean }
  | { cmd: 'gfxStop'; layer: number; skipAnimation?: boolean }
  | { cmd: 'gfxUpdate'; layer: number; data: Record<string, unknown> }
  | { cmd: 'gfxCustom'; layer: number; id: string; payload?: Record<string, unknown> }
  | { cmd: 'gfxClear'; layer: number }
  | { cmd: 'gfxRescan' }
  | { cmd: 'setOscTargets'; targets: string[] }
  | { cmd: 'saveSnapshot'; number: number; name?: string }
  | { cmd: 'recallSnapshot'; number: number; take?: Take }
  | { cmd: 'deleteSnapshot'; number: number }
  | { cmd: 'recordMacro'; number: number; name?: string }
  | { cmd: 'stopRecording' }
  | { cmd: 'setMacro'; number: number; name: string; steps: MacroStep[] }
  | { cmd: 'runMacro'; number: number }
  | { cmd: 'stopMacro' }
  | { cmd: 'deleteMacro'; number: number }
  | { cmd: 'saveShow'; name: string }
  | { cmd: 'loadShow'; name: string }
  | { cmd: 'deleteShow'; name: string }
  | { cmd: 'captureStill'; source: number | 'program' | 'preview'; name?: string }
  | { cmd: 'deleteStill'; name: string }
  | { cmd: 'pickKeyColor'; index: number; x: number; y: number }
  | { cmd: 'timer'; action?: 'start' | 'stop' | 'reset' | 'toggle'; countdownMs?: number | null }
  | { cmd: 'setFailsafe'; slot: number | null }
  | { cmd: 'setTally'; targets: string[] }
  | { cmd: 'setTriggers'; triggers: Trigger[] }
  | { cmd: 'setAux'; index: number; source?: AuxSource; muted?: boolean }
  | { cmd: 'setReplay'; cameras?: number[]; bufferS?: number; slot?: number | null; speed?: number }
  | { cmd: 'replayMark'; point: 'in' | 'out' | 'clear' }
  | { cmd: 'replayPlay'; camera?: number; speed?: number; seconds?: number }
  | { cmd: 'replayStop' }
  | { cmd: 'replayAddClip'; camera?: number; seconds?: number }
  | { cmd: 'replayClearClips' }
  | { cmd: 'replayReel'; speed?: number }
  | { cmd: 'auxBlank'; index: number; on: boolean; still?: string }
  | { cmd: 'transport'; slot: number; action: TransportAction; positionMs?: number; index?: number }
  | {
      cmd: 'setPlayer'
      slot: number
      items?: string[]
      loopClip?: boolean
      loopList?: boolean
      inMs?: number | null
      outMs?: number | null
      playOnProgram?: boolean
      endCutTo?: number | null
    }

export type ServerMessage =
  | { type: 'state'; state: State }
  | { type: 'levels'; levels: Levels }
  | { type: 'perf'; perf: Perf }
  | { type: 'error'; message: string }

export const TRANSITION_KINDS: TransitionKind[] = ['cut', 'mix', 'dip', 'pushLeft', 'pushRight', 'slideLeft', 'slideRight', 'zoom', 'wipe', 'stinger']
export const WIPE_PATTERNS: WipePattern[] = ['right', 'left', 'down', 'up', 'barnDoor', 'circle', 'diamond', 'box']
export const OVERLAY_TRANSITIONS: OverlayTransition[] = ['cut', 'fade', 'flyLeft', 'flyRight', 'flyTop', 'flyBottom', 'zoom']
