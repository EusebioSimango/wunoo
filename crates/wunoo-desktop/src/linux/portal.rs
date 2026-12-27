//! With Wayland no program sees or does anything outside its own windows. The desktop itself does
//! it for those that somebody at the computer has allowed, through its portal.

use std::{
    collections::HashMap,
    os::fd::OwnedFd,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use zbus::{
    Connection, MatchRule, MessageStream,
    message::Type,
    zvariant::{self, DynamicType, OwnedObjectPath, OwnedValue, Value},
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const AT: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const SCREEN: &str = "org.freedesktop.portal.ScreenCast";
const HANDS: &str = "org.freedesktop.portal.RemoteDesktop";

const KEYBOARD: u32 = 1;
const POINTER: u32 = 2;
const MONITOR: u32 = 1;
/// The picture without the pointer, which comes along as it is.
const POINTER_APART: u32 = 4;
const POINTER_IN_IT: u32 = 2;
/// Until somebody takes it back in the settings of the desktop.
const FOR_GOOD: u32 = 2;

/// It only has to pass something on.
const PATIENCE: Duration = Duration::from_secs(2);

/// As the kernel calls them.
pub const LEFT: i32 = 0x110;
pub const RIGHT: i32 = 0x111;
pub const MIDDLE: i32 = 0x112;

type More = HashMap<&'static str, Value<'static>>;
type Said = HashMap<String, OwnedValue>;

/// One monitor, as the desktop gives it away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Monitor {
    /// Its number in PipeWire.
    pub node: u32,
    /// As the desktop counts, which may differ from the dots that it has.
    pub size: (i32, i32),
}

/// What somebody has allowed, for as long as this is there.
pub struct Allowed {
    bus: Connection,
    rt: Handle,
    path: OwnedObjectPath,
    pub monitor: Option<Monitor>,
    /// Whether it can be used.
    pub hands: bool,
    /// Whether this desktop can let it be used at all.
    could: bool,
    /// Whoever has this need not ask the next time. It changes with each time.
    again: Option<String>,
}

/// Whether only the desktop itself can do it.
pub fn is_needed() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

/// What spares the user the question the next time.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Again {
    screen: Option<String>,
    hands: Option<String>,
}

impl Again {
    fn path() -> PathBuf {
        crate::settings::data_dir().join("allowed.json")
    }

    fn load() -> Self {
        std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Only this user may read it: whoever has it can see and use the computer.
    fn save(&self) {
        let r = serde_json::to_vec(self).map_err(Into::into).and_then(|b| wunoo_core::identity::write_private(&Self::path(), &b));
        if let Err(e) = r {
            tracing::warn!("the desktop will ask again: {e:#}");
        }
    }
}

/// A monitor, and if the desktop can do that and whoever is asked wants it, pointer and keyboard.
/// `apart`: the pointer is not to be in the picture.
pub async fn screen(apart: bool) -> Result<Allowed> {
    let a = ask_for(Some(apart), Again::load().screen).await?;
    // Seen but not used may have been an oversight. So it is asked the next time, too.
    Again { screen: a.again.clone().filter(|_| a.hands || !a.could), ..Again::load() }.save();
    Ok(a)
}

/// Whether [`screen`] is going to ask somebody.
pub fn asks_for_screen() -> bool {
    is_needed() && Again::load().screen.is_none()
}

/// Only pointer and keyboard.
pub async fn hands() -> Result<Allowed> {
    let a = ask_for(None, Again::load().hands).await?;
    if !a.hands {
        return Err(Refused.into());
    }
    Again { hands: a.again.clone(), ..Again::load() }.save();
    Ok(a)
}

/// Somebody at the computer said no.
#[derive(Debug)]
pub struct Refused;
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("It was not allowed on that computer")
    }
}
impl std::error::Error for Refused {}

fn token() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("wunoo{}", N.fetch_add(1, Relaxed))
}

async fn number(bus: &Connection, interface: &str, name: &str) -> Option<u32> {
    let m = bus.call_method(Some(PORTAL), AT, Some("org.freedesktop.DBus.Properties"), "Get", &(interface, name)).await.ok()?;
    let v: OwnedValue = m.body().deserialize().ok()?;
    u32::try_from(&*v).ok()
}

/// A question that may be on the screen. It goes away if nobody waits for the answer any more.
struct Open<'a> {
    bus: &'a Connection,
    path: String,
    answered: bool,
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        if !self.answered {
            end(&Handle::current(), self.bus, std::mem::take(&mut self.path), REQUEST);
        }
    }
}

