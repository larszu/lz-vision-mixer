//! LZ Vision Mixer — engine. Runs the GStreamer mixer and serves the control
//! API and the web UI.

mod easing;
mod buses;
mod bundle;
mod devices;
mod dsp;
mod format;
mod keyer;
mod layout;
mod mixer;
mod osc;
mod perf;
mod picker;
mod player;
mod production;
mod replay;
mod runner;
mod server;
mod specs;
mod strip_element;
mod triggers;
mod tsl;
mod wipe;
mod state;
mod vfa;

use anyhow::{Context, Result};
use clap::Parser;
use std::future::IntoFuture;
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "LZ Vision Mixer engine")]
struct Args {
    /// Address for the web UI and API. Use 0.0.0.0:4195 to allow other devices.
    #[arg(long, default_value = "127.0.0.1:4195")]
    listen: SocketAddr,
    /// Programme format: 720p50, 1080p25, 1080p29.97, 1080p50, 1080p59.94, 2160p25 …
    #[arg(long, default_value = "1080p50")]
    format: String,
    /// Settings file (inputs, transition, overlays). Default: the user config folder.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Do not remember settings between runs.
    #[arg(long)]
    no_config: bool,
    /// Open the web UI in the browser after start.
    #[arg(long)]
    open: bool,
    /// First TCP port for graphics frames from the renderer (one per layer).
    #[arg(long, default_value_t = 4198)]
    frame_port: u16,
    /// Start this graphics renderer (the LZ Vision Mixer Graphics app or its
    /// executable) and connect it.
    #[arg(long)]
    renderer: Option<PathBuf>,
    /// Receive OSC here (UDP). Use 0.0.0.0:4210 for senders on other machines;
    /// "off" disables OSC.
    #[arg(long, default_value = "127.0.0.1:4210")]
    osc: String,
}

fn main() -> Result<()> {
    // Before the runtime starts its threads: the environment may only change while one thread runs.
    bundle::prepare();
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(run())
}

async fn run() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "lz_vision_mixer=info".into()),
        )
        .init();
    let args = Args::parse();
    gstreamer::init().context("GStreamer is not installed or cannot start")?;
    strip_element::register().context("cannot register the channel strip")?;
    keyer::register().context("cannot register the keyer")?;
    wipe::register().context("cannot register the wipe")?;
    let format = format::Format::parse(&args.format)?;
    let config = if args.no_config {
        None
    } else {
        args.config.or_else(|| dirs::config_dir().map(|d| d.join("lz-vision-mixer").join("config.json")))
    };
    let url = format!("http://{}", args.listen);
    let listener = match tokio::net::TcpListener::bind(args.listen).await {
        Ok(l) => l,
        // Started a second time from the app or the start menu: show the running engine.
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && args.open => {
            tracing::info!("already running on {url}, opening the web UI");
            let _ = open::that(url.replace("0.0.0.0", "127.0.0.1"));
            return Ok(());
        }
        Err(e) => return Err(e).with_context(|| format!("cannot listen on {}", args.listen)),
    };
    let mixer = mixer::Mixer::new(format.clone(), config, args.frame_port)?;
    tracing::info!("LZ Vision Mixer {} · {} · {url}", env!("CARGO_PKG_VERSION"), format.name);
    if args.open {
        let _ = open::that(url.replace("0.0.0.0", "127.0.0.1"));
    }
    let mut child = None;
    if let Some(path) = &args.renderer {
        let engine = format!("ws://127.0.0.1:{}/renderer", args.listen.port());
        // A macOS .app bundle is started through `open` so it gets its arguments.
        let mut cmd = if path.extension().is_some_and(|e| e == "app") {
            let mut c = std::process::Command::new("open");
            c.arg("-n").arg(path).arg("--args");
            c
        } else {
            std::process::Command::new(path)
        };
        match cmd.arg("--engine").arg(&engine).arg("--hidden").spawn() {
            Ok(c) => child = Some(c),
            Err(e) => tracing::error!("cannot start the graphics renderer {}: {e}", path.display()),
        }
    }
    if args.osc != "off" {
        match args.osc.parse::<SocketAddr>() {
            Ok(addr) => {
                *mixer.osc_listen.lock().unwrap() = Some(addr.to_string());
                let m = mixer.clone();
                tokio::spawn(async move {
                    if let Err(e) = osc::run(m, addr).await {
                        tracing::error!("OSC on {addr}: {e:#}");
                    }
                });
            }
            Err(e) => tracing::error!("--osc {}: {e}", args.osc),
        }
    }
    tokio::spawn(tsl::run(mixer.clone()));
    let m = mixer.clone();
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let serve = axum::serve(listener, server::router(mixer)).with_graceful_shutdown(async move {
        let mut rx = stop_rx;
        let _ = rx.wait_for(|s| *s).await;
    });
    let serve = serve.into_future();
    tokio::pin!(serve);
    tokio::select! {
        r = &mut serve => r?,
        _ = tokio::signal::ctrl_c() => {
            let _ = stop_tx.send(true);
            // Open browser tabs keep their WebSocket; do not wait for them longer than briefly.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), &mut serve).await;
        }
    }
    tracing::info!("stopping outputs");
    tokio::task::spawn_blocking(move || m.shutdown()).await?;
    if let Some(mut c) = child {
        let _ = c.kill();
    }
    Ok(())
}
