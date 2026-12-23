//! One mirrored emulator: frame stream, layout, input and power state.

mod aim;
mod input;
mod stream;

use std::time::Duration;

use anyhow::{Context, Result, bail};
use rmpv::Value;
use serde::Deserialize;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep, sleep_until};
use tokio_stream::wrappers::UnboundedReceiverStream;

use crate::emulator::proto::Image;
use crate::emulator::{Client, Instance};
use crate::layout::{Cell, Layout, Rotation};
use crate::rpc::{Peer, map};
use crate::terminal::{Frame, Renderer, Tty};

pub use input::Phase;
use input::Input;
use stream::{FrameMsg, Stream};

const FALLBACK_CELL: Cell = Cell { w: 10.0, h: 20.0 };
/// Kitty defines 297 row/column diacritics, which bounds the grid.
const MAX_GRID: u32 = 297;
/// Resizing restarts the stream, so wait for a burst of resizes to settle.
const RESIZE_SETTLE: Duration = Duration::from_millis(80);

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Size {
    pub cols: u32,
    pub rows: u32,
}

#[derive(Debug)]
pub enum Command {
    Resize(Size),
    Visible(bool),
    /// Nobody is using Neovim, so draw less often.
    Idle(bool),
    Refresh,
    /// Window-normalised coordinates, 0..1.
    Touch { phase: Phase, x: f64, y: f64 },
    Scroll { x: f64, y: f64, dx: f64, dy: f64 },
    /// W3C key name plus held modifiers (`Control`, `Shift`, `Alt`).
    Key { key: String, mods: Vec<String> },
    Text(String),
    Rotate,
    Stats(oneshot::Sender<Value>),
}

pub struct Config {
    pub size: Size,
    pub visible: bool,
    pub cell: Option<Cell>,
    pub tty: Tty,
    pub image_id: u32,
    pub max_fps: Option<u32>,
    pub idle_fps: Option<f64>,
}

impl Config {
    fn cell(&self) -> Cell {
        self.tty.cell().or(self.cell).unwrap_or(FALLBACK_CELL)
    }
}

struct Session {
    client: Client,
    peer: Peer,
    renderer: Renderer,
    config: Config,
    panel: (u32, u32),
    input: Input,
    layout: Option<Layout>,
    /// Size and rotation of the latest frame.
    image: (u32, u32, Rotation),
    stream: Option<Stream>,
    restart_at: Option<Instant>,
    generation: u64,
    frames: mpsc::Sender<FrameMsg>,
}

/// Mirror `instance` until `commands` closes (a normal stop) or it disconnects.
pub async fn run(
    instance: &Instance,
    config: Config,
    peer: Peer,
    mut commands: mpsc::Receiver<Command>,
) -> Result<()> {
    let mut client = instance.connect().await?;
    let panel = panel_size(&mut client).await?;
    let (events, events_rx) = mpsc::unbounded_channel();
    let (frames, mut frames_rx) = mpsc::channel(8);

    // One ordered client-streaming call carries all input, so an event costs
    // one small HTTP/2 frame rather than a round trip.
    let mut input_client = client.clone();
    let mut input_task = tokio::spawn(async move {
        input_client.stream_input_event(UnboundedReceiverStream::new(events_rx)).await
    });
    // Lets Neovim size the window before the first frame arrives.
    let cell = config.cell();
    let shape = map([
        ("aspect", (panel.0 as f64 / panel.1 as f64).into()),
        ("cell_aspect", (cell.w / cell.h).into()),
        ("cell", Value::Array(vec![cell.w.into(), cell.h.into()])),
    ]);
    let boot_task = tokio::spawn(watch_boot(client.clone(), peer.clone(), shape));

    let renderer = Renderer::spawn(config.image_id, config.max_fps, config.idle_fps, peer.clone())?;
    renderer.set_visible(config.visible);
    let mut s = Session {
        input: Input::new(events, client.clone(), peer.clone(), panel),
        client,
        peer,
        renderer,
        config,
        panel,
        layout: None,
        image: (0, 0, Rotation::default()),
        stream: None,
        restart_at: None,
        generation: 0,
        frames,
    };
    s.restart()?;

    let result = loop {
        let release = s.input.scroll_deadline();
        let restart = s.restart_at;
        tokio::select! {
            // Input first: it is what the user feels.
            biased;
            cmd = commands.recv() => match cmd {
                Some(cmd) => s.command(cmd).await,
                None => break Ok(()),
            },
            () = at(release) => s.input.end_scroll(),
            () = at(restart) => if let Err(e) = s.restart() { break Err(e) },
            Some((generation, frame)) = frames_rx.recv() => {
                if s.stream.as_ref().is_some_and(|x| x.generation == generation) {
                    match frame {
                        Ok(image) => s.frame(image),
                        Err(status) => break Err(disconnect(status)),
                    }
                }
            }
            r = &mut input_task => break match r {
                Ok(Err(status)) => Err(disconnect(status)),
                _ => Err(anyhow::anyhow!("the emulator closed the input channel")),
            },
        }
    };
    s.input.release();
    boot_task.abort();
    drop(s); // Ends the stream and the input call, and joins the renderer.
    // Give the last events time to leave. If the call itself ended the session,
    // the handle is spent and must not be polled again.
    if !input_task.is_finished() {
        let _ = tokio::time::timeout(Duration::from_millis(200), &mut input_task).await;
        input_task.abort();
    }
    result
}

fn disconnect(status: tonic::Status) -> anyhow::Error {
    match status.code() {
        tonic::Code::Unauthenticated | tonic::Code::PermissionDenied => {
            anyhow::anyhow!("the emulator refused access: {}", status.message())
        }
        _ => anyhow::anyhow!("the emulator disconnected"),
    }
}

