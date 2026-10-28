//! Wipes: the coming picture is cut out by a growing shape. `lzwipe` writes
//! the shape into the alpha channel of an AYUV picture (in place); the
//! graphics stage then lays it over the programme. The shape is a plain
//! function, tested without GStreamer.

use gstreamer as gst;
use gstreamer::glib;
use gstreamer::prelude::*;
use gstreamer::subclass::prelude::*;
use gstreamer_base as gst_base;
use gstreamer_base::subclass::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Pattern {
    /// Edge moves from left to right.
    #[default]
    Right,
    Left,
    Down,
    Up,
    /// Vertical edge from the centre outwards (barn door).
    BarnDoor,
    /// Circle from the centre (iris).
    Circle,
    Diamond,
    /// Rectangle from the centre.
    Box,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Wipe {
    pub pattern: Pattern,
    /// Width of the soft edge, 0..1 of the picture.
    pub softness: f64,
}

impl Default for Wipe {
    fn default() -> Self {
        Wipe { pattern: Pattern::Right, softness: 0.04 }
    }
}

/// Alpha (0..1) of the coming picture at (x, y), each 0..1, at progress k.
/// `aspect` = width / height, so circles stay round.
pub fn alpha(p: Pattern, soft: f64, k: f64, x: f64, y: f64, aspect: f64) -> f64 {
    // Distance of the pixel along the wipe, 0 = first covered, 1 = last.
    let d = match p {
        Pattern::Right => x,
        Pattern::Left => 1.0 - x,
        Pattern::Down => y,
        Pattern::Up => 1.0 - y,
        Pattern::BarnDoor => (x - 0.5).abs() * 2.0,
        Pattern::Circle => {
            let (dx, dy) = ((x - 0.5) * aspect, y - 0.5);
            // Corner distance = 1.
            (dx * dx + dy * dy).sqrt() / ((0.5 * aspect).powi(2) + 0.25).sqrt()
        }
        Pattern::Diamond => {
            let (dx, dy) = ((x - 0.5).abs() * aspect, (y - 0.5).abs());
            (dx + dy) / (0.5 * aspect + 0.5)
        }
        Pattern::Box => ((x - 0.5).abs() * 2.0).max((y - 0.5).abs() * 2.0),
    };
    let soft = soft.clamp(0.0, 0.5);
    // The edge travels from -soft to 1 so the picture is fully covered at k = 1.
    let edge = k * (1.0 + soft);
    if soft <= 0.0 {
        return if d < k || k >= 1.0 { 1.0 } else { 0.0 };
    }
    ((edge - d) / soft).clamp(0.0, 1.0)
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LzWipe {
        pub state: Mutex<(Wipe, f64)>,
        pub size: Mutex<Option<(usize, usize)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LzWipe {
        const NAME: &'static str = "LzVisionMixerWipe";
        type Type = super::LzWipe;
        type ParentType = gst_base::BaseTransform;
    }

    impl ObjectImpl for LzWipe {}
    impl GstObjectImpl for LzWipe {}

    impl ElementImpl for LzWipe {
        fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
            static META: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
                gst::subclass::ElementMetadata::new("LZ wipe", "Filter/Effect/Video", "Wipe shape into the alpha channel", "Lars Zumpe")
            });
            Some(&*META)
        }

        fn pad_templates() -> &'static [gst::PadTemplate] {
            static T: LazyLock<Vec<gst::PadTemplate>> = LazyLock::new(|| {
                let caps = gst::Caps::builder("video/x-raw").field("format", "AYUV").build();
                vec![
                    gst::PadTemplate::new("src", gst::PadDirection::Src, gst::PadPresence::Always, &caps).unwrap(),
                    gst::PadTemplate::new("sink", gst::PadDirection::Sink, gst::PadPresence::Always, &caps).unwrap(),
                ]
            });
            T.as_ref()
        }
    }

    impl BaseTransformImpl for LzWipe {
        const MODE: gst_base::subclass::BaseTransformMode = gst_base::subclass::BaseTransformMode::AlwaysInPlace;
        const PASSTHROUGH_ON_SAME_CAPS: bool = false;
        const TRANSFORM_IP_ON_PASSTHROUGH: bool = false;

        fn set_caps(&self, incaps: &gst::Caps, _outcaps: &gst::Caps) -> Result<(), gst::LoggableError> {
            let s = incaps.structure(0).ok_or_else(|| gst::loggable_error!(gst::CAT_RUST, "no caps"))?;
            let w = s.get::<i32>("width").unwrap_or(0).max(0) as usize;
            let h = s.get::<i32>("height").unwrap_or(0).max(0) as usize;
            *self.size.lock().unwrap() = Some((w, h));
            Ok(())
        }

        fn transform_ip(&self, buf: &mut gst::BufferRef) -> Result<gst::FlowSuccess, gst::FlowError> {
            let Some((w, h)) = *self.size.lock().unwrap() else { return Err(gst::FlowError::NotNegotiated) };
            let (wipe, k) = *self.state.lock().unwrap();
            let mut map = buf.map_writable().map_err(|_| gst::FlowError::Error)?;
            let data = map.as_mut_slice();
            let aspect = w as f64 / h.max(1) as f64;
            let (fw, fh) = (w.max(1) as f64, h.max(1) as f64);
            // Straight edges depend on one axis only: compute a row or column once.
            match wipe.pattern {
                Pattern::Right | Pattern::Left | Pattern::BarnDoor => {
                    let col: Vec<u8> = (0..w).map(|x| (alpha(wipe.pattern, wipe.softness, k, (x as f64 + 0.5) / fw, 0.5, aspect) * 255.0).round() as u8).collect();
                    for row in data.chunks_exact_mut(w * 4).take(h) {
                        for (px, a) in row.chunks_exact_mut(4).zip(&col) {
                            px[0] = ((px[0] as u32 * *a as u32 + 127) / 255) as u8;
                        }
                    }
                }
                Pattern::Down | Pattern::Up => {
                    for (y, row) in data.chunks_exact_mut(w * 4).take(h).enumerate() {
                        let a = (alpha(wipe.pattern, wipe.softness, k, 0.5, (y as f64 + 0.5) / fh, aspect) * 255.0).round() as u32;
                        for px in row.chunks_exact_mut(4) {
                            px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                        }
                    }
                }
                _ => {
                    for (y, row) in data.chunks_exact_mut(w * 4).take(h).enumerate() {
                        let fy = (y as f64 + 0.5) / fh;
                        for (x, px) in row.chunks_exact_mut(4).enumerate() {
                            let a = (alpha(wipe.pattern, wipe.softness, k, (x as f64 + 0.5) / fw, fy, aspect) * 255.0).round() as u32;
                            px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                        }
                    }
                }
            }
            Ok(gst::FlowSuccess::Ok)
        }
    }
}

