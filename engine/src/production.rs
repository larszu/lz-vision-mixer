//! What a production keeps besides the live picture: snapshots of the mixer
//! state, macros (recorded command sequences), the stopwatch on the
//! multiview, and the media folders for stills, clips and shows.

use crate::state::{Command, Master, Overlay, SlotAudio, Transition};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// A recalled mixer state, by number like the memories of a hardware panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub number: usize,
    pub name: String,
    pub program: Option<usize>,
    pub preview: Option<usize>,
    pub transition: Transition,
    pub overlays: Vec<Overlay>,
    #[serde(default)]
    pub graphics: Vec<SnapGraphic>,
    /// Audio per input, by input number.
    #[serde(default)]
    pub audio: Vec<(usize, SlotAudio)>,
    /// Fader, mute and "in programme" per mic.
    #[serde(default)]
    pub mics: Vec<SnapMic>,
    pub master: Master,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapGraphic {
    pub layer: usize,
    pub graphic_id: Option<String>,
    pub data: serde_json::Value,
    pub playing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapMic {
    pub mic: usize,
    pub volume: f64,
    pub muted: bool,
    pub in_program: bool,
}

/// How a snapshot's programme source goes on air.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Take {
    /// Hard cut.
    #[default]
    Cut,
    /// With the snapshot's transition.
    Auto,
    /// Only prepare: the source goes to preview.
    None,
}

/// One step of a macro: a command, run `delay_ms` after the step before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroStep {
    #[serde(default)]
    pub delay_ms: u64,
    pub command: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Macro {
    pub number: usize,
    pub name: String,
    pub steps: Vec<MacroStep>,
}

pub const MAX_STEP_DELAY_MS: u64 = 600_000;

impl Macro {
    /// Every step must be a command the engine understands.
    pub fn check(&self) -> anyhow::Result<()> {
        for (i, s) in self.steps.iter().enumerate() {
            serde_json::from_value::<Command>(s.command.clone())
                .map_err(|e| anyhow::anyhow!("step {}: {e}", i + 1))?;
            if s.delay_ms > MAX_STEP_DELAY_MS {
                anyhow::bail!("step {}: delay longer than 10 minutes", i + 1);
            }
        }
        Ok(())
    }
}

/// Commands that go into a macro being recorded. Lever moves, the macro and
/// show controls themselves, and housekeeping stay out.
pub fn recordable(c: &Command) -> bool {
    !matches!(
        c,
        Command::Tbar { .. }
            | Command::RecordMacro { .. }
            | Command::StopRecording
            | Command::SetMacro { .. }
            | Command::DeleteMacro { .. }
            | Command::StopMacro
            | Command::SaveSnapshot { .. }
            | Command::DeleteSnapshot { .. }
            | Command::SaveShow { .. }
            | Command::LoadShow { .. }
            | Command::DeleteShow { .. }
            | Command::RefreshDevices
            | Command::GfxRescan
            | Command::DeleteStill { .. }
            | Command::AddInput { .. }
            | Command::RemoveInput { .. }
            | Command::AddMic { .. }
            | Command::RemoveMic { .. }
            | Command::SetOscTargets { .. }
            | Command::SetTally { .. }
            | Command::SetTriggers { .. }
            | Command::SetReplay { .. }
    )
}

/// Live state of a recording or a running macro.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MacroActivity {
    pub number: usize,
    /// Steps recorded so far, or the step running now (1-based).
    pub step: usize,
}

/// Stopwatch / countdown on the multiview.
#[derive(Debug, Clone, Default)]
pub struct Timer {
    started: Option<Instant>,
    banked_ms: u64,
    pub countdown_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TimerState {
    pub running: bool,
    pub elapsed_ms: u64,
    pub countdown_ms: Option<u64>,
    /// What the multiview shows.
    pub text: String,
}

impl Timer {
    pub fn start(&mut self) {
        if self.started.is_none() {
            self.started = Some(Instant::now());
        }
    }
    pub fn stop(&mut self) {
        if let Some(s) = self.started.take() {
            self.banked_ms += s.elapsed().as_millis() as u64;
        }
    }
    pub fn reset(&mut self) {
        self.banked_ms = 0;
        if self.started.is_some() {
            self.started = Some(Instant::now());
        }
    }
    pub fn elapsed_ms(&self) -> u64 {
        self.banked_ms + self.started.map(|s| s.elapsed().as_millis() as u64).unwrap_or(0)
    }
    pub fn state(&self) -> TimerState {
        let e = self.elapsed_ms();
        TimerState {
            running: self.started.is_some(),
            elapsed_ms: e,
            countdown_ms: self.countdown_ms,
            text: timer_text(e, self.countdown_ms),
        }
    }
}

/// "00:12:41" counting up, "-00:01:20" counting down, "+00:00:05" past zero.
pub fn timer_text(elapsed_ms: u64, countdown_ms: Option<u64>) -> String {
    let hms = |ms: u64| {
        let s = ms / 1000;
        format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    };
    match countdown_ms {
        None => hms(elapsed_ms),
        // Rounded up while counting down: "-00:00:01" until the last second is gone.
        Some(c) if elapsed_ms < c => format!("-{}", hms(c - elapsed_ms + 999)),
        Some(c) => format!("+{}", hms(elapsed_ms - c)),
    }
}

/// A file in one of the media folders.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaFile {
    pub name: String,
    pub path: String,
    pub size: u64,
    /// Seconds since 1970.
    pub modified: u64,
}

