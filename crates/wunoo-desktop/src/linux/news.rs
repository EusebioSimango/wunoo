//! What the programs here tell whoever sits at this computer, for the other devices while nobody
//! does.
//!
//! The desktop lets programs of the same user listen in on that. Wunoo only does while another
//! device wants to know.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use futures_util::StreamExt;
use image::RgbaImage;
use tokio::sync::mpsc::UnboundedSender;
use wunoo_core::Notification;
use zbus::{
    Connection, MatchRule, Message, MessageStream,
    fdo::MonitoringProxy,
    message::Type,
    zvariant::{OwnedValue, Value},
};

use super::programs;
use crate::app::Input;

pub enum News {
    Posted(Notification),
    /// The one with this key.
    Gone(String),
    /// Somebody is here again, and sees all of it here.
    Back,
}

/// Most programs use the first of these, those made with GTK the second.
const COMMON: &str = "org.freedesktop.Notifications";
const GTK: &str = "org.gtk.Notifications";
const GTK_PATH: &str = "/org/gtk/Notifications";

const RULES: [&str; 4] = [
    "type='method_call',interface='org.freedesktop.Notifications',member='Notify'",
    // Which number it got.
    "type='method_return',sender='org.freedesktop.Notifications'",
    "type='signal',interface='org.freedesktop.Notifications',member='NotificationClosed'",
    "type='method_call',interface='org.gtk.Notifications'",
];

/// Nobody is here if nobody has touched anything for that long. Whoever only reads hears of it twice.
const AWAY: Duration = Duration::from_secs(120);
/// How often to look whether somebody is back.
const LOOK: Duration = Duration::from_secs(4);
/// More than that in a minute is not meant to be read.
const MANY: usize = 30;
/// With a picture in it that takes longer to unpack than it is worth.
const LARGE: usize = 1 << 20;
const PICTURE: u32 = 96;

/// The program's name, the number of the one it replaces, its picture, the title, the text, the
/// buttons, more about it, and for how long.
type Notify = (String, u32, String, String, String, Vec<String>, HashMap<String, OwnedValue>, i32);

/// Tells of what comes in while nobody is here. `locked` is known from elsewhere.
pub async fn listen(tx: UnboundedSender<Input>, locked: Arc<AtomicBool>) -> Result<()> {
    let bus = Connection::session().await?;
    let ask = Connection::session().await?;
    let mut all = MessageStream::from(&bus);
    let rules = RULES.iter().map(|r| MatchRule::try_from(*r)).collect::<Result<Vec<_>, _>>()?;
    MonitoringProxy::new(&bus).await?.become_monitor(&rules, 0).await.context("nobody may listen")?;
    // What has no number yet, by who said it and in which message.
    let mut waiting: HashMap<(String, u32), Notification> = HashMap::new();
    let mut told: HashSet<String> = HashSet::new();
    let mut last: VecDeque<Instant> = VecDeque::new();
    let mut look = tokio::time::interval(LOOK);
    loop {
        let m = tokio::select! {
            m = all.next() => m.context("the session is over")??,
            _ = look.tick(), if !told.is_empty() => {
                if touched(&ask, &locked).await {
                    told.clear();
                    if tx.send(Input::News(News::Back)).is_err() {
                        return Ok(());
                    }
                }
                continue;
            }
        };
        let news = match heard(&m, &mut waiting) {
            Some(News::Posted(mut n)) => {
                while last.front().is_some_and(|t| t.elapsed() > Duration::from_secs(60)) {
                    last.pop_front();
                }
                if last.len() >= MANY {
                    continue;
                }
                if away(&ask, &locked).await {
                    last.push_back(Instant::now());
                    // Once is enough for one that only changes.
                    n.silent |= !told.insert(n.key.clone());
                    News::Posted(n)
                } else if told.remove(&n.key) {
                    // An old one that says something new, which is seen here now.
                    News::Gone(n.key)
                } else {
                    continue;
                }
            }
            Some(News::Gone(key)) if told.remove(&key) => News::Gone(key),
            _ => continue,
        };
        if tx.send(Input::News(news)).is_err() {
            return Ok(());
        }
    }
}