glib::wrapper! {
    pub struct LzWipe(ObjectSubclass<imp::LzWipe>) @extends gst_base::BaseTransform, gst::Element, gst::Object;
}

impl LzWipe {
    pub fn set(&self, w: Wipe, k: f64) {
        *self.imp().state.lock().unwrap() = (w, k.clamp(0.0, 1.0));
    }
}

/// Sets shape and progress on an `lzwipe` element.
pub fn apply(e: &gst::Element, w: Wipe, k: f64) {
    if let Some(x) = e.downcast_ref::<LzWipe>() {
        x.set(w, k);
    }
}

pub fn register() -> Result<(), glib::BoolError> {
    gst::Element::register(None, "lzwipe", gst::Rank::NONE, LzWipe::static_type())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Pattern; 8] = [
        Pattern::Right,
        Pattern::Left,
        Pattern::Down,
        Pattern::Up,
        Pattern::BarnDoor,
        Pattern::Circle,
        Pattern::Diamond,
        Pattern::Box,
    ];

    #[test]
    fn nothing_at_the_start_everything_at_the_end() {
        for p in ALL {
            for soft in [0.0, 0.05, 0.3] {
                for (x, y) in [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0), (0.2, 0.9)] {
                    assert_eq!(alpha(p, soft, 0.0, x, y, 16.0 / 9.0), 0.0, "{p:?} start at {x},{y}");
                    assert_eq!(alpha(p, soft, 1.0, x, y, 16.0 / 9.0), 1.0, "{p:?} end at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn edges_go_the_right_way() {
        assert_eq!(alpha(Pattern::Right, 0.0, 0.5, 0.25, 0.5, 1.0), 1.0);
        assert_eq!(alpha(Pattern::Right, 0.0, 0.5, 0.75, 0.5, 1.0), 0.0);
        assert_eq!(alpha(Pattern::Left, 0.0, 0.5, 0.75, 0.5, 1.0), 1.0);
        assert_eq!(alpha(Pattern::Down, 0.0, 0.5, 0.5, 0.25, 1.0), 1.0);
        assert_eq!(alpha(Pattern::Up, 0.0, 0.5, 0.5, 0.25, 1.0), 0.0);
        // Shapes from the centre: middle first, corners last.
        for p in [Pattern::Circle, Pattern::Diamond, Pattern::Box, Pattern::BarnDoor] {
            assert_eq!(alpha(p, 0.0, 0.3, 0.5, 0.5, 16.0 / 9.0), 1.0, "{p:?} centre");
            assert_eq!(alpha(p, 0.0, 0.3, 0.02, 0.02, 16.0 / 9.0), 0.0, "{p:?} corner");
        }
    }

    #[test]
    fn soft_edge_is_a_ramp() {
        let a = alpha(Pattern::Right, 0.2, 0.5, 0.5, 0.5, 1.0);
        assert!(a > 0.0 && a < 1.0, "{a}");
        assert!(alpha(Pattern::Right, 0.2, 0.5, 0.4, 0.5, 1.0) > a);
    }

    #[test]
    fn circle_stays_round_on_wide_pictures() {
        // Same distance left of centre and above centre (in pixels of a 16:9 frame) → same alpha.
        let aspect = 16.0 / 9.0;
        let r = 0.1;
        let side = alpha(Pattern::Circle, 0.1, 0.4, 0.5 - r / aspect, 0.5, aspect);
        let top = alpha(Pattern::Circle, 0.1, 0.4, 0.5, 0.5 - r, aspect);
        assert!((side - top).abs() < 1e-9);
    }
}
