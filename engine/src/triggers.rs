//! Triggers: a macro runs when something happens — an input goes on air, a
//! clip ends, an overlay comes in, the countdown reaches zero. Events come
//! from comparing two looks at the mixer; plain functions, tested here.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EventKind {
    /// An input goes on programme (`input` = which, or any).
    Program,
    /// An input leaves the programme.
    ProgramOff,
    Preview,
    /// The clip (or playlist) of an input reaches its end and stands still.
    ClipEnd,
    /// An overlay comes in (`input` = overlay number, or any).
    OverlayOn,
    OverlayOff,
    FadeToBlack,
    FadeUp,
    /// The countdown passes zero.
    TimerZero,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trigger {
    pub event: EventKind,
    /// Input (or overlay) number; none = any.
    #[serde(default)]
    pub input: Option<usize>,
    #[serde(rename = "macro")]
    pub macro_number: usize,
    #[serde(default = "on")]
    pub enabled: bool,
}

fn on() -> bool {
    true
}

/// What the triggers look at.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub program: Option<usize>,
    pub preview: Option<usize>,
    /// Inputs whose clip has ended.
    pub ended: Vec<usize>,
    /// Overlays on air.
    pub overlays: Vec<usize>,
    pub ftb: bool,
    /// The countdown has passed zero.
    pub timer_over: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub kind: EventKind,
    pub input: Option<usize>,
}

/// Events between two looks.
pub fn events(before: &Look, now: &Look) -> Vec<Event> {
    let mut out = Vec::new();
    let ev = |kind, input| Event { kind, input };
    if before.program != now.program {
        if let Some(n) = before.program {
            out.push(ev(EventKind::ProgramOff, Some(n)));
        }
        if let Some(n) = now.program {
            out.push(ev(EventKind::Program, Some(n)));
        }
    }
    if before.preview != now.preview {
        if let Some(n) = now.preview {
            out.push(ev(EventKind::Preview, Some(n)));
        }
    }
    for n in &now.ended {
        if !before.ended.contains(n) {
            out.push(ev(EventKind::ClipEnd, Some(*n)));
        }
    }
    for i in &now.overlays {
        if !before.overlays.contains(i) {
            out.push(ev(EventKind::OverlayOn, Some(*i)));
        }
    }
    for i in &before.overlays {
        if !now.overlays.contains(i) {
            out.push(ev(EventKind::OverlayOff, Some(*i)));
        }
    }
    if now.ftb != before.ftb {
        out.push(ev(if now.ftb { EventKind::FadeToBlack } else { EventKind::FadeUp }, None));
    }
    if now.timer_over && !before.timer_over {
        out.push(ev(EventKind::TimerZero, None));
    }
    out
}

/// Macros to run for an event, in trigger order, each once.
pub fn macros_for(triggers: &[Trigger], e: &Event) -> Vec<usize> {
    let mut out = Vec::new();
    for t in triggers {
        let input_ok = t.input.is_none() || t.input == e.input;
        if t.enabled && t.event == e.kind && input_ok && !out.contains(&t.macro_number) {
            out.push(t.macro_number);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look() -> Look {
        Look { program: Some(1), preview: Some(2), ..Default::default() }
    }

    #[test]
    fn a_cut_is_off_for_one_and_on_for_the_other() {
        let a = look();
        let b = Look { program: Some(2), preview: Some(1), ..a.clone() };
        let e = events(&a, &b);
        assert!(e.contains(&Event { kind: EventKind::ProgramOff, input: Some(1) }));
        assert!(e.contains(&Event { kind: EventKind::Program, input: Some(2) }));
        assert!(e.contains(&Event { kind: EventKind::Preview, input: Some(1) }));
        assert!(events(&b, &b).is_empty(), "nothing changes, nothing fires");
    }

    #[test]
    fn clip_end_overlays_ftb_and_timer() {
        let a = look();
        let b = Look { ended: vec![4], overlays: vec![2], ftb: true, timer_over: true, ..a.clone() };
        let e = events(&a, &b);
        for want in [
            Event { kind: EventKind::ClipEnd, input: Some(4) },
            Event { kind: EventKind::OverlayOn, input: Some(2) },
            Event { kind: EventKind::FadeToBlack, input: None },
            Event { kind: EventKind::TimerZero, input: None },
        ] {
            assert!(e.contains(&want), "{want:?}");
        }
        let back = events(&b, &a);
        assert!(back.contains(&Event { kind: EventKind::OverlayOff, input: Some(2) }));
        assert!(back.contains(&Event { kind: EventKind::FadeUp, input: None }));
        assert!(!back.iter().any(|x| x.kind == EventKind::TimerZero), "only when it passes zero");
    }

    #[test]
    fn triggers_match_input_or_any() {
        let ts = vec![
            Trigger { event: EventKind::Program, input: Some(3), macro_number: 1, enabled: true },
            Trigger { event: EventKind::Program, input: None, macro_number: 2, enabled: true },
            Trigger { event: EventKind::Program, input: Some(4), macro_number: 3, enabled: true },
            Trigger { event: EventKind::Program, input: Some(3), macro_number: 4, enabled: false },
            Trigger { event: EventKind::Program, input: None, macro_number: 1, enabled: true },
        ];
        let e = Event { kind: EventKind::Program, input: Some(3) };
        assert_eq!(macros_for(&ts, &e), vec![1, 2]);
    }

    #[test]
    fn json_uses_macro_as_the_key() {
        let t: Trigger = serde_json::from_str(r#"{"event":"clipEnd","input":4,"macro":2}"#).unwrap();
        assert_eq!(t, Trigger { event: EventKind::ClipEnd, input: Some(4), macro_number: 2, enabled: true });
    }
}
