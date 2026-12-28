//! The status icon.

use ksni::{Tray, TrayMethods, menu::{StandardItem, SubMenu}};
use tokio::sync::mpsc::UnboundedSender;

use crate::app::{Action, Input};
use wunoo_core::proto::MediaAction;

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
    /// Devices that see this screen.
    /// Those that see this screen, and those that see through the camera.
    pub shown: (Vec<String>, Vec<String>),
}

impl Icon {
    fn act(&self, a: Action) {
        let _ = self.tx.send(Input::Ui(a));
    }
}

/// Two overlapping slabs, the mark used everywhere in Wunoo.
fn pixmap(size: i32, connected: bool) -> ksni::Icon {
    let s = size as f32;
    let slab = |x: f32, y: f32, cx: f32, cy: f32, w: f32, h: f32, r: f32| -> f32 {
        let qx = (x - cx).abs() - w / 2.0 + r;
        let qy = (y - cy).abs() - h / 2.0 + r;
        let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
        (0.5 - d).clamp(0.0, 1.0)
    };
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
            let a = slab(x, y, s * 0.36, s * 0.42, s * 0.5, s * 0.66, s * 0.13);
            let b = slab(x, y, s * 0.66, s * 0.58, s * 0.5, s * 0.66, s * 0.13);
            // A gap keeps the two apart at small sizes.
            let gap = slab(x, y, s * 0.66, s * 0.58, s * 0.62, s * 0.78, s * 0.19);
            let a = a * (1.0 - gap);
            let alpha = a.max(b * if connected { 1.0 } else { 0.45 });
            data.extend_from_slice(&[(alpha * 255.0) as u8, 0xf4, 0xf5, 0xfb]);
        }
    }
    ksni::Icon { width: size, height: size, data }
}

impl Tray for Icon {
    fn id(&self) -> String {
        "wunoo".into()
    }
    fn title(&self) -> String {
        "Wunoo".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [22, 44].map(|s| pixmap(s, !self.devices.is_empty())).into()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        let mut lines: Vec<String> = self
            .devices
            .iter()
            .map(|(_, name, b)| b.map_or(name.clone(), |b| format!("{name}, {b}%")))
            .collect();
        lines.extend(self.playing.iter().filter(|p| p.playing).map(|p| format!("{} on {}", p.title, p.name)));
        let title = if lines.is_empty() { "No device connected".into() } else { lines.remove(0) };
        let description = lines.join("\n");
        ksni::ToolTip { title, description, ..Default::default() }
    }
    fn activate(&mut self, _: i32, _: i32) {
        self.act(Action::Show);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let item = |label: String, enabled: bool, a: Action| {
            StandardItem {
                label,
                enabled,
                activate: Box::new(move |t: &mut Self| t.act(a.clone())),
                ..Default::default()
            }
            .into()
        };
        let on = !self.devices.is_empty();
        // With several, the window asks which one.
        let (files, go) = match self.devices.as_slice() {
            [(_, name, _)] => (format!("Send files to {name}…"), format!("Continue on {name}")),
            _ => ("Send files…".into(), "Continue on…".into()),
        };
        let ring = SubMenu {
            label: "Ring".into(),
            enabled: on,
            submenu: self
                .devices
                .iter()
                .map(|(id, name, _)| item(name.clone(), true, Action::Ring { peer: Some(id.clone()) }))
                .collect(),
            ..Default::default()
        };
        let mut menu = vec![item("Open Wunoo".into(), true, Action::Show), ksni::MenuItem::Separator];
        let (screen, camera) = (&self.shown.0, &self.shown.1);
        let who = |all: &[String]| all.join(", ").replace('_', "__");
        if !screen.is_empty() {
            menu.push(item(format!("Stop showing this screen on {}", who(screen)), true, Action::StopShowing));
        }
        if !camera.is_empty() {
            menu.push(item(format!("Stop lending the camera to {}", who(camera)), true, Action::StopLending));
        }
        if !screen.is_empty() || !camera.is_empty() {
            menu.push(ksni::MenuItem::Separator);
        }
        for p in &self.playing {
            // An underscore would mark a shortcut key.
            let title: String = p.title.replace('_', "__").chars().take(48).collect();
            menu.push(
                SubMenu {
                    label: format!("{title}, {} {}", if p.playing { "on" } else { "paused on" }, p.name.replace('_', "__")),
                    submenu: vec![
                        item(
                            "Continue here".into(),
                            true,
                            Action::ContinueHere { from: p.on.clone(), player: Some(p.player.clone()) },
                        ),
                        item(
                            if p.playing { "Pause" } else { "Play" }.into(),
                            true,
                            Action::Media {
                                on: Some(p.on.clone()),
                                player: p.player.clone(),
                                action: MediaAction::PlayPause,
                            },
                        ),
                    ],
                    ..Default::default()
                }
                .into(),
            );
        }
        if !self.playing.is_empty() {
            menu.push(ksni::MenuItem::Separator);
        }
        menu.extend([
            item(files, on, Action::PickFiles { to: None }),
            item(go, on, Action::ContinueThere { player: None, to: None }),
            ring.into(),
            ksni::MenuItem::Separator,
            item("Quit".into(), true, Action::Quit),
        ]);
        menu
    }
}

pub async fn start(tx: UnboundedSender<Input>) -> anyhow::Result<ksni::Handle<Icon>> {
    Ok(Icon { tx, devices: vec![], playing: vec![], shown: Default::default() }.spawn().await?)
}
