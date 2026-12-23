//! Kitty graphics output on a dedicated thread.
//!
//! Frames travel in shared memory. The terminal unlinks what it has read, so each
//! gets a name of its own, while the memory behind it is reused: allocating it
//! anew would take longer than the copy. Escape sequences go through Neovim's UI,
//! where they cannot interleave with its drawing.
//!
//! The image is a *virtual placement*: Neovim draws Unicode placeholder cells and
//! the terminal paints the image over them, so windows, floats and scrolling clip
//! it correctly without any cursor movement here.

use std::collections::VecDeque;
use std::fs::File;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::rpc::{Peer, map};
use super::shm::{Link, Shm};

/// Frames the terminal may have outstanding. Two keeps the pipe busy without
/// letting latency build up.
const MAX_IN_FLIGHT: usize = 2;
/// More than can be in flight, so that a buffer rests before it is overwritten:
/// a terminal may still be reading for a moment after unlinking.
const BUFFERS: usize = MAX_IN_FLIGHT + 2;
/// Generous, because Neovim itself may be busy when it relays the commands.
const STALL_TIMEOUT: Duration = Duration::from_secs(5);
/// How often to look whether the terminal has read a frame: often at first, then
/// ever less, as one that is suspended or hidden may take hours.
const POLL: (Duration, Duration) = (Duration::from_millis(1), Duration::from_millis(100));

#[derive(Clone)]
pub struct Frame {
    /// RGBA pixels, tightly packed. The emulator keeps writing here, so a late
    /// read simply yields a newer picture.
    pub pixels: Arc<File>,
    pub width: u32,
    pub height: u32,
    pub cols: u32,
    pub rows: u32,
    pub timestamp_us: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub received: u64,
    pub shown: u64,
    pub last_copy_us: u64,
    /// From the emulator producing a frame to it being handed to the terminal.
    pub last_latency_us: u64,
}

#[derive(Default)]
struct State {
    frame: Option<Frame>,
    dirty: bool,
    visible: bool,
    idle: bool,
    stop: bool,
    stats: Stats,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.lock());
        self.wake.notify_one();
    }
}

pub struct Renderer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Renderer {
    pub fn spawn(image_id: u32, max_fps: Option<u32>, idle_fps: Option<f64>, peer: Peer) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let worker = Worker {
            shared: shared.clone(),
            image_id,
            min_interval: interval(max_fps.map(f64::from)),
            idle_interval: interval(idle_fps),
            peer,
            buffers: VecDeque::with_capacity(BUFFERS),
            in_flight: VecDeque::new(),
        };
        let thread = std::thread::Builder::new().name("render".into()).spawn(|| worker.run())?;
        Ok(Self { shared, thread: Some(thread) })
    }

    /// Queue a frame, replacing any that has not been shown yet.
    pub fn submit(&self, frame: Frame) {
        self.shared.update(|s| {
            s.frame = Some(frame);
            s.dirty = true;
            s.stats.received += 1;
        });
    }

    pub fn redraw(&self, cols: u32, rows: u32) {
        self.shared.update(|s| {
            if let Some(f) = &mut s.frame {
                (f.cols, f.rows) = (cols, rows);
                s.dirty = true;
            }
        });
    }

    pub fn set_visible(&self, visible: bool) {
        self.shared.update(|s| {
            s.dirty |= visible && !s.visible;
            s.visible = visible;
        });
    }

    pub fn set_idle(&self, idle: bool) {
        self.shared.update(|s| s.idle = idle);
    }

    pub fn stats(&self) -> Stats {
        self.shared.lock().stats
    }
}

