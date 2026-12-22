//! Touch, wheel, keyboard and rotation, translated to emulator events.

use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep};

use crate::emulator::Client;
use crate::emulator::proto::{
    ClipData, InputEvent, KeyboardEvent, ParameterValue, PhysicalModelValue, Touch, TouchEvent,
    input_event::Type as Event, keyboard_event::KeyEventType, physical_model_value::PhysicalType,
};
use crate::layout::{Layout, Rotation, to_pixel};
use crate::rpc::{Peer, map};
use super::aim::Aim;

/// Longest run of characters typed key by key; anything longer is pasted.
const MAX_TYPED: usize = 64;

const FINGER: i32 = 0;
const SCROLL_FINGER: i32 = 1;
/// Panel fraction dragged per wheel click, and how long the finger rests after
/// the last one so that lifting it does not start a fling.
const SCROLL_STEP: f64 = 0.06;
const SCROLL_REST: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(try_from = "String")]
pub enum Phase {
    Down,
    Move,
    Up,
}

/// By hand because rmpv cannot deserialise an enum from a plain string.
impl TryFrom<String> for Phase {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        match name.as_str() {
            "down" => Ok(Self::Down),
            "move" => Ok(Self::Move),
            "up" => Ok(Self::Up),
            _ => Err(format!("unknown touch phase `{name}`")),
        }
    }
}

struct Scroll {
    /// Finger position on the upright image, and where the gesture began.
    at: (f64, f64),
    origin: (f64, f64),
    release: Instant,
}

pub struct Input {
    events: mpsc::UnboundedSender<InputEvent>,
    client: Client,
    peer: Peer,
    panel: (u32, u32),
    pub rotation: Rotation,
    touching: bool,
    aim: Aim,
    /// Vertical offset of the current touch, in cells.
    offset: f64,
    scroll: Option<Scroll>,
}

impl Input {
    pub fn new(
        events: mpsc::UnboundedSender<InputEvent>,
        client: Client,
        peer: Peer,
        panel: (u32, u32),
    ) -> Self {
        Self {
            events,
            client,
            peer,
            panel,
            rotation: Rotation::default(),
            touching: false,
            aim: Aim::default(),
            offset: 0.0,
            scroll: None,
        }
    }

    /// The mouse as a finger. Coordinates are fractions of the window.
    pub fn pointer(&mut self, layout: Layout, phase: Phase, x: f64, y: f64) {
        match phase {
            Phase::Down if layout.to_image(x, y, false).is_none() => return,
            Phase::Down => {
                self.end_scroll();
                self.touching = true;
                self.offset = self.aim.click((x, y), Instant::now());
            }
            _ if !self.touching => return,
            Phase::Move => self.aim.reset(),
            Phase::Up => self.touching = false,
        }
        let y = y + self.offset / layout.win_rows as f64;
        let Some(point) = layout.to_image(x, y, true) else { return };
        self.touch(FINGER, point, self.touching);
    }

    /// Tell clicks that did something from those that missed.
    pub fn screen_changed(&mut self) {
        self.aim.reset();
    }

    /// Phone images have no mouse device, so a wheel click becomes a short
    /// drag, as in the emulator's own window.
    pub fn wheel(&mut self, layout: Layout, x: f64, y: f64, dx: f64, dy: f64) {
        let Some(origin) = layout.to_image(x, y, false) else { return };
        if self.touching {
            return;
        }
        let from = self.scroll.as_ref().map_or(origin, |s| s.at);
        let to = (from.0 + dx * SCROLL_STEP, from.1 + dy * SCROLL_STEP);
        // Stay clear of the edges, where drags mean system gestures.
        let safe = |t: f64| (0.08..=0.92).contains(&t);
        let restart = self.scroll.as_ref().is_none_or(|s| s.origin != origin && !safe(to.1));
        if restart || !safe(to.0) || !safe(to.1) {
            self.end_scroll();
            // Begin on the side that leaves room to travel.
            let begin = |t: f64, d: f64| match d {
                d if d > 0.0 => t.clamp(0.1, 0.5),
                d if d < 0.0 => t.clamp(0.5, 0.9),
                _ => t.clamp(0.1, 0.9),
            };
            let start = (begin(origin.0, dx), begin(origin.1, dy));
            self.touch(SCROLL_FINGER, start, true);
            self.drag_to((start.0 + dx * SCROLL_STEP, start.1 + dy * SCROLL_STEP), origin);
        } else {
            self.drag_to(to, origin);
        }
    }