async fn away(bus: &Connection, locked: &AtomicBool) -> bool {
    locked.load(Relaxed) || untouched(bus).await.is_some_and(|t| t >= AWAY)
}

/// Since the last look.
async fn touched(bus: &Connection, locked: &AtomicBool) -> bool {
    !locked.load(Relaxed) && untouched(bus).await.is_none_or(|t| t < LOOK * 2)
}

/// Who knows about it.
pub type Desk = Connection;

pub async fn desk() -> Option<Desk> {
    Connection::session().await.ok()
}

/// For how long, if this desktop says so.
pub async fn untouched(bus: &Connection) -> Option<Duration> {
    let gnome = "org.gnome.Mutter.IdleMonitor";
    let said = bus.call_method(Some(gnome), "/org/gnome/Mutter/IdleMonitor/Core", Some(gnome), "GetIdletime", &()).await;
    if let Some(ms) = said.ok().and_then(|m| m.body().deserialize::<u64>().ok()) {
        return Some(Duration::from_millis(ms));
    }
    tokio::task::spawn_blocking(by_display).await.ok().flatten()
}

fn by_display() -> Option<Duration> {
    use x11rb::{connection::Connection as _, protocol::screensaver::ConnectionExt as _};
    // What a display inside another one knows is only half of it.
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return None;
    }
    let (c, screen) = x11rb::connect(None).ok()?;
    let i = c.screensaver_query_info(c.setup().roots[screen].root).ok()?.reply().ok()?;
    Some(Duration::from_millis(i.ms_since_user_input.into()))
}

/// What a message is about, if it is about any of this.
fn heard(m: &Message, waiting: &mut HashMap<(String, u32), Notification>) -> Option<News> {
    let h = m.header();
    let (interface, member) = (h.interface().map(|i| i.as_str()), h.member().map(|n| n.as_str()));
    match (h.message_type(), interface, member) {
        (Type::MethodCall, Some(COMMON), Some("Notify")) => {
            let n = common(m)?;
            if waiting.len() > MANY {
                waiting.clear();
            }
            waiting.insert((h.sender()?.to_string(), m.primary_header().serial_num().get()), n);
            None
        }
        (Type::MethodReturn, ..) => {
            let mut n = waiting.remove(&(h.destination()?.to_string(), h.reply_serial()?.get()))?;
            n.key = format!("n{}", m.body().deserialize::<u32>().ok()?);
            Some(News::Posted(n))
        }
        (Type::Signal, Some(COMMON), Some("NotificationClosed")) => {
            let (id, why) = m.body().deserialize::<(u32, u32)>().ok()?;
            // 1: its time was up, and nobody has seen it.
            (why != 1).then(|| News::Gone(format!("n{id}")))
        }
        (Type::MethodCall, Some(GTK), Some("AddNotification")) => {
            let body = m.body();
            let (app, id, more) = body.deserialize::<(String, String, HashMap<String, OwnedValue>)>().ok()?;
            Some(News::Posted(gtk(&app, &id, &more)?))
        }
        (Type::MethodCall, Some(GTK), Some("RemoveNotification")) => {
            let (app, id) = m.body().deserialize::<(String, String)>().ok()?;
            Some(News::Gone(format!("g{app}|{id}")))
        }
        _ => None,
    }
}

fn word(v: Option<&OwnedValue>) -> Option<&str> {
    v.and_then(|v| <&str>::try_from(&**v).ok()).filter(|w| !w.is_empty())
}

fn common(m: &Message) -> Option<Notification> {
    let body = m.body();
    if body.len() > LARGE {
        let (app, _, picture, title, text) = body.deserialize_unchecked::<(String, u32, String, String, String)>().ok()?;
        return about(&app, &title, &text, "", programs::picture_of(&picture));
    }
    let (app, _, picture, title, text, _, more, _) = body.deserialize::<Notify>().ok()?;
    let yes = |k: &str| more.get(k).is_some_and(|v| bool::try_from(&**v).unwrap_or(false));
    // How loud it is, how far something has got, and what is not worth to be kept.
    if ["value", "synchronous", "x-canonical-private-synchronous"].iter().any(|k| more.contains_key(*k)) || yes("transient") {
        return None;
    }
    let entry = word(more.get("desktop-entry")).unwrap_or_default();
    if app == "Wunoo" || entry == "wunoo" {
        return None;
    }
    let dots = ["image-data", "image_data", "icon_data"].iter().find_map(|k| more.get(*k)).and_then(dots);
    let named = || ["image-path", "image_path"].iter().find_map(|k| word(more.get(*k))).or(Some(picture.as_str())).filter(|p| !p.is_empty());
    let picture = dots.and_then(|d| programs::packed(&d)).or_else(|| programs::picture_of(named()?));
    let mut n = about(&app, &title, &text, entry, picture)?;
    n.silent = more.get("urgency").is_some_and(|v| u8::try_from(&**v).is_ok_and(|u| u == 0));
    Some(n)
}

