//! Keying. `lzkey` cuts a source out (chroma or luma key) and writes the
//! result into the alpha channel; `lzkeyout` turns a picture with alpha into a
//! signal another mixer can key on: fill, key (matte), fill over black for a
//! luma key, or fill over a key colour for a chroma key.
//!
//! Both work in place on AYUV (bytes A, Y, U, V; BT.709, limited range). The
//! pixel maths are plain functions so they can be tested without GStreamer.

use gstreamer as gst;
use gstreamer::glib;
use gstreamer::prelude::*;
use gstreamer::subclass::prelude::*;
use gstreamer_base as gst_base;
use gstreamer_base::subclass::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum KeyMode {
    /// Picture as it is (alpha untouched).
    #[default]
    None,
    Chroma,
    Luma,
}

/// Settings of one keyer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Keyer {
    pub mode: KeyMode,
    /// Key colour (chroma key), RGB 0..255.
    pub color: [u8; 3],
    /// Chroma distance that is still keyed out, 0..1.
    pub tolerance: f64,
    /// Width of the soft edge above the tolerance, 0..1.
    pub softness: f64,
    /// How much of the key colour is taken out of the edges, 0..1.
    pub spill: f64,
    /// Luma key: brightness below which the picture is cut out, 0..1.
    pub clip: f64,
    /// Luma key: width of the soft edge above the clip, 0..1.
    pub gain: f64,
    /// Luma key: cut out the bright parts instead.
    pub invert: bool,
}

impl Default for Keyer {
    fn default() -> Self {
        Keyer {
            mode: KeyMode::None,
            color: [0, 177, 64],
            tolerance: 0.18,
            softness: 0.12,
            spill: 0.6,
            clip: 0.08,
            gain: 0.12,
            invert: false,
        }
    }
}

impl Keyer {
    pub fn clamped(mut self) -> Keyer {
        self.tolerance = self.tolerance.clamp(0.0, 1.0);
        self.softness = self.softness.clamp(0.0, 1.0);
        self.spill = self.spill.clamp(0.0, 1.0);
        self.clip = self.clip.clamp(0.0, 1.0);
        self.gain = self.gain.clamp(0.0, 1.0);
        self
    }
}

/// RGB 0..255 → limited-range BT.709 Y, U, V.
pub fn rgb_to_yuv(rgb: [u8; 3]) -> [u8; 3] {
    let [r, g, b] = rgb.map(|c| c as f64 / 255.0);
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let u = (b - y) / 1.8556;
    let v = (r - y) / 1.5748;
    [
        (16.0 + 219.0 * y).round().clamp(0.0, 255.0) as u8,
        (128.0 + 224.0 * u).round().clamp(0.0, 255.0) as u8,
        (128.0 + 224.0 * v).round().clamp(0.0, 255.0) as u8,
    ]
}

fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    if e1 <= e0 {
        return if x >= e0 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Precomputed keyer for the per-pixel loop.
#[derive(Debug, Clone)]
pub struct KeyFn {
    k: Keyer,
    ku: f64,
    kv: f64,
    klen: f64,
}

impl KeyFn {
    pub fn new(k: &Keyer) -> KeyFn {
        let [_, u, v] = rgb_to_yuv(k.color);
        let (ku, kv) = (u as f64 - 128.0, v as f64 - 128.0);
        KeyFn { k: k.clone(), ku, kv, klen: (ku * ku + kv * kv).sqrt() }
    }

    /// Keys one AYUV pixel in place.
    #[inline]
    pub fn pixel(&self, px: &mut [u8]) {
        let a_in = px[0] as f64 / 255.0;
        let alpha = match self.k.mode {
            KeyMode::None => return,
            KeyMode::Luma => {
                let l = (px[1] as f64 - 16.0) / 219.0;
                let a = smoothstep(self.k.clip, self.k.clip + self.k.gain, l);
                if self.k.invert { 1.0 - a } else { a }
            }
            KeyMode::Chroma => {
                let (u, v) = (px[2] as f64 - 128.0, px[3] as f64 - 128.0);
                // Distance from the key colour in the colour plane, 0..~1.
                let d = ((u - self.ku).powi(2) + (v - self.kv).powi(2)).sqrt() / 181.0;
                let a = smoothstep(self.k.tolerance, self.k.tolerance + self.k.softness, d);
                if self.k.spill > 0.0 && self.klen > 0.0 {
                    // Take the share pointing towards the key colour out of the chroma.
                    let (dx, dy) = (self.ku / self.klen, self.kv / self.klen);
                    let p = u * dx + v * dy;
                    if p > 0.0 {
                        let s = self.k.spill * p;
                        px[2] = (128.0 + u - s * dx).round().clamp(0.0, 255.0) as u8;
                        px[3] = (128.0 + v - s * dy).round().clamp(0.0, 255.0) as u8;
                    }
                }
                a
            }
        };
        px[0] = (a_in * alpha * 255.0).round() as u8;
    }
}

/// What `lzkeyout` makes of a picture with alpha.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum KeySignal {
    /// Fill over a colour; black is the classic fill. `lift` raises the
    /// darkest keyed-in parts above black so a luma key downstream keeps them.
    Over { color: [u8; 3], lift: u8 },
    /// Key (matte): white where the picture is, black where it is not.
    Matte,
}

impl KeySignal {
    pub const FILL: KeySignal = KeySignal::Over { color: [0, 0, 0], lift: 0 };

    /// Turns one AYUV pixel into the signal, opaque.
    #[inline]
    pub fn pixel(&self, px: &mut [u8], bg: [u8; 3]) {
        let a = px[0] as u32;
        match *self {
            KeySignal::Matte => {
                px[1] = (16 + (a * 219 + 127) / 255) as u8;
                px[2] = 128;
                px[3] = 128;
            }
            KeySignal::Over { lift, .. } => {
                if a > 0 && px[1] < lift {
                    px[1] = lift;
                }
                let mix = |f: u8, b: u8| ((f as u32 * a + b as u32 * (255 - a) + 127) / 255) as u8;
                px[1] = mix(px[1], bg[0]);
                px[2] = mix(px[2], bg[1]);
                px[3] = mix(px[3], bg[2]);
            }
        }
        px[0] = 255;
    }
}

/// Parses an output signal name: fill, key, luma[:lift], chroma[:rrggbb].
pub fn parse_signal(s: &str) -> Option<KeySignal> {
    let (kind, arg) = s.split_once(':').map(|(a, b)| (a, Some(b))).unwrap_or((s, None));
    match kind {
        "fill" => Some(KeySignal::FILL),
        "key" | "matte" => Some(KeySignal::Matte),
        "luma" => {
            // Default lift: Y 32 — clear of black (16) for a clip around 20.
            let lift = arg.map(|a| a.parse::<u8>().ok()).unwrap_or(Some(32))?;
            Some(KeySignal::Over { color: [0, 0, 0], lift: lift.max(16) })
        }
        "chroma" => {
            let hex = arg.unwrap_or("00ff00").trim_start_matches('#');
            if hex.len() != 6 {
                return None;
            }
            let c = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
            Some(KeySignal::Over { color: [c(0)?, c(2)?, c(4)?], lift: 0 })
        }
        _ => None,
    }
}

fn ayuv_caps() -> gst::Caps {
    gst::Caps::builder("video/x-raw").field("format", "AYUV").build()
}

fn templates() -> Vec<gst::PadTemplate> {
    let caps = ayuv_caps();
    vec![
        gst::PadTemplate::new("src", gst::PadDirection::Src, gst::PadPresence::Always, &caps).unwrap(),
        gst::PadTemplate::new("sink", gst::PadDirection::Sink, gst::PadPresence::Always, &caps).unwrap(),
    ]
}

