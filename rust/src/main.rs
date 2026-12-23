//! Sidecar for droidview.nvim: mirrors an Android emulator into the terminal.
//! Neovim talks to it over msgpack-RPC on stdio, so no frame, socket or child
//! process ever touches Neovim's main loop.

mod emulator;
mod layout;
mod rpc;
mod session;
mod terminal;

use std::time::Duration;

use anyhow::{Context, Result, bail};
use rmpv::Value;
use serde::Deserialize;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::timeout;

use emulator::{Fleet, LaunchOptions};
use layout::Cell;
use rpc::{Call, Peer, map};
use session::{Command, Phase, Size};
use terminal::Tty;

#[derive(Deserialize)]
struct Start {
    avd: Option<String>,
    cols: u32,
    rows: u32,
    #[serde(default = "yes")]
    visible: bool,
    tty: Option<String>,
    ui_pid: Option<u32>,
    /// Cell size in pixels, for terminals that do not report one.
    cell: Option<(f64, f64)>,
    max_fps: Option<u32>,
    /// Frame rate while nobody is using Neovim.
    idle_fps: Option<f64>,
    #[serde(default)]
    launch: LaunchOptions,
}

fn yes() -> bool {
    true
}

struct Active {
    commands: mpsc::Sender<Command>,
    task: JoinHandle<()>,
}

struct App {
    peer: Peer,
    fleet: Fleet,
    active: Option<Active>,
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "--version" => println!("droidviewd {}", env!("CARGO_PKG_VERSION")),
            _ => bail!("droidviewd is started by Neovim and takes no arguments"),
        }
        return Ok(());
    }

    terminal::sweep_stale();
    let (peer, mut calls) = rpc::serve();
    let mut app = App { peer, fleet: Fleet::default(), active: None };
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let mut hup = signal(SignalKind::hangup())?;

    loop {
        tokio::select! {
            call = calls.recv() => match call {
                Some(call) if call.method == "shutdown" => break,
                Some(call) => app.handle(call).await,
                None => break, // Neovim exited, however abruptly.
            },
            _ = term.recv() => break,
            _ = int.recv() => break,
            _ = hup.recv() => break,
        }
    }
    app.stop().await;
    app.fleet.shutdown(None, false).await;
    // Tokio's stdin reader may still be blocked in read(2); do not wait for it.
    std::process::exit(0);
}

impl App {
    async fn handle(&mut self, call: Call) {
        // Slow queries answer from their own task so input keeps flowing.
        match call.method.as_str() {
            "stats" => {
                let (tx, rx) = oneshot::channel();
                self.forward(Command::Stats(tx)).await;
                let peer = self.peer.clone();
                tokio::spawn(async move { peer.reply(call.id, rx.await.context("not running")) });
            }
            _ => {
                let result = self.dispatch(&call).await;
                self.peer.reply(call.id, result);
            }
        }
    }

    async fn dispatch(&mut self, call: &Call) -> Result<Value> {
        #[derive(Deserialize)]
        struct Point {
            x: f64,
            y: f64,
        }
        #[derive(Deserialize)]
        struct TouchArgs {
            phase: Phase,
        }
        #[derive(Deserialize)]
        struct ScrollArgs {
            #[serde(default)]
            dx: f64,
            #[serde(default)]
            dy: f64,
        }
        #[derive(Deserialize)]
        struct KeyArgs {
            key: String,
            #[serde(default)]
            mods: Vec<String>,
        }
        #[derive(Deserialize)]
        struct TextArgs {
            text: String,
        }
        #[derive(Deserialize)]
        struct VisibleArgs {
            visible: bool,
        }
        #[derive(Deserialize)]
        struct IdleArgs {
            idle: bool,
        }
        #[derive(Deserialize)]
        struct AvdArgs {
            avd: String,
        }

        let command = match call.method.as_str() {
            "start" => {
                let args = call.parse()?;
                self.start(args).await?;
                return Ok(Value::Nil);
            }
            "stop" => {
                self.stop().await;
                return Ok(Value::Nil);
            }
            // Detach, and power `avd` off if this daemon started it.
            "poweroff" => {
                let AvdArgs { avd } = call.parse()?;
                self.stop().await;
                return Ok(self.fleet.shutdown(Some(&avd), true).await.into());
            }
            "resize" => Command::Resize(call.parse()?),
            "visible" => Command::Visible(call.parse::<VisibleArgs>()?.visible),
            "idle" => Command::Idle(call.parse::<IdleArgs>()?.idle),
            "refresh" => Command::Refresh,
            "touch" => {
                let (Point { x, y }, TouchArgs { phase }) = (call.parse()?, call.parse()?);
                Command::Touch { phase, x, y }
            }
            "scroll" => {
                let (Point { x, y }, ScrollArgs { dx, dy }) = (call.parse()?, call.parse()?);
                Command::Scroll { x, y, dx, dy }
            }
            "key" => {
                let KeyArgs { key, mods } = call.parse()?;
                Command::Key { key, mods }
            }
            "text" => Command::Text(call.parse::<TextArgs>()?.text),
            "rotate" => Command::Rotate,
            other => bail!("unknown method `{other}`"),
        };
        self.forward(command).await;
        Ok(Value::Nil)
    }

