//! Aux buses and output routing. An aux bus is a picture of its own — the
//! programme, the clean feed (programme without overlays and graphics), any
//! input, a still or black — that outputs can send instead of the programme.
//! The stream blanker is an aux bus switched to a pause picture and muted.
//! Mix-minus gives an output the programme sound without one input.

use serde::{Deserialize, Serialize};

pub const AUX_BUSES: usize = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum AuxSource {
    Program,
    Clean,
    Input { slot: usize },
    /// A still from the stills store.
    Still { name: String },
    Black,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuxBus {
    pub index: usize,
    pub source: AuxSource,
    /// Outputs on this bus send silence.
    #[serde(default)]
    pub muted: bool,
    /// Blanked: the source to go back to.
    #[serde(default)]
    pub resume: Option<(AuxSource, bool)>,
}

impl AuxBus {
    pub fn new(index: usize) -> AuxBus {
        AuxBus { index, source: AuxSource::Program, muted: false, resume: None }
    }
}

/// Picture an output sends: the inter-video channel it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Program,
    Clean,
    Aux(usize),
}

impl Route {
    pub fn channel(&self) -> String {
        match self {
            Route::Program => "pgm".into(),
            Route::Clean => "clean".into(),
            Route::Aux(i) => format!("aux{i}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioRoute {
    Program,
    /// Programme sound without this input (for a remote guest's return).
    MinusInput(usize),
}

/// Splits `<spec>#src=aux1#audio=minus:3` into the plain spec and its routing.
pub fn split_routing(spec: &str) -> anyhow::Result<(String, Route, AudioRoute)> {
    let mut parts = spec.split('#');
    let base = parts.next().unwrap_or_default().to_string();
    let (mut route, mut audio) = (Route::Program, AudioRoute::Program);
    for p in parts {
        let (k, v) = p.split_once('=').ok_or_else(|| anyhow::anyhow!("routing '#{p}': use #src=… or #audio=…"))?;
        match k {
            "src" => {
                route = match v {
                    "pgm" | "program" => Route::Program,
                    "clean" => Route::Clean,
                    _ => {
                        let n = v.strip_prefix("aux").and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=AUX_BUSES).contains(n));
                        Route::Aux(n.ok_or_else(|| anyhow::anyhow!("#src= pgm, clean, aux1 or aux2 (got '{v}')"))?)
                    }
                }
            }
            "audio" => {
                audio = match v {
                    "pgm" | "program" => AudioRoute::Program,
                    _ => AudioRoute::MinusInput(
                        v.strip_prefix("minus:")
                            .and_then(|n| n.parse().ok())
                            .ok_or_else(|| anyhow::anyhow!("#audio= pgm or minus:<input> (got '{v}')"))?,
                    ),
                }
            }
            _ => anyhow::bail!("unknown routing '#{k}'"),
        }
    }
    Ok((base, route, audio))
}

/// Launch line of an aux bus pipeline: its source into channel aux<i>.
/// `caps` = programme caps; `still_uri` = file URI of the still, for Still.
pub fn launch(index: usize, src: &AuxSource, caps: &str, still_uri: Option<&str>) -> String {
    let sink = format!("intervideosink channel=aux{index} sync=false");
    match src {
        AuxSource::Program => format!("intervideosrc channel=pgm ! {caps} ! queue ! {sink}"),
        AuxSource::Clean => format!("intervideosrc channel=clean ! {caps} ! queue ! {sink}"),
        AuxSource::Input { slot } => format!("intervideosrc channel=in{slot} ! {caps} ! queue ! {sink}"),
        AuxSource::Black => format!("videotestsrc is-live=true pattern=black ! {caps} ! queue ! {sink}"),
        AuxSource::Still { .. } => format!(
            "uridecodebin3 uri=\"{}\" ! imagefreeze is-live=true ! videoconvert ! videoscale add-borders=true ! videorate ! {caps} ! queue ! {sink}",
            still_uri.unwrap_or_default().replace('"', "\\\"")
        ),
    }
}

/// Audio of a mix-minus output: every input after its fader except one, and
/// every mic, mixed. Returns (chain head, extra branches for the launch line).
pub fn minus_audio(inputs: &[usize], mics: &[usize], without: usize, inter: &str, caps: &str) -> (String, String) {
    let head = format!("audiomixer name=mm ! {caps} ! queue");
    let mut branches = String::new();
    for n in inputs.iter().filter(|n| **n != without) {
        branches.push_str(&format!(" interaudiosrc channel=apost{n} {inter} ! {caps} ! queue ! mm."));
    }
    for m in mics {
        branches.push_str(&format!(" interaudiosrc channel=mpost{m} {inter} ! {caps} ! queue ! mm."));
    }
    // A silent bed keeps the mixer running with nothing else in it.
    branches.push_str(&format!(" audiotestsrc is-live=true wave=silence ! {caps} ! mm."));
    (head, branches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_suffixes() {
        assert_eq!(split_routing("ndi:Stream").unwrap(), ("ndi:Stream".into(), Route::Program, AudioRoute::Program));
        assert_eq!(split_routing("srt://x:9000?mode=caller#src=aux1").unwrap().1, Route::Aux(1));
        assert_eq!(split_routing("ndi:Guest#src=clean#audio=minus:3").unwrap(), ("ndi:Guest".into(), Route::Clean, AudioRoute::MinusInput(3)));
        assert!(split_routing("ndi:x#src=aux3").is_err());
        assert!(split_routing("ndi:x#audio=minus:a").is_err());
        assert!(split_routing("ndi:x#colour=red").is_err());
        assert_eq!(Route::Aux(2).channel(), "aux2");
    }

    #[test]
    fn aux_pipelines_read_their_source() {
        let c = "video/x-raw,format=I420";
        assert!(launch(1, &AuxSource::Input { slot: 4 }, c, None).starts_with("intervideosrc channel=in4 "));
        assert!(launch(2, &AuxSource::Clean, c, None).contains("channel=clean") && launch(2, &AuxSource::Clean, c, None).ends_with("channel=aux2 sync=false"));
        assert!(launch(1, &AuxSource::Still { name: "Pause.png".into() }, c, Some("file:///s/Pause.png")).contains("imagefreeze"));
    }

    #[test]
    fn mix_minus_leaves_out_one_input() {
        let (head, br) = minus_audio(&[1, 2, 3], &[1], 2, "", "audio/x-raw");
        assert!(head.starts_with("audiomixer name=mm"));
        assert!(br.contains("apost1") && br.contains("apost3") && !br.contains("apost2"));
        assert!(br.contains("mpost1"));
    }

    #[test]
    fn sources_as_json() {
        let s: AuxSource = serde_json::from_str(r#"{"kind":"input","slot":3}"#).unwrap();
        assert_eq!(s, AuxSource::Input { slot: 3 });
        let s: AuxSource = serde_json::from_str(r#"{"kind":"still","name":"Pause.png"}"#).unwrap();
        assert_eq!(s, AuxSource::Still { name: "Pause.png".into() });
    }
}