/// Runs `f` over every pixel of an AYUV buffer, row by row (rows may be padded).
fn each_pixel(buf: &mut gst::BufferRef, info: &Option<gst_video_info::Info>, mut f: impl FnMut(&mut [u8])) -> Result<(), gst::FlowError> {
    let Some(info) = info else { return Err(gst::FlowError::NotNegotiated) };
    let mut map = buf.map_writable().map_err(|_| gst::FlowError::Error)?;
    let data = map.as_mut_slice();
    for row in 0..info.height {
        let start = row * info.stride;
        let Some(line) = data.get_mut(start..start + info.width * 4) else { break };
        for px in line.chunks_exact_mut(4) {
            f(px);
        }
    }
    Ok(())
}

/// Width, height and row stride, read from the caps (no gstreamer-video dependency).
mod gst_video_info {
    #[derive(Debug, Clone, Copy)]
    pub struct Info {
        pub width: usize,
        pub height: usize,
        pub stride: usize,
    }

    pub fn from_caps(caps: &gstreamer::Caps) -> Option<Info> {
        let s = caps.structure(0)?;
        let width = s.get::<i32>("width").ok()? as usize;
        let height = s.get::<i32>("height").ok()? as usize;
        // GStreamer pads packed 4-byte formats to a multiple of 4: AYUV rows are exactly width × 4.
        Some(Info { width, height, stride: width * 4 })
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LzKey {
        pub key: Mutex<Option<KeyFn>>,
        pub info: Mutex<Option<gst_video_info::Info>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LzKey {
        const NAME: &'static str = "LzVisionMixerKey";
        type Type = super::LzKey;
        type ParentType = gst_base::BaseTransform;
    }

    impl ObjectImpl for LzKey {}
    impl GstObjectImpl for LzKey {}

    impl ElementImpl for LzKey {
        fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
            static META: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
                gst::subclass::ElementMetadata::new("LZ keyer", "Filter/Effect/Video", "Chroma and luma key into the alpha channel", "Lars Zumpe")
            });
            Some(&*META)
        }

        fn pad_templates() -> &'static [gst::PadTemplate] {
            static T: LazyLock<Vec<gst::PadTemplate>> = LazyLock::new(templates);
            T.as_ref()
        }
    }

    impl BaseTransformImpl for LzKey {
        const MODE: gst_base::subclass::BaseTransformMode = gst_base::subclass::BaseTransformMode::AlwaysInPlace;
        const PASSTHROUGH_ON_SAME_CAPS: bool = false;
        const TRANSFORM_IP_ON_PASSTHROUGH: bool = false;

        fn set_caps(&self, incaps: &gst::Caps, _outcaps: &gst::Caps) -> Result<(), gst::LoggableError> {
            *self.info.lock().unwrap() = gst_video_info::from_caps(incaps);
            Ok(())
        }

        fn transform_ip(&self, buf: &mut gst::BufferRef) -> Result<gst::FlowSuccess, gst::FlowError> {
            let Some(k) = self.key.lock().unwrap().clone() else { return Ok(gst::FlowSuccess::Ok) };
            if k.k.mode == KeyMode::None {
                return Ok(gst::FlowSuccess::Ok);
            }
            let info = *self.info.lock().unwrap();
            each_pixel(buf, &info, |px| k.pixel(px))?;
            Ok(gst::FlowSuccess::Ok)
        }
    }

    pub struct LzKeyOut {
        pub signal: Mutex<KeySignal>,
        pub info: Mutex<Option<gst_video_info::Info>>,
    }

    impl Default for LzKeyOut {
        fn default() -> Self {
            LzKeyOut { signal: Mutex::new(KeySignal::FILL), info: Mutex::new(None) }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LzKeyOut {
        const NAME: &'static str = "LzVisionMixerKeyOut";
        type Type = super::LzKeyOut;
        type ParentType = gst_base::BaseTransform;
    }

    impl ObjectImpl for LzKeyOut {}
    impl GstObjectImpl for LzKeyOut {}

    impl ElementImpl for LzKeyOut {
        fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
            static META: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
                gst::subclass::ElementMetadata::new(
                    "LZ key signal",
                    "Filter/Effect/Video",
                    "Fill, key, fill over black or over a key colour from a picture with alpha",
                    "Lars Zumpe",
                )
            });
            Some(&*META)
        }

        fn pad_templates() -> &'static [gst::PadTemplate] {
            static T: LazyLock<Vec<gst::PadTemplate>> = LazyLock::new(templates);
            T.as_ref()
        }
    }

    impl BaseTransformImpl for LzKeyOut {
        const MODE: gst_base::subclass::BaseTransformMode = gst_base::subclass::BaseTransformMode::AlwaysInPlace;
        const PASSTHROUGH_ON_SAME_CAPS: bool = false;
        const TRANSFORM_IP_ON_PASSTHROUGH: bool = false;

        fn set_caps(&self, incaps: &gst::Caps, _outcaps: &gst::Caps) -> Result<(), gst::LoggableError> {
            *self.info.lock().unwrap() = gst_video_info::from_caps(incaps);
            Ok(())
        }

        fn transform_ip(&self, buf: &mut gst::BufferRef) -> Result<gst::FlowSuccess, gst::FlowError> {
            let sig = *self.signal.lock().unwrap();
            let bg = match sig {
                KeySignal::Over { color, .. } => rgb_to_yuv(color),
                KeySignal::Matte => [16, 128, 128],
            };
            let info = *self.info.lock().unwrap();
            each_pixel(buf, &info, |px| sig.pixel(px, bg))?;
            Ok(gst::FlowSuccess::Ok)
        }
    }
}