    async fn forward(&self, command: Command) {
        if let Some(active) = &self.active {
            // Closed if the session just ended; its own event says so.
            let _ = active.commands.send(command).await;
        }
    }

    async fn start(&mut self, args: Start) -> Result<()> {
        self.stop().await;
        let tty = Tty::open(args.tty.as_deref(), args.ui_pid)?;
        let (commands, mut rx) = mpsc::channel(256);
        let (peer, fleet) = (self.peer.clone(), self.fleet.clone());
        // 24-bit and non-zero: it doubles as the placeholder cells' colour.
        let image_id = 0x40_0000 | (std::process::id() & 0x3f_ffff);
        let task = tokio::spawn(async move {
            let Start { avd, cols, rows, visible, cell, max_fps, idle_fps, launch, .. } = args;
            let mut config = session::Config {
                size: Size { cols, rows },
                visible,
                cell: cell.filter(|c| c.0 > 0.0 && c.1 > 0.0).map(|(w, h)| Cell { w, h }),
                tty,
                image_id,
                max_fps: max_fps.filter(|&f| f > 0),
                idle_fps: idle_fps.filter(|&f| f > 0.0),
            };
            let prepare = prepare(avd, &launch, &peer, &fleet);
            tokio::pin!(prepare);
            // Booting takes seconds: keep up with resizes, and stop on request.
            let instance = loop {
                tokio::select! {
                    r = &mut prepare => break r,
                    cmd = rx.recv() => match cmd {
                        Some(Command::Resize(size)) => config.size = size,
                        Some(Command::Visible(v)) => config.visible = v,
                        Some(_) => {}
                        None => return,
                    },
                }
            };
            let result = match instance {
                Ok(Some(instance)) => {
                    peer.event(
                        "connected",
                        map([
                            ("avd", instance.avd.as_str().into()),
                            ("serial", instance.serial.as_str().into()),
                        ]),
                    );
                    session::run(&instance, config, peer.clone(), rx).await
                }
                Ok(None) => return,
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                peer.event("closed", map([("message", format!("{e:#}").into())]));
            }
        });
        self.active = Some(Active { commands, task });
        Ok(())
    }

    /// End the session and wait until the image is gone from the terminal.
    async fn stop(&mut self) {
        if let Some(Active { commands, mut task }) = self.active.take() {
            drop(commands);
            if timeout(Duration::from_secs(1), &mut task).await.is_err() {
                task.abort();
            }
        }
    }
}

/// Resolve which emulator to show. `None` means the user was asked
/// something first and will start again with the answer.
async fn prepare(
    avd: Option<String>,
    launch: &LaunchOptions,
    peer: &Peer,
    fleet: &Fleet,
) -> Result<Option<emulator::Instance>> {
    let avd = match avd {
        Some(avd) => avd,
        None => {
            let mut running = emulator::running();
            running.retain(|i| i.attachable());
            if running.len() == 1 {
                return Ok(running.pop());
            }
            let mut avds = emulator::list_avds(launch.provider, launch.sdk.as_deref()).await?;
            match avds.len() {
                0 => bail!("no Android emulators; create one with `flutter emulators --create`"),
                1 => avds.remove(0).id,
                _ => {
                    peer.event("pick", map([("avds", avd_values(&avds))]));
                    return Ok(None);
                }
            }
        }
    };
    if launch.cold_boot.is_none() && fleet.needs_boot(&avd) {
        peer.event("choose_boot", map([("avd", avd.as_str().into())]));
        return Ok(None);
    }
    peer.event("starting", map([("avd", avd.as_str().into())]));
    fleet.ensure(&avd, launch).await.map(Some)
}

fn avd_values(avds: &[emulator::Avd]) -> Value {
    let running = emulator::running();
    let value = |a: &emulator::Avd| {
        map([
            ("id", a.id.as_str().into()),
            ("name", a.name.as_str().into()),
            ("running", running.iter().any(|i| i.avd == a.id).into()),
        ])
    };
    Value::Array(avds.iter().map(value).collect())
}