/// `picture`: its own, if it has one. Otherwise it is that of the program.
fn about(app: &str, title: &str, text: &str, entry: &str, picture: Option<Vec<u8>>) -> Option<Notification> {
    let program = if entry.is_empty() { None } else { programs::find(&format!("{}.desktop", entry.trim_end_matches(".desktop"))) };
    // Browsers say first which page it is from.
    let (from, text) = match text.strip_prefix("<a ").and_then(|t| t.split_once("</a>\n")) {
        Some((link, rest)) => (link.split_once('>').map(|l| l.1), rest.trim_start()),
        None => (None, text),
    };
    let (title, text) = (untagged(title), untagged(text));
    if title.is_empty() && text.is_empty() {
        return None;
    }
    let name = from.map(untagged).or_else(|| program.as_ref().map(|p| p.name.clone()));
    Some(Notification {
        app_id: entry.into(),
        // That one is only how somebody said it.
        app: name.unwrap_or_else(|| if app == "notify-send" { String::new() } else { capital(app) }),
        title,
        text,
        time_ms: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
        icon: picture.or_else(|| program.as_ref().and_then(|p| p.picture())),
        ..Default::default()
    })
}

fn gtk(app: &str, id: &str, more: &HashMap<String, OwnedValue>) -> Option<Notification> {
    if app.starts_with("app.wunoo") {
        return None;
    }
    let mut n = about("", word(more.get("title"))?, word(more.get("body")).unwrap_or_default(), app, None)?;
    n.key = format!("g{app}|{id}");
    n.silent = word(more.get("priority")) == Some("low");
    Some(n)
}

