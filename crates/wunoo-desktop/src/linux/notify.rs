//! Desktop notifications with buttons.

use std::collections::HashMap;

use anyhow::Result;
use futures_util::StreamExt;
use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use zbus::{Connection, proxy, zvariant::Value};

use crate::app::Input;

#[proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
    fn close_notification(&self, id: u32) -> zbus::Result<()>;
    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
}

#[derive(Default, Clone)]
pub struct Popup {
    /// Showing a popup with the same tag replaces the previous one.
    pub tag: String,
    pub title: String,
    pub body: String,
    /// (id, label); "default" is a click on the popup itself.
    pub actions: Vec<(String, String)>,
    pub icon: Option<Vec<u8>>,
    pub urgent: bool,
}

pub struct Notifier {
    proxy: NotificationsProxy<'static>,
    shown: Mutex<HashMap<String, u32>>,
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

impl Notifier {
    pub async fn start(tx: UnboundedSender<Input>) -> Result<std::sync::Arc<Self>> {
        let conn = Connection::session().await?;
        let proxy = NotificationsProxy::new(&conn).await?;
        let mut actions = proxy.receive_action_invoked().await?;
        let mut closed = proxy.receive_notification_closed().await?;
        let me = std::sync::Arc::new(Self { proxy, shown: Mutex::default() });
        let m = me.clone();
        tokio::spawn(async move {
            loop {
                let input = tokio::select! {
                    Some(a) = actions.next() => {
                        let Ok(a) = a.args() else { continue };
                        let Some(tag) = m.tag_of(a.id) else { continue };
                        Input::PopupAction { tag, action: a.action_key.clone() }
                    }
                    Some(c) = closed.next() => {
                        let Ok(c) = c.args() else { continue };
                        let Some(tag) = m.tag_of(c.id) else { continue };
                        m.shown.lock().remove(&tag);
                        // 2: dismissed by the user. Expiry is not a decision.
                        if c.reason != 2 { continue }
                        Input::PopupDismissed { tag }
                    }
                    else => break,
                };
                if tx.send(input).is_err() {
                    break;
                }
            }
        });
        Ok(me)
    }

    fn tag_of(&self, id: u32) -> Option<String> {
        self.shown.lock().iter().find(|(_, v)| **v == id).map(|(k, _)| k.clone())
    }

    pub async fn show(&self, p: Popup) -> Result<()> {
        let replaces = self.shown.lock().get(&p.tag).copied().unwrap_or(0);
        let mut hints: HashMap<&str, Value> = HashMap::new();
        hints.insert("desktop-entry", Value::from("wunoo"));
        if p.urgent {
            hints.insert("urgency", Value::from(2u8));
        }
        if let Some(img) = p.icon.as_deref().and_then(|b| image::load_from_memory(b).ok()) {
            let i = img.thumbnail(128, 128).to_rgba8();
            let (w, h) = (i.width() as i32, i.height() as i32);
            hints.insert("image-data", Value::from((w, h, w * 4, true, 8i32, 4i32, i.into_raw())));
        }
        let actions: Vec<&str> =
            p.actions.iter().flat_map(|(id, l)| [id.as_str(), l.as_str()]).collect();
        let id = self
            .proxy
            .notify("Wunoo", replaces, "wunoo", &p.title, &escape(&p.body), &actions, hints, if p.urgent { 0 } else { -1 })
            .await?;
        self.shown.lock().insert(p.tag, id);
        Ok(())
    }

    pub async fn close(&self, tag: &str) {
        let id = self.shown.lock().remove(tag);
        if let Some(id) = id {
            let _ = self.proxy.close_notification(id).await;
        }
    }
}