fn end(rt: &Handle, bus: &Connection, path: String, what: &'static str) {
    let bus = bus.clone();
    rt.spawn(async move { drop(bus.call_method(Some(PORTAL), path, Some(what), "Close", &()).await) });
}

/// Asks for something that somebody has to agree to first.
async fn ask<B: serde::Serialize + DynamicType>(bus: &Connection, interface: &str, method: &str, body: impl FnOnce(More) -> B) -> Result<Said> {
    let token = token();
    let me = bus.unique_name().context("not on the bus")?.trim_start_matches(':').replace('.', "_");
    let path = format!("{AT}/request/{me}/{token}");
    // Before it is asked, as the answer may come at once.
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(PORTAL)?.interface(REQUEST)?.member("Response")?.path(path.as_str())?.build();
    let mut answers = MessageStream::for_match_rule(rule, bus, Some(4)).await?;
    let body = body(More::from([("handle_token", token.into())]));
    let mut open = Open { bus, path, answered: false };
    bus.call_method(Some(PORTAL), AT, Some(interface), method, &body).await.with_context(|| format!("the desktop does not know {method}"))?;
    let m = answers.next().await.context("the desktop is gone")??;
    open.answered = true;
    let body = m.body();
    match body.deserialize::<(u32, Said)>()? {
        (0, said) => Ok(said),
        (1, _) => Err(Refused.into()),
        (n, _) => bail!("the desktop did not do it ({method}: {n})"),
    }
}

fn text(v: &OwnedValue) -> Option<String> {
    <&str>::try_from(&**v).ok().map(Into::into).or_else(|| zvariant::ObjectPath::try_from(&**v).ok().map(|p| p.to_string()))
}

/// Asks for a monitor (`screen`: whether the pointer should come apart from it), for pointer and
/// keyboard, or both. `again` is from the last time. This may take as long as somebody needs to
/// find a button.
async fn ask_for(screen: Option<bool>, again: Option<String>) -> Result<Allowed> {
    let bus = Connection::session().await?;
    // Not every desktop lets others use it.
    let hands = number(&bus, HANDS, "AvailableDeviceTypes").await.unwrap_or(0) & (KEYBOARD | POINTER);
    let through = if hands != 0 { HANDS } else { SCREEN };
    if screen.is_none() && hands == 0 {
        bail!("This desktop does not let other devices use it");
    }
    let monitors = number(&bus, SCREEN, "AvailableSourceTypes").await.unwrap_or(0) & MONITOR != 0;
    if screen.is_some() && !monitors {
        bail!("This desktop does not let programs show the screen");
    }
    let said = ask(&bus, through, "CreateSession", |mut more| {
        more.insert("session_handle_token", token().into());
        (more,)
    }).await?;
    let path = said.get("session_handle").and_then(text).context("no session")?;
    let path = OwnedObjectPath::try_from(path)?;
    let mut me = Allowed { bus, rt: Handle::current(), path: path.clone(), monitor: None, hands: false, could: hands != 0, again: None };
    // It is one of the two that remembers, see the description of the portal.
    let version = number(&me.bus, through, "version").await.unwrap_or(0);
    let remember = |more: &mut More| {
        if version >= if hands != 0 { 2 } else { 4 } {
            more.insert("persist_mode", FOR_GOOD.into());
            if let Some(t) = again.clone() {
                more.insert("restore_token", t.into());
            }
        }
    };
    if hands != 0 {
        ask(&me.bus, HANDS, "SelectDevices", |mut more| {
            more.insert("types", hands.into());
            remember(&mut more);
            (path.clone(), more)
        }).await?;
    }
    if let Some(apart) = screen {
        let can = number(&me.bus, SCREEN, "AvailableCursorModes").await.unwrap_or(0);
        ask(&me.bus, SCREEN, "SelectSources", |mut more| {
            more.insert("types", MONITOR.into());
            more.insert("multiple", false.into());
            let how = if apart { [POINTER_APART, POINTER_IN_IT] } else { [POINTER_IN_IT, POINTER_IN_IT] };
            if let Some(m) = how.into_iter().find(|m| can & m != 0) {
                more.insert("cursor_mode", m.into());
            }
            if hands == 0 {
                remember(&mut more);
            }
            (path.clone(), more)
        }).await?;
    }
    let said = ask(&me.bus, through, "Start", |more| (path, "", more)).await?;
    me.again = said.get("restore_token").and_then(text);
    me.hands = said.get("devices").and_then(|v| u32::try_from(&**v).ok()).unwrap_or(0) & POINTER != 0;
    if let Some(v) = said.get("streams") {
        let all: Vec<(u32, Said)> = v.try_clone()?.try_into()?;
        me.monitor = all.into_iter().next().map(|(node, more)| {
            let size = more.get("size").and_then(|v| <(i32, i32)>::try_from(v.try_clone().ok()?).ok()).unwrap_or_default();
            Monitor { node, size }
        });
    }
    if screen.is_some() && me.monitor.is_none() {
        bail!("no monitor was chosen");
    }
    Ok(me)
}