/// A picture as it is: how wide and high, how long its lines are, whether one can see through it,
/// and the dots.
fn dots(v: &OwnedValue) -> Option<RgbaImage> {
    let v = Value::from(v.try_clone().ok()?);
    let (wide, high, line, clear, bits, colours, data) = <(i32, i32, i32, bool, i32, i32, Vec<u8>)>::try_from(v).ok()?;
    let (w, h, line, each) = (usize::try_from(wide).ok()?, usize::try_from(high).ok()?, usize::try_from(line).ok()?, if clear { 4 } else { 3 });
    if bits != 8 || colours != each as i32 || w == 0 || h == 0 || line < w * each || data.len() < line * (h - 1) + w * each {
        return None;
    }
    let mut all = Vec::with_capacity(w * h * 4);
    for row in data.chunks(line).take(h) {
        for d in row[..w * each].chunks_exact(each) {
            all.extend_from_slice(&[d[0], d[1], d[2], if clear { d[3] } else { 255 }]);
        }
    }
    let whole = RgbaImage::from_raw(w as u32, h as u32, all)?;
    let k = (PICTURE as f32 / w.max(h) as f32).min(1.0);
    let to = |n: usize| ((n as f32 * k).round() as u32).max(1);
    Some(image::imageops::thumbnail(&whole, to(w), to(h)))
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Without what makes parts of it bold, or a link.
fn untagged(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tag = rest[i + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/');
        match rest[i..].find('>').filter(|_| tag) {
            Some(end) => rest = &rest[i + end + 1..],
            None => {
                out.push('<');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    for (sign, is) in [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&#39;", "'"), ("&amp;", "&")] {
        out = out.replace(sign, is);
    }
    out.trim().to_string()
}

/// Somebody has dealt with it elsewhere.
pub async fn close(key: String) -> Result<()> {
    let bus = Connection::session().await?;
    if let Some(id) = key.strip_prefix('n').and_then(|n| n.parse::<u32>().ok()) {
        bus.call_method(Some(COMMON), "/org/freedesktop/Notifications", Some(COMMON), "CloseNotification", &id).await?;
    } else if let Some((app, id)) = key.strip_prefix('g').and_then(|k| k.split_once('|')) {
        bus.call_method(Some(GTK), GTK_PATH, Some(GTK), "RemoveNotification", &(app, id)).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notify(app: &str, title: &str, text: &str, more: HashMap<&str, Value<'_>>) -> Message {
        Message::method_call("/org/freedesktop/Notifications", "Notify").unwrap().sender(":1.7").unwrap().interface(COMMON).unwrap()
            .build(&(app, 0u32, "", title, text, &[] as &[&str], more, -1i32)).unwrap()
    }

    #[test]
    fn understands_programs() {
        let n = common(&notify("slack", "Ana &amp; Bento", "It is <b>done</b>, 3 < 4", HashMap::new())).unwrap();
        assert_eq!((n.app.as_str(), n.title.as_str(), n.text.as_str(), n.silent), ("Slack", "Ana & Bento", "It is done, 3 < 4", false));
        // A page in a browser.
        let n = common(&notify("Google Chrome", "Ana", "<a href=\"https://mail.example/\">mail.example</a>\n\nHello", HashMap::new())).unwrap();
        assert_eq!((n.app.as_str(), n.text.as_str()), ("mail.example", "Hello"));
        assert!(common(&notify("notify-send", "Done", "", HashMap::from([("urgency", Value::from(0u8))]))).unwrap().silent);
        for more in [("value", Value::from(40i32)), ("transient", Value::from(true)), ("desktop-entry", Value::from("wunoo"))] {
            assert!(common(&notify("x", "Volume", "", HashMap::from([more]))).is_none());
        }
        assert!(common(&notify("x", "", " ", HashMap::new())).is_none());
    }

    #[test]
    fn takes_its_picture() {
        // Two lines of two dots, and what fills up each line.
        let data: Vec<u8> = vec![255, 0, 0, 0, 255, 0, 9, 9, 0, 0, 255, 255, 255, 255];
        let more = HashMap::from([("image-data", Value::from((2i32, 2i32, 8i32, false, 8i32, 3i32, data)))]);
        let n = common(&notify("x", "A picture", "", more)).unwrap();
        let p = image::load_from_memory(&n.icon.unwrap()).unwrap().to_rgba8();
        assert_eq!(p.into_raw(), [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]);
        // One that takes too long to unpack is left out, not the rest.
        let more = HashMap::from([("image-data", Value::from((600i32, 600i32, 2400i32, true, 8i32, 4i32, vec![7u8; 1_440_000])))]);
        let n = common(&notify("x", "Large", "Text", more)).unwrap();
        assert_eq!((n.title.as_str(), n.text.as_str(), n.icon), ("Large", "Text", None));
    }

    #[test]
    fn knows_which_one_it_was() {
        let (mut waiting, m) = (HashMap::new(), notify("x", "Hello", "", HashMap::new()));
        assert!(heard(&m, &mut waiting).is_none());
        let back = Message::method_return(&m.header()).unwrap().build(&41u32).unwrap();
        let Some(News::Posted(n)) = heard(&back, &mut waiting) else { panic!("not known again") };
        assert_eq!(n.key, "n41");
        let closed = |why: u32| Message::signal("/org/freedesktop/Notifications", COMMON, "NotificationClosed").unwrap().build(&(41u32, why)).unwrap();
        assert!(matches!(heard(&closed(2), &mut waiting), Some(News::Gone(k)) if k == "n41"));
        assert!(heard(&closed(1), &mut waiting).is_none());
        let more = HashMap::from([("title", Value::from("Alarm")), ("body", Value::from("Tea"))]);
        let m = Message::method_call(GTK_PATH, "AddNotification").unwrap().interface(GTK).unwrap().build(&("org.gnome.clocks", "7", more)).unwrap();
        assert!(matches!(heard(&m, &mut waiting), Some(News::Posted(n)) if n.key == "gorg.gnome.clocks|7" && n.title == "Alarm" && n.text == "Tea"));
    }
}
