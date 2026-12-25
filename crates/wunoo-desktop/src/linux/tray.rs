//! The status icon.

use ksni::{Tray, TrayMethods, menu::StandardItem};
use tokio::sync::mpsc::UnboundedSender;

use crate::app::{Action, Input};

pub struct Icon {
    tx: UnboundedSender<Input>,
    /// Name of the connected device, if any.
    pub device: Option<String>,
    pub battery: Option<u8>,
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
        [22, 44].map(|s| pixmap(s, self.device.is_some())).into()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        let title = match (&self.device, self.battery) {
            (Some(d), Some(b)) => format!("{d}, {b}%"),
            (Some(d), None) => d.clone(),
            _ => "No device connected".into(),
        };
        ksni::ToolTip { title, ..Default::default() }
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
        let on = self.device.is_some();
        let name = self.device.clone().unwrap_or_else(|| "phone".into());
        vec![
            item("Open Wunoo".into(), true, Action::Show),
            ksni::MenuItem::Separator,
            item(format!("Send files to {name}…"), on, Action::PickFiles),
            item(format!("Continue on {name}"), on, Action::ContinueThere { player: None }),
            item(format!("Ring {name}"), on, Action::Ring { peer: None }),
            ksni::MenuItem::Separator,
            item("Quit".into(), true, Action::Quit),
        ]
    }
}

pub async fn start(tx: UnboundedSender<Input>) -> anyhow::Result<ksni::Handle<Icon>> {
    Ok(Icon { tx, device: None, battery: None }.spawn().await?)
}
