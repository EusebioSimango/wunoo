//! What the status icon looks like and offers, on every system.

use tokio::sync::mpsc::UnboundedSender;
use wunoo_core::proto::MediaAction;
use wunoo_core::say;

use crate::app::{Action, Input};

/// What a connected device is playing, or has paused.
#[derive(Clone, PartialEq)]
pub struct Playing {
    pub on: String,
    pub name: String,
    pub player: String,
    pub title: String,
    pub playing: bool,
}

pub struct Icon {
    tx: UnboundedSender<Input>,
    /// Id, name and battery of every connected device.
    pub devices: Vec<(String, String, Option<u8>)>,
    pub playing: Vec<Playing>,
    /// Those that see this screen, and those that see through the camera.
    pub shown: (Vec<String>, Vec<String>),
}

/// A line of its menu.
pub enum Line {
    /// What it says, whether it can be chosen, and what it does.
    Do(String, bool, Action),
    More(String, bool, Vec<Line>),
    Between,
}

/// Two overlapping slabs, the mark used everywhere in Wunoo: how much of each dot is covered.
pub fn mark(size: i32, connected: bool) -> Vec<f32> {
    let s = size as f32;
    let slab = |x: f32, y: f32, cx: f32, cy: f32, w: f32, h: f32, r: f32| -> f32 {
        let qx = (x - cx).abs() - w / 2.0 + r;
        let qy = (y - cy).abs() - h / 2.0 + r;
        let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
        (0.5 - d).clamp(0.0, 1.0)
    };
    let mut all = Vec::with_capacity((size * size) as usize);
    for py in 0..size {
        for px in 0..size {
            let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
            let a = slab(x, y, s * 0.36, s * 0.42, s * 0.5, s * 0.66, s * 0.13);
            let b = slab(x, y, s * 0.66, s * 0.58, s * 0.5, s * 0.66, s * 0.13);
            // A gap keeps the two apart at small sizes.
            let gap = slab(x, y, s * 0.66, s * 0.58, s * 0.62, s * 0.78, s * 0.19);
            all.push((a * (1.0 - gap)).max(b * if connected { 1.0 } else { 0.45 }));
        }
    }
    all
}

impl Icon {
    pub fn new(tx: UnboundedSender<Input>) -> Self {
        Self { tx, devices: vec![], playing: vec![], shown: Default::default() }
    }

    pub fn act(&self, a: Action) {
        let _ = self.tx.send(Input::Ui(a));
    }

    /// What there is to say without opening anything, the most important line first.
    pub fn about(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.devices.iter().map(|(_, name, b)| b.map_or(name.clone(), |b| format!("{name}, {b}%"))).collect();
        lines.extend(self.playing.iter().filter(|p| p.playing).map(|p| say!("{} on {}", p.title, p.name)));
        if lines.is_empty() {
            lines.push(say!("No device connected"));
        }
        lines
    }

    pub fn menu(&self) -> Vec<Line> {
        let on = !self.devices.is_empty();
        // With several, the window asks which one.
        let (files, go) = match self.devices.as_slice() {
            [(_, name, _)] => (say!("Send files to {}…", name), say!("Continue on {}", name)),
            _ => (say!("Send files…"), say!("Continue on…")),
        };
        let ring = self.devices.iter().map(|(id, name, _)| Line::Do(name.clone(), true, Action::Ring { peer: Some(id.clone()) })).collect();
        let mut menu = vec![Line::Do(say!("Open Wunoo"), true, Action::Show), Line::Between];
        let (screen, camera) = (&self.shown.0, &self.shown.1);
        if !screen.is_empty() {
            menu.push(Line::Do(say!("Stop showing this screen on {}", screen.join(", ")), true, Action::StopShowing));
        }
        if !camera.is_empty() {
            menu.push(Line::Do(say!("Stop lending the camera to {}", camera.join(", ")), true, Action::StopLending));
        }
        if !screen.is_empty() || !camera.is_empty() {
            menu.push(Line::Between);
        }
        for p in &self.playing {
            let title: String = p.title.chars().take(48).collect();
            let here = Action::ContinueHere { from: p.on.clone(), player: Some(p.player.clone()) };
            let turn = Action::Media { on: Some(p.on.clone()), player: p.player.clone(), action: MediaAction::PlayPause };
            menu.push(Line::More(
                if p.playing { say!("{}, on {}", title, p.name) } else { say!("{}, paused on {}", title, p.name) },
                true,
                vec![Line::Do(say!("Continue here"), true, here), Line::Do(if p.playing { say!("Pause") } else { say!("Play") }, true, turn)],
            ));
        }
        if !self.playing.is_empty() {
            menu.push(Line::Between);
        }
        menu.extend([
            Line::Do(files, on, Action::PickFiles { to: None }),
            Line::Do(go, on, Action::ContinueThere { player: None, to: None }),
            Line::More(say!("Ring"), on, ring),
            Line::Between,
            Line::Do(say!("Quit"), true, Action::Quit),
        ]);
        menu
    }
}