async fn at(deadline: Option<Instant>) {
    match deadline {
        Some(t) => sleep_until(t).await,
        None => std::future::pending().await,
    }
}

/// Native panel resolution, which is the coordinate space of touch events.
async fn panel_size(client: &mut Client) -> Result<(u32, u32)> {
    let status = client.get_status(()).await.context("querying the emulator")?.into_inner();
    #[allow(deprecated)] // Older emulators only fill in `hardwareConfig`.
    let legacy = status.hardware_config.unwrap_or_default().entry;
    let get = |key: &str| {
        let found = status.platform_config.get(key).map(String::as_str);
        found
            .or_else(|| legacy.iter().find(|e| e.key == key).map(|e| e.value.as_str()))
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|&v| v > 0)
    };
    match (get("hw.lcd.width"), get("hw.lcd.height")) {
        (Some(w), Some(h)) => Ok((w, h)),
        _ => bail!("the emulator did not report its screen size"),
    }
}

async fn watch_boot(mut client: Client, peer: Peer, shape: Value) {
    while let Ok(status) = client.get_status(()).await {
        if status.into_inner().booted {
            return peer.event("booted", shape);
        }
        sleep(Duration::from_millis(500)).await;
    }
}

impl Session {
    /// (Re)open the stream at the window's pixel size; the emulator scales.
    fn restart(&mut self) -> Result<()> {
        self.restart_at = None;
        self.stream = None;
        let Size { cols, rows } = self.config.size;
        if self.config.visible && cols > 0 && rows > 0 {
            let cell = self.config.cell();
            let size = ((cols as f64 * cell.w).round() as u32, (rows as f64 * cell.h).round() as u32);
            self.generation += 1;
            self.stream =
                Some(Stream::open(self.client.clone(), size, self.generation, self.frames.clone())?);
        }
        Ok(())
    }

    fn frame(&mut self, image: Image) {
        let (Some(stream), Some(format)) = (&self.stream, image.format) else { return };
        let (w, h) = (format.width, format.height);
        // Empty while the display is off; the last picture stays up.
        if w == 0 || h == 0 || w as u64 * h as u64 * 4 > stream.capacity {
            return;
        }
        self.input.screen_changed();
        let pixels = stream.region.clone();
        let rotation = Rotation::from_proto(format.rotation.map_or(0, |r| r.rotation));
        if self.image != (w, h, rotation) {
            self.image = (w, h, rotation);
            self.input.rotation = rotation;
            self.relayout();
        }
        if let Some(l) = self.layout {
            self.renderer.submit(Frame {
                pixels,
                width: w,
                height: h,
                cols: l.cols,
                rows: l.rows,
                timestamp_us: image.timestamp_us,
            });
        }
    }

    /// Recompute the grid and tell Neovim where to draw placeholders.
    fn relayout(&mut self) {
        let (w, h, _) = self.image;
        let cell = self.config.cell();
        let Size { cols, rows } = self.config.size;
        let layout = Layout::fit(cols.min(MAX_GRID), rows.min(MAX_GRID), cell, w, h);
        let Some(l) = layout else { return };
        if self.layout.replace(l) != layout {
            self.peer.event(
                "layout",
                map([
                    ("image_id", self.config.image_id.into()),
                    ("cols", l.cols.into()),
                    ("rows", l.rows.into()),
                    ("col", l.col.into()),
                    ("row", l.row.into()),
                    ("aspect", (w as f64 / h as f64).into()),
                    ("cell_aspect", (cell.w / cell.h).into()),
                    ("cell", Value::Array(vec![cell.w.into(), cell.h.into()])),
                ]),
            );
        }
    }

    async fn command(&mut self, cmd: Command) {
        match cmd {
            Command::Resize(size) => {
                self.config.size = size;
                self.relayout();
                self.redraw();
                self.restart_at = Some(Instant::now() + RESIZE_SETTLE);
            }
            Command::Visible(visible) if visible != self.config.visible => {
                self.config.visible = visible;
                self.renderer.set_visible(visible);
                self.restart_at = Some(Instant::now());
            }
            Command::Visible(_) => {}
            Command::Idle(idle) => self.renderer.set_idle(idle),
            Command::Refresh => self.redraw(),
            Command::Touch { phase, x, y } => {
                if let Some(layout) = self.layout {
                    self.input.pointer(layout, phase, x, y);
                }
            }
            Command::Scroll { x, y, dx, dy } => {
                if let Some(layout) = self.layout {
                    self.input.wheel(layout, x, y, dx, dy);
                }
            }
            Command::Key { key, mods } => self.input.press(&key, &mods),
            Command::Text(text) => self.input.text(text),
            Command::Rotate => {
                if let Err(e) = input::rotate(&mut self.client).await {
                    self.peer.event("warn", map([("message", format!("rotate failed: {e:#}").into())]));
                }
            }
            Command::Stats(reply) => {
                let st = self.renderer.stats();
                let (w, h, rotation) = self.image;
                let _ = reply.send(map([
                    ("received", st.received.into()),
                    ("shown", st.shown.into()),
                    ("copy_us", st.last_copy_us.into()),
                    ("latency_us", st.last_latency_us.into()),
                    ("width", w.into()),
                    ("height", h.into()),
                    ("rotation", format!("{rotation:?}").into()),
                    ("panel", format!("{}x{}", self.panel.0, self.panel.1).into()),
                    ("tty", self.config.tty.path.display().to_string().into()),
                ]));
            }
        }
    }

    fn redraw(&self) {
        if let Some(l) = self.layout {
            self.renderer.redraw(l.cols, l.rows);
        }
    }
}