impl Drop for Renderer {
    /// Returns once the image is off the screen and all shared memory is gone.
    fn drop(&mut self) {
        self.shared.update(|s| s.stop = true);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Buffer {
    shm: Shm,
    size: u64,
}

struct Worker {
    shared: Arc<Shared>,
    image_id: u32,
    min_interval: Duration,
    idle_interval: Duration,
    peer: Peer,
    /// Least recently used first, all of the current frame size.
    buffers: VecDeque<Buffer>,
    in_flight: VecDeque<Link>,
}

impl Worker {
    fn run(mut self) {
        let mut stalled_since: Option<Instant> = None;
        let mut warned = false;
        let mut last: Option<Instant> = None;
        loop {
            let mut state = self.shared.lock();
            while !state.stop && !(state.dirty && state.visible && state.frame.is_some()) {
                state = self.shared.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            if state.stop {
                break;
            }

            let interval = match state.idle {
                true => self.idle_interval.max(self.min_interval),
                false => self.min_interval,
            };
            let early = last.map_or(Duration::ZERO, |t| interval.saturating_sub(t.elapsed()));
            if !early.is_zero() {
                drop(self.shared.wake.wait_timeout(state, early));
                continue;
            }

            // Back-pressure: wait for the terminal, then take whatever frame is
            // newest by then. Anything superseded meanwhile is never copied.
            self.in_flight.retain(|link| !link.consumed());
            if self.in_flight.len() >= MAX_IN_FLIGHT {
                let since = *stalled_since.get_or_insert_with(Instant::now);
                if since.elapsed() < STALL_TIMEOUT {
                    drop(self.shared.wake.wait_timeout(state, poll_interval(since.elapsed())));
                    continue;
                }
                if !std::mem::replace(&mut warned, true) {
                    self.warn("the terminal is not reading frames; is it Ghostty or Kitty, running locally?");
                }
                self.in_flight.clear();
            }
            stalled_since = None;

            state.dirty = false;
            let frame = state.frame.clone();
            drop(state);
            let Some(frame) = frame else { continue };
            let started = Instant::now();
            last = Some(started);
            match self.show(&frame) {
                Ok(()) => {
                    let mut state = self.shared.lock();
                    state.stats.shown += 1;
                    state.stats.last_copy_us = started.elapsed().as_micros() as u64;
                    state.stats.last_latency_us = now_us().saturating_sub(frame.timestamp_us);
                }
                Err(e) => {
                    if !std::mem::replace(&mut warned, true) {
                        self.warn(&format!("could not draw a frame: {e:#}"));
                    }
                }
            }
        }
        self.peer.ui_send(delete_command(self.image_id));
    }

    fn show(&mut self, frame: &Frame) -> Result<()> {
        let size = frame.width as u64 * frame.height as u64 * 4;
        // Replaced, never resized: the terminal may have the old one mapped, and
        // shrinking that would crash it.
        self.buffers.retain(|b| b.size == size);
        let buffer = match self.buffers.len() {
            BUFFERS => self.buffers.pop_front().expect("not empty"),
            _ => Buffer { shm: Shm::create(size)?, size },
        };
        buffer.shm.copy_from(&frame.pixels, size)?;
        let link = buffer.shm.link()?;
        self.peer.ui_send(frame_command(self.image_id, frame, &link.posix_name()));
        self.in_flight.push_back(link);
        self.buffers.push_back(buffer);
        Ok(())
    }

    fn warn(&self, message: &str) {
        self.peer.event("warn", map([("message", message.into())]));
    }
}

/// A little under the nominal period, so jitter does not halve the rate.
fn interval(fps: Option<f64>) -> Duration {
    fps.map_or(Duration::ZERO, |fps| Duration::try_from_secs_f64(0.9 / fps).unwrap_or(Duration::MAX))
}

/// Adds at most an eighth to the wait so far.
fn poll_interval(waited: Duration) -> Duration {
    (waited / 8).clamp(POLL.0, POLL.1)
}

/// Transmit from shared memory and (re)create the virtual placement.
/// `q=2` silences replies, which Neovim would otherwise read as typed input.
fn frame_command(id: u32, f: &Frame, shm_name: &str) -> String {
    format!(
        "\x1b_Ga=T,U=1,q=2,t=s,f=32,s={},v={},i={id},p=1,c={},r={};{}\x1b\\",
        f.width,
        f.height,
        f.cols,
        f.rows,
        BASE64.encode(shm_name)
    )
}

fn delete_command(id: u32) -> String {
    format!("\x1b_Ga=d,d=I,q=2,i={id}\x1b\\")
}

fn now_us() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(pixels: &Shm) -> Frame {
        let pixels = Arc::new(pixels.file.try_clone().unwrap());
        Frame { pixels, width: 8, height: 8, cols: 1, rows: 1, timestamp_us: 0 }
    }

    /// Submit a frame every 5 ms for `time`; returns how many were shown.
    fn shown(renderer: &Renderer, pixels: &Shm, time: Duration) -> u64 {
        let (before, end) = (renderer.stats().shown, Instant::now() + time);
        while Instant::now() < end {
            renderer.submit(frame(pixels));
            std::thread::sleep(Duration::from_millis(5));
        }
        renderer.stats().shown - before
    }

    #[test]
    fn slows_down_while_idle() {
        let (peer, mut out) = Peer::channel();
        // A terminal that reads every frame at once.
        std::thread::spawn(move || {
            while let Some(message) = out.blocking_recv() {
                let text = String::from_utf8_lossy(&message).into_owned();
                let Some((_, rest)) = text.split_once("r=1;") else { continue };
                let name = BASE64.decode(rest.split('\x1b').next().unwrap()).unwrap();
                let name = String::from_utf8(name).unwrap();
                std::fs::remove_file(format!("/dev/shm{name}")).unwrap();
            }
        });
        let pixels = Shm::create(8 * 8 * 4).unwrap();
        let renderer = Renderer::spawn(1, Some(100), Some(5.0), peer).unwrap();
        renderer.set_visible(true);
        let time = Duration::from_millis(600);
        assert!(shown(&renderer, &pixels, time) > 15);
        renderer.set_idle(true);
        assert!((2..=5).contains(&shown(&renderer, &pixels, time)));
        renderer.set_idle(false);
        assert!(shown(&renderer, &pixels, time) > 15);
    }

    #[test]
    fn looks_less_often_the_longer_the_terminal_takes() {
        assert_eq!(poll_interval(Duration::ZERO), POLL.0);
        assert_eq!(poll_interval(Duration::from_millis(400)), Duration::from_millis(50));
        assert_eq!(poll_interval(STALL_TIMEOUT), POLL.1);
    }
}
