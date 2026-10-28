//! Tally and labels in TSL UMD — the protocol multiviewers, monitor walls and
//! tally controllers (TSL TallyMan among them) understand. Sent over UDP.
//!
//! Targets: `tsl5://host:port[/screen]` (TSL 5.0, labels up to 64 bytes,
//! two tallies plus text tally) and `tsl31://host:port` (TSL 3.1, 16
//! characters, tally 1 = programme, tally 2 = preview). Display index =
//! input number; with a base, `tsl31://host:port+100` shifts it (TSL 3.1
//! addresses are 0..126).

use anyhow::{bail, Result};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tally {
    Off,
    Program,
    Preview,
}

impl Tally {
    /// TSL 5.0 two-bit colour: 0 off, 1 red, 2 green, 3 amber.
    fn v5(self) -> u16 {
        match self {
            Tally::Off => 0,
            Tally::Program => 1,
            Tally::Preview => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Version {
    V31,
    V5 { screen: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub version: Version,
    /// Added to the input number to give the display index.
    pub offset: u16,
}

pub fn parse_target(s: &str) -> Result<Target> {
    let s = s.trim();
    let (version, rest) = if let Some(r) = s.strip_prefix("tsl5://") {
        (Version::V5 { screen: 0 }, r)
    } else if let Some(r) = s.strip_prefix("tsl31://") {
        (Version::V31, r)
    } else {
        bail!("tally target must start with tsl5:// or tsl31://, got '{s}'");
    };
    let (addr, screen) = match rest.split_once('/') {
        Some((a, sc)) => (a, Some(sc.parse::<u16>().map_err(|_| anyhow::anyhow!("screen must be a number"))?)),
        None => (rest, None),
    };
    let (addr, offset) = match addr.split_once('+') {
        Some((a, o)) => (a, o.parse::<u16>().map_err(|_| anyhow::anyhow!("offset must be a number"))?),
        None => (addr, 0),
    };
    let Some((host, port)) = addr.rsplit_once(':') else { bail!("tally target needs host:port") };
    let port: u16 = port.parse().map_err(|_| anyhow::anyhow!("bad port in '{s}'"))?;
    if host.is_empty() {
        bail!("tally target needs a host");
    }
    let version = match (version, screen) {
        (Version::V5 { .. }, Some(sc)) => Version::V5 { screen: sc },
        (Version::V31, Some(_)) => bail!("TSL 3.1 has no screens"),
        (v, None) => v,
    };
    Ok(Target { host: host.to_string(), port, version, offset })
}

/// One TSL 3.1 message (18 bytes): address + 0x80, control, 16 characters.
pub fn v31(index: u16, tally: Tally, label: &str) -> Vec<u8> {
    let addr = (index.min(126) as u8) | 0x80;
    // Bit 0 tally 1 (programme), bit 1 tally 2 (preview), bits 4-5 brightness (3 = full).
    let t = match tally {
        Tally::Off => 0,
        Tally::Program => 0b01,
        Tally::Preview => 0b10,
    };
    let mut out = vec![addr, t | 0b0011_0000];
    let text: Vec<u8> = label.chars().map(|c| if c.is_ascii() && !c.is_ascii_control() { c as u8 } else { b'?' }).take(16).collect();
    out.extend_from_slice(&text);
    out.resize(18, b' ');
    out
}

/// One TSL 5.0 packet with one display message.
pub fn v5(screen: u16, index: u16, tally: Tally, label: &str) -> Vec<u8> {
    let text: Vec<u8> = label.as_bytes().iter().copied().take(64).collect();
    // Right-hand tally = programme/preview colour, text tally the same, left off; brightness full.
    let control: u16 = tally.v5() | (tally.v5() << 2) | (3 << 6);
    let mut body = Vec::new();
    body.push(0u8); // version
    body.push(0u8); // flags: ASCII text, display data
    body.extend_from_slice(&screen.to_le_bytes());
    body.extend_from_slice(&index.to_le_bytes());
    body.extend_from_slice(&control.to_le_bytes());
    body.extend_from_slice(&(text.len() as u16).to_le_bytes());
    body.extend_from_slice(&text);
    let mut out = (body.len() as u16).to_le_bytes().to_vec();
    out.extend_from_slice(&body);
    out
}

/// Packets for every input on one target.
pub fn packets(t: &Target, inputs: &[(usize, Tally, String)]) -> Vec<Vec<u8>> {
    inputs
        .iter()
        .map(|(n, tally, label)| {
            let index = (*n as u16).saturating_add(t.offset);
            match t.version {
                Version::V31 => v31(index, *tally, label),
                Version::V5 { screen } => v5(screen, index, *tally, label),
            }
        })
        .collect()
}

/// Tally per input: programme (also an overlay's source while it is on air), preview, off.
pub fn tallies(s: &crate::state::State) -> Vec<(usize, Tally, String)> {
    s.slots
        .iter()
        .map(|sl| {
            let n = sl.slot;
            let keyed = s.overlays.iter().any(|o| o.on_air && o.slot == Some(n));
            let t = if s.program == Some(n) || keyed {
                Tally::Program
            } else if s.preview == Some(n) {
                Tally::Preview
            } else {
                Tally::Off
            };
            (n, t, sl.name.clone())
        })
        .collect()
}

/// Sends tally and labels on every change, and once a second anyway so a
/// display that restarts is back in step at once.
pub async fn run(mixer: Arc<crate::mixer::Mixer>) {
    let sock = match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("TSL tally: no UDP socket: {e}");
            return;
        }
    };
    let mut changed = mixer.changed.subscribe();
    loop {
        let s = mixer.state();
        if !s.tally_targets.is_empty() {
            let inputs = tallies(&s);
            for t in &s.tally_targets {
                let Ok(target) = parse_target(t) else { continue };
                let Ok(mut addrs) = tokio::net::lookup_host((target.host.as_str(), target.port)).await else { continue };
                let Some(addr) = addrs.next() else { continue };
                for p in packets(&target, &inputs) {
                    let _ = sock.send_to(&p, addr).await;
                }
            }
        }
        if let Ok(Err(_)) = tokio::time::timeout(Duration::from_secs(1), changed.changed()).await {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_parse() {
        let t = parse_target("tsl5://10.0.0.9:8900/2").unwrap();
        assert_eq!((t.host.as_str(), t.port, t.version.clone(), t.offset), ("10.0.0.9", 8900, Version::V5 { screen: 2 }, 0));
        let t = parse_target("tsl31://mv.local:4000+100").unwrap();
        assert_eq!((t.version, t.offset), (Version::V31, 100));
        assert!(parse_target("udp://x:1").is_err());
        assert!(parse_target("tsl31://x:1/3").is_err());
        assert!(parse_target("tsl5://:1").is_err());
    }

    #[test]
    fn tsl31_is_eighteen_bytes() {
        let p = v31(3, Tally::Program, "Cam 3");
        assert_eq!(p.len(), 18);
        assert_eq!(p[0], 0x83);
        assert_eq!(p[1], 0b0011_0001);
        assert_eq!(&p[2..7], b"Cam 3");
        assert!(p[7..].iter().all(|&b| b == b' '));
        assert_eq!(v31(1, Tally::Preview, "")[1] & 0b11, 0b10);
        assert_eq!(v31(1, Tally::Off, "Überblick")[2], b'?');
    }

    #[test]
    fn tsl5_layout() {
        let p = v5(1, 7, Tally::Preview, "Wide");
        // PBC counts everything after itself.
        assert_eq!(u16::from_le_bytes([p[0], p[1]]) as usize, p.len() - 2);
        assert_eq!(&p[4..6], &1u16.to_le_bytes()); // screen
        assert_eq!(&p[6..8], &7u16.to_le_bytes()); // index
        let control = u16::from_le_bytes([p[8], p[9]]);
        assert_eq!(control & 0b11, 2, "right-hand tally green");
        assert_eq!((control >> 2) & 0b11, 2, "text tally green");
        assert_eq!((control >> 6) & 0b11, 3, "full brightness");
        assert_eq!(u16::from_le_bytes([p[10], p[11]]), 4);
        assert_eq!(&p[12..], b"Wide");
    }
}
