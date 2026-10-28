//! Instant replay: every replay camera is encoded into a ring of the last
//! seconds (H.264, short GOP, in memory). A replay takes a stretch of that
//! ring — marked in/out, or the last few seconds — and plays it on the replay
//! input, at full speed or slower. The ring and the selection are plain code.

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// One encoded frame.
#[derive(Debug, Clone)]
pub struct Frame {
    /// Engine clock (ms) when it arrived: what marks refer to.
    pub at_ms: u64,
    /// Presentation time from the encoder (ns).
    pub pts: u64,
    pub duration: u64,
    pub key: bool,
    pub data: Bytes,
}

/// The last `keep_ms` of one camera.
#[derive(Debug, Default)]
pub struct Ring {
    pub frames: VecDeque<Frame>,
    pub bytes: usize,
}

impl Ring {
    pub fn push(&mut self, f: Frame, keep_ms: u64) {
        self.bytes += f.data.len();
        let newest = f.at_ms;
        self.frames.push_back(f);
        // Drop whole GOPs from the front (the ring always starts on a keyframe),
        // as long as what stays still covers `keep_ms`.
        while let Some(n) = self.frames.iter().skip(1).position(|x| x.key).map(|i| i + 1) {
            if newest.saturating_sub(self.frames[n].at_ms) < keep_ms {
                break;
            }
            for _ in 0..n {
                if let Some(x) = self.frames.pop_front() {
                    self.bytes -= x.data.len();
                }
            }
        }
    }

    pub fn span_ms(&self) -> u64 {
        match (self.frames.front(), self.frames.back()) {
            (Some(a), Some(b)) => b.at_ms - a.at_ms,
            _ => 0,
        }
    }

    /// Frames from the last keyframe at or before `from` to `to` (engine ms).
    pub fn select(&self, from: u64, to: u64) -> Vec<Frame> {
        if to <= from {
            return vec![];
        }
        let start = self.frames.iter().rposition(|f| f.key && f.at_ms <= from).or_else(|| self.frames.iter().position(|f| f.key));
        let Some(start) = start else { return vec![] };
        self.frames.iter().skip(start).take_while(|f| f.at_ms <= to).cloned().collect()
    }
}

/// Timestamps for playback: from 0, stretched by 1/speed.
pub fn restamp(frames: &[Frame], speed: f64) -> Vec<(u64, u64)> {
    let speed = speed.clamp(0.05, 4.0);
    let Some(first) = frames.first() else { return vec![] };
    frames
        .iter()
        .map(|f| {
            let rel = f.pts.saturating_sub(first.pts) as f64 / speed;
            (rel as u64, (f.duration as f64 / speed) as u64)
        })
        .collect()
}

/// A remembered stretch, for the highlight reel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub camera: usize,
    pub from_ms: u64,
    pub to_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayState {
    /// Inputs that are recorded.
    pub cameras: Vec<usize>,
    pub buffer_s: u64,
    /// The input that plays replays (source `replay`).
    pub slot: Option<usize>,
    pub mark_in: Option<u64>,
    pub mark_out: Option<u64>,
    pub speed: f64,
    pub clips: Vec<Clip>,
    // Live
    #[serde(default, skip_deserializing)]
    pub playing: bool,
    /// Seconds in each camera's ring.
    #[serde(default, skip_deserializing)]
    pub buffered_s: Vec<(usize, f64)>,
    /// Engine clock now, so marks can be shown as "n s ago".
    #[serde(default, skip_deserializing)]
    pub now_ms: u64,
}

impl Default for ReplayState {
    fn default() -> Self {
        ReplayState { cameras: vec![], buffer_s: 60, slot: None, mark_in: None, mark_out: None, speed: 1.0, clips: vec![], playing: false, buffered_s: vec![], now_ms: 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(at: u64, key: bool) -> Frame {
        Frame { at_ms: at, pts: at * 1_000_000, duration: 20_000_000, key, data: Bytes::from_static(&[0; 10]) }
    }

    /// 50 fps, a keyframe every 10 frames (200 ms).
    fn filled(ms: u64, keep: u64) -> Ring {
        let mut r = Ring::default();
        for i in 0..ms / 20 {
            r.push(frame(i * 20, i % 10 == 0), keep);
        }
        r
    }

    #[test]
    fn ring_keeps_about_the_buffer_and_starts_on_a_keyframe() {
        let r = filled(10_000, 3000);
        assert!(r.frames.front().unwrap().key);
        let span = r.span_ms();
        assert!((2800..=3300).contains(&span), "{span}");
        assert_eq!(r.bytes, r.frames.len() * 10);
    }

    #[test]
    fn selection_starts_on_the_keyframe_before_in() {
        let r = filled(5000, 10_000);
        let s = r.select(1030, 2000);
        assert_eq!(s.first().unwrap().at_ms, 1000, "keyframe at 1000 before 1030");
        assert!(s.first().unwrap().key);
        assert_eq!(s.last().unwrap().at_ms, 2000);
        assert!(r.select(2000, 1000).is_empty());
        // Before the ring: from its first keyframe.
        assert_eq!(filled(5000, 2000).select(0, 4000).first().unwrap().at_ms % 200, 0);
    }

    #[test]
    fn slow_motion_stretches_time() {
        let fs: Vec<Frame> = (0..5).map(|i| frame(100 + i * 20, i == 0)).collect();
        let full = restamp(&fs, 1.0);
        assert_eq!(full[1], (20_000_000, 20_000_000));
        let half = restamp(&fs, 0.5);
        assert_eq!(half[1], (40_000_000, 40_000_000));
        assert_eq!(half[0].0, 0);
    }
}
