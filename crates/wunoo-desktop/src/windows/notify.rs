//! Messages of Windows with buttons.

use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{
        ToastActivatedEventArgs, ToastDismissalReason, ToastDismissedEventArgs, ToastNotification, ToastNotificationManager,
        ToastNotificationPriority, ToastNotifier,
    },
    core::{HSTRING, IInspectable, Interface, Ref},
};

use super::{ID, install};
use crate::{app::Input, popup::Popup};

const GROUP: &str = "wunoo";
/// The button that is a click on the message itself.
const ITSELF: &str = "default";

pub struct Notifier {
    by: ToastNotifier,
    /// Windows only says what became of one while somebody has it. The numbers tell an old one from
    /// a new one with the same tag.
    shown: Arc<Mutex<Shown>>,
    tx: Mutex<UnboundedSender<Input>>,
}

#[derive(Default)]
struct Shown {
    all: HashMap<String, (u64, ToastNotification)>,
    count: u64,
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            // These are not allowed in it at all.
            c if c.is_control() && !matches!(c, '\n' | '\t') => {}
            '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

fn written(p: &Popup) -> String {
    let buttons: String = p
        .actions
        .iter()
        .filter(|(id, _)| id != ITSELF)
        .take(5)
        .map(|(id, label)| format!("<action activationType=\"foreground\" arguments=\"{}\" content=\"{}\"/>", escape(id), escape(label)))
        .collect();
    // Urgent ones stay until somebody has seen them. Windows allows that only if there is a button.
    let stays = if p.urgent && !buttons.is_empty() { " scenario=\"reminder\"" } else { "" };
    format!(
        "<toast launch=\"{ITSELF}\"{stays}><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual>\
         <actions>{buttons}</actions><audio silent=\"{}\"/></toast>",
        escape(&p.title), escape(&p.body), !p.urgent,
    )
}

/// Windows takes only so much as a name.
fn short(tag: &str) -> HSTRING {
    let mut h = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(tag, &mut h);
    HSTRING::from(format!("{:016x}", std::hash::Hasher::finish(&h)))
}

impl Notifier {
    pub async fn start(tx: UnboundedSender<Input>) -> Result<Arc<Self>> {
        install::name_messages().context("Windows does not know Wunoo")?;
        Ok(Arc::new(Self {
            by: ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(ID))?,
            shown: Arc::default(),
            tx: Mutex::new(tx),
        }))
    }

    pub async fn show(&self, p: Popup) -> Result<()> {
        let x = XmlDocument::new()?;
        x.LoadXml(&HSTRING::from(written(&p)))?;
        let t = ToastNotification::CreateToastNotification(&x)?;
        t.SetTag(&short(&p.tag))?;
        t.SetGroup(&HSTRING::from(GROUP))?;
        t.SetExpiresOnReboot(true)?;
        if p.urgent {
            t.SetPriority(ToastNotificationPriority::High)?;
        }
        let n = {
            let mut s = self.shown.lock();
            s.count += 1;
            s.count
        };
        // Whatever becomes of it ends it, unless there is a newer one by then.
        let ends = move |shown: &Mutex<Shown>, tag: &str| {
            let mut s = shown.lock();
            let this = s.all.get(tag).is_some_and(|a| a.0 == n);
            if this { s.all.remove(tag) } else { None }.is_some()
        };
        let (tx, shown, tag) = (Mutex::new(self.tx.lock().clone()), self.shown.clone(), p.tag.clone());
        t.Activated(&TypedEventHandler::new(move |_, a: Ref<IInspectable>| {
            let action = a.ok()?.cast::<ToastActivatedEventArgs>()?.Arguments()?.to_string();
            if ends(&shown, &tag) {
                let _ = tx.lock().send(Input::PopupAction { tag: tag.clone(), action });
            }
            Ok(())
        }))?;
        let (tx, shown, tag) = (Mutex::new(self.tx.lock().clone()), self.shown.clone(), p.tag.clone());
        t.Dismissed(&TypedEventHandler::new(move |_, a: Ref<ToastDismissedEventArgs>| {
            // It is still in the list of Windows after its time, and that is no decision.
            if a.ok()?.Reason()? == ToastDismissalReason::UserCanceled && ends(&shown, &tag) {
                let _ = tx.lock().send(Input::PopupDismissed { tag: tag.clone() });
            }
            Ok(())
        }))?;
        // First, or it would be forgotten if somebody is quick.
        self.shown.lock().all.insert(p.tag, (n, t.clone()));
        self.by.Show(&t)?;
        Ok(())
    }

    pub async fn close(&self, tag: &str) {
        let Some((_, t)) = self.shown.lock().all.remove(tag) else { return };
        take_away(&self.by, &t, tag);
        // Windows may only be about to show it.
        let (by, tag) = (self.by.clone(), tag.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            take_away(&by, &t, &tag);
        });
    }
}

/// From the screen, and from the list of what came.
fn take_away(by: &ToastNotifier, t: &ToastNotification, tag: &str) {
    let _ = by.Hide(t);
    let _ = ToastNotificationManager::History().and_then(|h| h.RemoveGroupedTagWithId(&short(tag), &HSTRING::from(GROUP), &HSTRING::from(ID)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatever_somebody_writes_can_be_shown() {
        let p = Popup {
            tag: "a".into(),
            title: "Tom & <Ann> \u{1}\"x\"".into(),
            body: "1 < 2\nnext 👍".into(),
            actions: vec![("default".into(), "Open".into()), ("reply \"a\"".into(), "Reply & <go>".into())],
            urgent: true,
            ..Default::default()
        };
        super::super::driver::keep_pictures_whole();
        let x = XmlDocument::new().unwrap();
        x.LoadXml(&HSTRING::from(written(&p))).unwrap();
        let all = x.GetElementsByTagName(&HSTRING::from("action")).unwrap();
        assert_eq!(all.Length().unwrap(), 1);
        let texts = x.GetElementsByTagName(&HSTRING::from("text")).unwrap();
        assert_eq!(texts.Item(0).unwrap().InnerText().unwrap(), "Tom & <Ann> \"x\"");
        assert_eq!(texts.Item(1).unwrap().InnerText().unwrap(), "1 < 2\nnext 👍");
    }
}