glib::wrapper! {
    pub struct LzKey(ObjectSubclass<imp::LzKey>) @extends gst_base::BaseTransform, gst::Element, gst::Object;
}

glib::wrapper! {
    pub struct LzKeyOut(ObjectSubclass<imp::LzKeyOut>) @extends gst_base::BaseTransform, gst::Element, gst::Object;
}

impl LzKey {
    pub fn set(&self, k: &Keyer) {
        *self.imp().key.lock().unwrap() = Some(KeyFn::new(k));
    }
}

impl LzKeyOut {
    pub fn set(&self, s: KeySignal) {
        *self.imp().signal.lock().unwrap() = s;
    }
}

/// Applies keyer settings to an `lzkey` element found by name.
pub fn apply(e: &gst::Element, k: &Keyer) {
    if let Some(key) = e.downcast_ref::<LzKey>() {
        key.set(k);
    }
}

pub fn register() -> Result<(), glib::BoolError> {
    gst::Element::register(None, "lzkey", gst::Rank::NONE, LzKey::static_type())?;
    gst::Element::register(None, "lzkeyout", gst::Rank::NONE, LzKeyOut::static_type())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ayuv(rgb: [u8; 3]) -> [u8; 4] {
        let [y, u, v] = rgb_to_yuv(rgb);
        [255, y, u, v]
    }

    #[test]
    fn colours_convert_like_bt709() {
        assert_eq!(rgb_to_yuv([0, 0, 0]), [16, 128, 128]);
        assert_eq!(rgb_to_yuv([255, 255, 255]), [235, 128, 128]);
        let [y, u, v] = rgb_to_yuv([0, 255, 0]);
        assert_eq!(y, 173);
        assert!(u < 60 && v < 40);
    }

    #[test]
    fn green_screen_goes_skin_stays() {
        let k = KeyFn::new(&Keyer { mode: KeyMode::Chroma, ..Default::default() });
        let mut green = ayuv([0, 177, 64]);
        k.pixel(&mut green);
        assert_eq!(green[0], 0, "key colour is cut out");
        let mut skin = ayuv([224, 172, 140]);
        k.pixel(&mut skin);
        assert_eq!(skin[0], 255, "skin stays");
        let mut shirt = ayuv([40, 60, 160]);
        k.pixel(&mut shirt);
        assert_eq!(shirt[0], 255, "blue shirt stays on green");
    }

    #[test]
    fn spill_takes_green_out_of_the_edges() {
        let k = KeyFn::new(&Keyer { mode: KeyMode::Chroma, spill: 1.0, ..Default::default() });
        let mut edge = ayuv([150, 200, 150]); // greenish hair edge
        let before = edge;
        k.pixel(&mut edge);
        let d = |p: [u8; 4]| ((p[2] as f64 - 128.0).powi(2) + (p[3] as f64 - 128.0).powi(2)).sqrt();
        assert!(d(edge) < d(before), "chroma pulled towards neutral");
    }

    #[test]
    fn luma_key_cuts_black_keeps_white_and_inverts() {
        let k = KeyFn::new(&Keyer { mode: KeyMode::Luma, ..Default::default() });
        let mut black = ayuv([0, 0, 0]);
        let mut white = ayuv([255, 255, 255]);
        k.pixel(&mut black);
        k.pixel(&mut white);
        assert_eq!((black[0], white[0]), (0, 255));
        let inv = KeyFn::new(&Keyer { mode: KeyMode::Luma, invert: true, ..Default::default() });
        let mut white = ayuv([255, 255, 255]);
        inv.pixel(&mut white);
        assert_eq!(white[0], 0);
    }

    #[test]
    fn existing_alpha_is_kept_and_multiplied() {
        let k = KeyFn::new(&Keyer { mode: KeyMode::Luma, ..Default::default() });
        let mut half = ayuv([255, 255, 255]);
        half[0] = 128;
        k.pixel(&mut half);
        assert_eq!(half[0], 128);
    }

    #[test]
    fn signals_for_another_mixer() {
        let bg = |s: KeySignal| match s {
            KeySignal::Over { color, .. } => rgb_to_yuv(color),
            KeySignal::Matte => [16, 128, 128],
        };
        // Transparent pixel: fill is black, key is black, chroma is the key colour.
        let mut p = [0, 200, 100, 150];
        KeySignal::FILL.pixel(&mut p, bg(KeySignal::FILL));
        assert_eq!(p, [255, 16, 128, 128]);
        let mut p = [0, 200, 100, 150];
        KeySignal::Matte.pixel(&mut p, bg(KeySignal::Matte));
        assert_eq!(p, [255, 16, 128, 128]);
        let green = parse_signal("chroma:00ff00").unwrap();
        let mut p = [0, 200, 100, 150];
        green.pixel(&mut p, bg(green));
        assert_eq!(&p[1..], &rgb_to_yuv([0, 255, 0]));
        // Opaque pixel: key is white; fill keeps the picture.
        let mut p = [255, 200, 100, 150];
        KeySignal::Matte.pixel(&mut p, bg(KeySignal::Matte));
        assert_eq!(p[1], 235);
        let mut p = [255, 200, 100, 150];
        KeySignal::FILL.pixel(&mut p, bg(KeySignal::FILL));
        assert_eq!(p, [255, 200, 100, 150]);
    }

    #[test]
    fn luma_signal_lifts_dark_graphics_off_black() {
        let s = parse_signal("luma").unwrap();
        let mut dark = [255, 16, 128, 128]; // black text in a graphic
        s.pixel(&mut dark, [16, 128, 128]);
        assert_eq!(dark[1], 32, "stays above the clip of a luma key");
        let mut empty = [0, 16, 128, 128];
        s.pixel(&mut empty, [16, 128, 128]);
        assert_eq!(empty[1], 16, "background stays black");
    }

    #[test]
    fn signal_names_parse() {
        assert_eq!(parse_signal("fill"), Some(KeySignal::FILL));
        assert_eq!(parse_signal("key"), Some(KeySignal::Matte));
        assert_eq!(parse_signal("luma:40"), Some(KeySignal::Over { color: [0, 0, 0], lift: 40 }));
        assert_eq!(parse_signal("chroma:#ff00ff"), Some(KeySignal::Over { color: [255, 0, 255], lift: 0 }));
        assert_eq!(parse_signal("chroma:xyz"), None);
        assert_eq!(parse_signal("glow"), None);
    }
}