    fn drag_to(&mut self, at: (f64, f64), origin: (f64, f64)) {
        self.touch(SCROLL_FINGER, at, true);
        self.scroll = Some(Scroll { at, origin, release: Instant::now() + SCROLL_REST });
    }

    pub fn scroll_deadline(&self) -> Option<Instant> {
        self.scroll.as_ref().map(|s| s.release)
    }

    /// Never leave a finger on the glass.
    pub fn release(&mut self) {
        self.end_scroll();
        if std::mem::take(&mut self.touching) {
            self.touch(FINGER, (0.0, 0.0), false);
        }
    }

    pub fn end_scroll(&mut self) {
        if let Some(s) = self.scroll.take() {
            self.touch(SCROLL_FINGER, s.at, false);
        }
    }

    fn touch(&self, finger: i32, point: (f64, f64), pressed: bool) {
        let (x, y) = to_pixel(self.rotation.to_panel(point), self.panel);
        self.send(Event::TouchEvent(TouchEvent {
            touches: vec![Touch {
                x,
                y,
                identifier: finger,
                pressure: if pressed { 1024 } else { 0 },
                ..Default::default()
            }],
            display: 0,
        }));
    }

    pub fn press(&mut self, key: &str, mods: &[String]) {
        self.end_scroll();
        for m in mods {
            self.key(m, KeyEventType::Keydown);
        }
        self.key(key, KeyEventType::Keypress);
        for m in mods.iter().rev() {
            self.key(m, KeyEventType::Keyup);
        }
    }

    fn key(&self, key: &str, event: KeyEventType) {
        self.send(Event::KeyEvent(KeyboardEvent {
            event_type: event as i32,
            key: key.into(),
            ..Default::default()
        }));
    }

    /// Type short ASCII; paste the rest, as the emulated keyboard has neither
    /// other characters nor room for long bursts.
    pub fn text(&mut self, text: String) {
        self.end_scroll();
        if text.len() <= MAX_TYPED && text.bytes().all(|b| (32..127).contains(&b)) {
            return self.send(Event::KeyEvent(KeyboardEvent { text, ..Default::default() }));
        }
        let (mut client, events, peer) = (self.client.clone(), self.events.clone(), self.peer.clone());
        tokio::spawn(async move {
            if let Err(e) = client.set_clipboard(ClipData { text }).await {
                let message = format!("paste failed: {}", e.message());
                return peer.event("warn", map([("message", message.into())]));
            }
            // The guest applies the new clipboard asynchronously.
            sleep(Duration::from_millis(150)).await;
            for (key, event) in [
                ("Control", KeyEventType::Keydown),
                ("v", KeyEventType::Keypress),
                ("Control", KeyEventType::Keyup),
            ] {
                let event = KeyboardEvent { event_type: event as i32, key: key.into(), ..Default::default() };
                let _ = events.send(InputEvent { r#type: Some(Event::KeyEvent(event)) });
            }
        });
    }

    fn send(&self, event: Event) {
        // Fails only if the input call ended, which the main loop reports.
        let _ = self.events.send(InputEvent { r#type: Some(event) });
    }
}

pub async fn rotate(client: &mut Client) -> Result<()> {
    let target = PhysicalType::Rotation as i32;
    let query = PhysicalModelValue { target, ..Default::default() };
    let mut data = client.get_physical_model(query).await?.into_inner().value.unwrap_or_default().data;
    data.resize(3, 0.0);
    let upright = data[2].abs() < 45.0;
    data[2] = if upright { 90.0 } else { 0.0 };
    let value = Some(ParameterValue { data });
    client.set_physical_model(PhysicalModelValue { target, value, ..Default::default() }).await?;
    Ok(())
}