pub const STILL_EXT: [&str; 7] = ["png", "jpg", "jpeg", "tif", "tiff", "bmp", "webp"];
pub const CLIP_EXT: [&str; 7] = ["mov", "mp4", "m4v", "mxf", "mkv", "webm", "avi"];

/// Files with one of `ext` directly in `dir`, by name.
pub fn list_media(dir: &Path, ext: &[&str]) -> Vec<MediaFile> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<MediaFile> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let p = e.path();
            let x = p.extension()?.to_str()?.to_lowercase();
            if !ext.contains(&x.as_str()) || p.file_name()?.to_str()?.starts_with('.') {
                return None;
            }
            let md = e.metadata().ok()?;
            Some(MediaFile {
                name: p.file_name()?.to_string_lossy().to_string(),
                path: p.to_string_lossy().to_string(),
                size: md.len(),
                modified: md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// A file name that is safe inside a media folder: no paths, no dots in front.
pub fn safe_name(name: &str) -> anyhow::Result<String> {
    let n: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || " -_.()".contains(c) { c } else { '_' })
        .collect();
    let n = n.trim_start_matches('.').trim().to_string();
    if n.is_empty() || n.len() > 120 {
        anyhow::bail!("unusable name '{name}'");
    }
    Ok(n)
}

/// The media folders below the settings folder.
#[derive(Debug, Clone)]
pub struct Folders {
    pub stills: PathBuf,
    pub clips: PathBuf,
    pub shows: PathBuf,
}

impl Folders {
    pub fn under(root: &Path) -> Folders {
        let f = Folders { stills: root.join("stills"), clips: root.join("clips"), shows: root.join("shows") };
        for d in [&f.stills, &f.clips, &f.shows] {
            let _ = std::fs::create_dir_all(d);
        }
        f
    }

    /// Path of a file inside one folder; refuses anything that would leave it.
    pub fn inside(dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
        let n = safe_name(name)?;
        if n != name.trim() {
            anyhow::bail!("'{name}' is not a plain file name");
        }
        Ok(dir.join(n))
    }
}

/// Still name for a capture: the given one, or source plus time.
pub fn still_name(given: Option<&str>, source: &str, unix_secs: u64) -> anyhow::Result<String> {
    let base = match given.map(str::trim).filter(|s| !s.is_empty()) {
        Some(g) => safe_name(g)?,
        None => format!("{source} {unix_secs}"),
    };
    let lower = base.to_lowercase();
    Ok(if lower.ends_with(".png") { base } else { format!("{base}.png") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_counts_up_and_down() {
        assert_eq!(timer_text(0, None), "00:00:00");
        assert_eq!(timer_text(3_723_000, None), "01:02:03");
        assert_eq!(timer_text(0, Some(90_000)), "-00:01:30");
        assert_eq!(timer_text(89_500, Some(90_000)), "-00:00:01");
        assert_eq!(timer_text(95_000, Some(90_000)), "+00:00:05");
    }

    #[test]
    fn timer_banks_time_across_stops() {
        let mut t = Timer::default();
        t.start();
        std::thread::sleep(std::time::Duration::from_millis(30));
        t.stop();
        let a = t.elapsed_ms();
        assert!(a >= 25);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(t.elapsed_ms(), a, "stopped clock stands still");
        t.reset();
        assert_eq!(t.elapsed_ms(), 0);
    }

    #[test]
    fn names_stay_inside_their_folder() {
        assert!(Folders::inside(Path::new("/m"), "../etc/passwd").is_err());
        assert!(Folders::inside(Path::new("/m"), "a/b.png").is_err());
        assert!(Folders::inside(Path::new("/m"), ".hidden").is_err());
        assert_eq!(Folders::inside(Path::new("/m"), "Logo 2.png").unwrap(), Path::new("/m/Logo 2.png"));
        assert_eq!(still_name(Some("Totale"), "Input 1", 5).unwrap(), "Totale.png");
        assert_eq!(still_name(None, "Programme", 1700000000).unwrap(), "Programme 1700000000.png");
    }

    #[test]
    fn macros_check_their_steps() {
        let ok = Macro {
            number: 1,
            name: "Opener".into(),
            steps: vec![
                MacroStep { delay_ms: 0, command: serde_json::json!({"cmd":"preview","slot":2}) },
                MacroStep { delay_ms: 500, command: serde_json::json!({"cmd":"auto"}) },
            ],
        };
        assert!(ok.check().is_ok());
        let bad = Macro { steps: vec![MacroStep { delay_ms: 0, command: serde_json::json!({"cmd":"explode"}) }], ..ok };
        assert!(bad.check().unwrap_err().to_string().contains("step 1"));
    }

    #[test]
    fn recording_leaves_out_lever_and_housekeeping() {
        assert!(recordable(&Command::Cut));
        assert!(recordable(&Command::Preview { slot: 1 }));
        assert!(!recordable(&Command::Tbar { value: 0.5 }));
        assert!(!recordable(&Command::StopRecording));
        assert!(!recordable(&Command::SaveShow { name: "x".into() }));
    }

    #[test]
    fn media_lists_only_their_kind() {
        let dir = std::env::temp_dir().join(format!("lzvm-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["b.png", "A.jpg", "c.mov", ".x.png", "notes.txt"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let s: Vec<String> = list_media(&dir, &STILL_EXT).into_iter().map(|m| m.name).collect();
        assert_eq!(s, ["A.jpg", "b.png"]);
        let c: Vec<String> = list_media(&dir, &CLIP_EXT).into_iter().map(|m| m.name).collect();
        assert_eq!(c, ["c.mov"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
