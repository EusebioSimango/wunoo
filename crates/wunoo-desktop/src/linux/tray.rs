//! The status icon.

use ksni::{MenuItem, Tray, TrayMethods, menu::{StandardItem, SubMenu}};
use tokio::sync::mpsc::UnboundedSender;

use crate::{app::{Action, Input}, status::{Icon, Line, mark}};

pub type Handle = ksni::Handle<Icon>;

fn pixmap(size: i32, connected: bool) -> ksni::Icon {
    let data = mark(size, connected).into_iter().flat_map(|a| [(a * 255.0) as u8, 0xf4, 0xf5, 0xfb]).collect();
    ksni::Icon { width: size, height: size, data }
}

fn item(l: Line) -> MenuItem<Icon> {
    // An underscore would mark a shortcut key.
    let plain = |label: String| label.replace('_', "__");
    match l {
        Line::Between => MenuItem::Separator,
        Line::Do(label, enabled, a) => {
            StandardItem { label: plain(label), enabled, activate: Box::new(move |t: &mut Icon| t.act(a.clone())), ..Default::default() }.into()
        }
        Line::More(label, enabled, all) => {
            SubMenu { label: plain(label), enabled, submenu: all.into_iter().map(item).collect(), ..Default::default() }.into()
        }
    }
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
        let mut lines = self.about();
        let title = lines.remove(0);
        ksni::ToolTip { title, description: lines.join("\n"), ..Default::default() }
    }
    fn activate(&mut self, _: i32, _: i32) {
        self.act(Action::Show);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        Icon::menu(self).into_iter().map(item).collect()
    }
}

pub async fn start(tx: UnboundedSender<Input>) -> anyhow::Result<Handle> {
    Ok(Icon::new(tx).spawn().await?)
}
