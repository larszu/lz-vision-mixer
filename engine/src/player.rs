//! Media player on an input: transport (play, pause, cue, seek), in and out
//! point, clip loop, playlist and what happens at the end. The decisions are
//! plain functions; the mixer carries them out on the input's pipeline.

use serde::{Deserialize, Serialize};

/// Player of one input. Items are source specs (`clip:<name>`, `file:<path>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Player {
    pub items: Vec<String>,
    #[serde(default)]
    pub index: usize,
    /// Repeat the current clip (between in and out point).
    #[serde(default = "yes")]
    pub loop_clip: bool,
    /// After the last item, start again with the first.
    #[serde(default)]
    pub loop_list: bool,
    #[serde(default)]
    pub in_ms: Option<u64>,
    #[serde(default)]
    pub out_ms: Option<u64>,
    /// Play when the input goes on air, pause and cue when it leaves.
    #[serde(default)]
    pub play_on_program: bool,
    /// At the very end (no loop, no next item), cut to this input — only
    /// while this one is on programme.
    #[serde(default)]
    pub end_cut_to: Option<usize>,
    // Live values, not kept in the settings file.
    #[serde(default, skip_deserializing)]
    pub playing: bool,
    #[serde(default, skip_deserializing)]
    pub position_ms: u64,
    #[serde(default, skip_deserializing)]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_deserializing)]
    pub ended: bool,
}

fn yes() -> bool {
    true
}

impl Player {
    /// A single clip, as every file input gets: loops and plays, like before.
    pub fn single(spec: &str) -> Player {
        Player {
            items: vec![spec.to_string()],
            index: 0,
            loop_clip: true,
            loop_list: false,
            in_ms: None,
            out_ms: None,
            play_on_program: false,
            end_cut_to: None,
            playing: true,
            position_ms: 0,
            duration_ms: None,
            ended: false,
        }
    }

    pub fn current(&self) -> Option<&str> {
        self.items.get(self.index).map(String::as_str)
    }

    /// Where playback starts: the in point.
    pub fn start_ms(&self) -> u64 {
        self.in_ms.unwrap_or(0)
    }

    /// The out point has been passed.
    pub fn past_out(&self, position_ms: u64) -> bool {
        self.out_ms.is_some_and(|o| position_ms >= o && o > self.start_ms())
    }
}

/// Inputs that get a player.
pub fn is_media(spec: &str) -> bool {
    spec.starts_with("file:") || spec.starts_with("clip:")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Back to the in point and on.
    Loop,
    /// Start this item.
    Next(usize),
    /// Stand on the last frame.
    Hold,
}

/// What happens when the current clip reaches its end or out point.
pub fn at_end(p: &Player) -> End {
    if p.loop_clip {
        return End::Loop;
    }
    if p.index + 1 < p.items.len() {
        return End::Next(p.index + 1);
    }
    if p.loop_list {
        return if p.items.len() > 1 { End::Next(0) } else { End::Loop };
    }
    End::Hold
}

/// Transport actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Play,
    Pause,
    Toggle,
    /// To the in point, paused.
    Cue,
    /// To the in point and play.
    Restart,
    Next,
    Prev,
    Seek,
    /// Start playlist item `index`.
    Item,
}

/// Item index for next / previous (wraps only with a looping list).
pub fn step(p: &Player, forward: bool) -> Option<usize> {
    let n = p.items.len();
    if n == 0 {
        return None;
    }
    if forward {
        if p.index + 1 < n {
            Some(p.index + 1)
        } else if p.loop_list {
            Some(0)
        } else {
            None
        }
    } else if p.index > 0 {
        Some(p.index - 1)
    } else if p.loop_list {
        Some(n - 1)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize) -> Player {
        Player { items: (0..n).map(|i| format!("clip:{i}.mp4")).collect(), loop_clip: false, ..Player::single("x") }
    }

    #[test]
    fn a_single_clip_loops_like_before() {
        let p = Player::single("file:/a.mp4");
        assert_eq!(at_end(&p), End::Loop);
        assert!(p.playing);
    }

    #[test]
    fn a_playlist_moves_on_and_holds_or_wraps_at_the_end() {
        let mut p = list(3);
        assert_eq!(at_end(&p), End::Next(1));
        p.index = 2;
        assert_eq!(at_end(&p), End::Hold);
        p.loop_list = true;
        assert_eq!(at_end(&p), End::Next(0));
        let mut one = list(1);
        one.loop_list = true;
        assert_eq!(at_end(&one), End::Loop);
    }

    #[test]
    fn next_and_previous_wrap_only_in_a_looping_list() {
        let mut p = list(3);
        assert_eq!(step(&p, true), Some(1));
        assert_eq!(step(&p, false), None);
        p.index = 2;
        assert_eq!(step(&p, true), None);
        p.loop_list = true;
        assert_eq!(step(&p, true), Some(0));
        p.index = 0;
        assert_eq!(step(&p, false), Some(2));
    }

    #[test]
    fn in_and_out_point() {
        let mut p = Player::single("clip:a.mp4");
        p.in_ms = Some(2000);
        p.out_ms = Some(9000);
        p.duration_ms = Some(20_000);
        p.position_ms = 5000;
        assert_eq!(p.start_ms(), 2000);
        assert!(!p.past_out(8999));
        assert!(p.past_out(9000));
        // An out point before the in point is ignored.
        p.out_ms = Some(1000);
        assert!(!p.past_out(5000));
    }

    #[test]
    fn live_values_are_not_read_back_from_settings() {
        let mut p = Player::single("clip:a.mp4");
        p.playing = true;
        p.position_ms = 1234;
        let back: Player = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert!(!back.playing);
        assert_eq!(back.position_ms, 0);
        assert_eq!(back.items, p.items);
    }

    #[test]
    fn media_specs() {
        assert!(is_media("file:/a.mov") && is_media("clip:a.mov"));
        assert!(!is_media("image:/a.png") && !is_media("test:bars"));
    }
}