impl Allowed {
    /// Why it cannot be used, if that is so. For whoever sees it.
    pub fn only_seen(&self) -> Option<&'static str> {
        (!self.hands).then_some(if self.could {
            "It can be seen, but not used: that was not allowed on that computer"
        } else {
            "It can be seen, but not used: the desktop of that computer has no way for that"
        })
    }

    /// The way to PipeWire on which only this monitor is to be seen.
    pub async fn pipe(&self) -> Result<OwnedFd> {
        let m = self.bus.call_method(Some(PORTAL), AT, Some(SCREEN), "OpenPipeWireRemote", &(&self.path, More::new())).await?;
        let fd: zvariant::OwnedFd = m.body().deserialize()?;
        Ok(fd.into())
    }

    /// Is there until somebody ends it at the computer.
    pub fn over(&self) -> impl Future<Output = Result<()>> + Send + use<> {
        let (bus, path) = (self.bus.clone(), self.path.clone());
        async move {
            let rule = MatchRule::builder().msg_type(Type::Signal).sender(PORTAL)?.interface(SESSION)?.member("Closed")?.path(path)?.build();
            MessageStream::for_match_rule(rule, &bus, Some(1)).await?.next().await;
            Ok(())
        }
    }

    /// Not for the threads of the runtime itself. It waits until the portal has passed it on: what
    /// comes in there together is passed on in any order, and a letter would overtake its Ctrl.
    fn tell<B: serde::Serialize + DynamicType>(&self, what: &str, body: &B) -> Result<()> {
        let told = self.bus.call_method(Some(PORTAL), AT, Some(HANDS), what, body);
        match self.rt.block_on(async { tokio::time::timeout(PATIENCE, told).await }) {
            Ok(Ok(_)) => Ok(()),
            // Such as a key that no keyboard has. If all of it is over, the session says so.
            Ok(Err(zbus::Error::MethodError(name, why, _))) => {
                tracing::debug!("the desktop did not do it ({what}): {name}: {}", why.unwrap_or_default());
                Ok(())
            }
            Ok(Err(e)) => Err(e.into()),
            Err(_) => bail!("the desktop does not answer"),
        }
    }

    pub fn move_by(&self, dx: f64, dy: f64) -> Result<()> {
        self.tell("NotifyPointerMotion", &(&self.path, More::new(), dx, dy))
    }

    /// To a place on the monitor, from 0 to 1. `dots`: how many of them its picture has.
    pub fn move_to(&self, dots: (u16, u16), x: f32, y: f32) -> Result<()> {
        let m = self.monitor.context("no monitor")?;
        // GNOME wants dots of the picture, whatever the portal says about it.
        let (w, h) = if m.size.0 > 0 && m.size.1 > 0 && !is_gnome() { m.size } else { (dots.0.into(), dots.1.into()) };
        let at = |v: f32, size: i32| (f64::from(v) * f64::from(size)).min(f64::from(size) - 1.0);
        self.tell("NotifyPointerMotionAbsolute", &(&self.path, More::new(), m.node, at(x, w), at(y, h)))
    }

    /// `button` as the kernel counts them.
    pub fn button(&self, button: i32, down: bool) -> Result<()> {
        self.tell("NotifyPointerButton", &(&self.path, More::new(), button, u32::from(down)))
    }

    /// `across`: to the right, and otherwise down.
    pub fn wheel(&self, across: bool, clicks: i32) -> Result<()> {
        self.tell("NotifyPointerAxisDiscrete", &(&self.path, More::new(), u32::from(across), clicks))
    }

    /// As with fingers on a touchpad.
    pub fn scroll(&self, right: f64, down: f64) -> Result<()> {
        self.tell("NotifyPointerAxis", &(&self.path, More::new(), right, down))
    }

    /// `sym`: the number that X11 has for it.
    pub fn key(&self, sym: u32, down: bool) -> Result<()> {
        self.tell("NotifyKeyboardKeysym", &(&self.path, More::new(), sym as i32, u32::from(down)))
    }
}

pub fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d.eq_ignore_ascii_case("gnome")))
}

impl Drop for Allowed {
    fn drop(&mut self) {
        end(&self.rt, &self.bus, self.path.to_string(), SESSION);
    }
}
