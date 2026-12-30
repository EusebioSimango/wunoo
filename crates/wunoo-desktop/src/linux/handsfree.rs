//! Talking on this computer. To a phone, the computer is a Bluetooth hands-free unit:
//! when one connects during a call, the phone moves the sound to it, and when it leaves,
//! the phone takes the sound back. The sound system does the rest.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, bail};
use futures_util::StreamExt;
use tokio::{sync::watch, task::JoinHandle};
use zbus::{
    Connection, MatchRule, MessageStream,
    zvariant::{OwnedObjectPath, OwnedValue},
};
use wunoo_core::say;

use crate::view::Needs;

/// What a phone offers, and what this computer has to be.
pub(super) const PHONE: &str = "0000111f-0000-1000-8000-00805f9b34fb";
const UNIT: &str = "0000111e-0000-1000-8000-00805f9b34fb";
/// The other thing a phone offers: all else that sounds on it.
const MEDIA: &str = "0000110a-0000-1000-8000-00805f9b34fb";

pub(super) type Interfaces = HashMap<String, HashMap<String, OwnedValue>>;

struct Found {
    path: OwnedObjectPath,
    name: String,
    connected: bool,
}

pub(super) fn text(p: &HashMap<String, OwnedValue>, k: &str) -> String {
    p.get(k).and_then(|v| v.downcast_ref::<String>().ok()).unwrap_or_default()
}

pub(super) fn flag(p: &HashMap<String, OwnedValue>, k: &str) -> bool {
    p.get(k).and_then(|v| v.downcast_ref::<bool>().ok()).unwrap_or(false)
}

pub(super) fn offers(p: &HashMap<String, OwnedValue>, uuid: &str) -> bool {
    let list = p.get("UUIDs").and_then(|v| v.try_clone().ok()).and_then(|v| Vec::<String>::try_from(v).ok());
    list.is_some_and(|l| l.iter().any(|u| u == uuid))
}

/// The one called `name`, or the only one there is. People rename phones in one place
/// and not in the other.
fn pick(mut phones: Vec<Found>, name: &str) -> Result<Found> {
    if let Some(i) = phones.iter().position(|p| p.name.eq_ignore_ascii_case(name)) {
        return Ok(phones.swap_remove(i));
    }
    match phones.len() {
        1 => Ok(phones.remove(0)),
        0 => bail!(say!("Pair {} with this computer in the Bluetooth settings first, just once", name)),
        _ => {
            // The one in use is most likely the one meant.
            let mut near = phones.into_iter().filter(|p| p.connected);
            match (near.next(), near.next()) {
                (Some(p), None) => Ok(p),
                _ => bail!(say!("Several phones are paired by Bluetooth. Name the right one {} in the Bluetooth settings", name)),
            }
        }
    }
}

/// Why there is none is only for the log.
fn none(e: zbus::Error) -> anyhow::Error {
    tracing::debug!("no Bluetooth: {e}");
    anyhow!(say!("This computer has no Bluetooth"))
}

async fn find(bus: &Connection, name: &str) -> Result<Found> {
    let reply = bus
        .call_method(Some("org.bluez"), "/", Some("org.freedesktop.DBus.ObjectManager"), "GetManagedObjects", &())
        .await
        .map_err(none)?;
    let all: HashMap<OwnedObjectPath, Interfaces> = reply.body().deserialize()?;
    let mut phones = vec![];
    let (mut on, mut able) = (false, false);
    for (path, mut i) in all {
        if let Some(a) = i.get("org.bluez.Adapter1") {
            on |= flag(a, "Powered");
            able |= offers(a, UNIT);
        }
        if let Some(d) = i.remove("org.bluez.Device1")
            && flag(&d, "Paired")
            && offers(&d, PHONE)
        {
            phones.push(Found { path, name: text(&d, "Alias"), connected: flag(&d, "Connected") });
        }
    }
    if !on {
        bail!(say!("Turn on Bluetooth on this computer first"));
    }
    if !able {
        bail!(say!("The sound system of this computer cannot take calls. PipeWire can"));
    }
    pick(phones, name)
}

/// What is missing before calls on `phone` can be talked through here; `None` if nothing is.
pub async fn missing(phone: &str) -> Option<(String, Needs)> {
    let found = async { find(&Connection::system().await.map_err(none)?, phone).await };
    found.await.err().map(|e| (format!("{e:#}"), Needs::Bluetooth))
}

/// Nothing has to be, here.
pub async fn set_up() -> Result<()> {
    Ok(())
}

/// Opens the desktop's own settings, for sound or for Bluetooth.
pub fn open_settings(sound: bool) -> Result<()> {
    let known: [(&str, &[&str]); 5] = if sound {
        [
            ("gnome-control-center", &["sound"]),
            ("unity-control-center", &["sound"]),
            ("systemsettings", &["kcm_pulseaudio"]),
            ("cinnamon-settings", &["sound"]),
            ("pavucontrol", &[]),
        ]
    } else {
        [
            ("gnome-control-center", &["bluetooth"]),
            ("unity-control-center", &["bluetooth"]),
            ("systemsettings", &["kcm_bluetooth"]),
            ("blueman-manager", &[]),
            ("cinnamon-settings", &["blueberry"]),
        ]
    };
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    // On Unity both are often installed, and only its own works.
    let order = known.iter().filter(|k| desktop.contains("unity") && k.0.starts_with("unity")).chain(&known);
    for (program, args) in order {
        if let Ok(mut child) = std::process::Command::new(program).args(*args).spawn() {
            std::thread::spawn(move || child.wait());
            return Ok(());
        }
    }
    bail!(if sound { say!("Open the sound settings of this computer yourself") } else { say!("Open the Bluetooth settings of this computer yourself") })
}

/// One after the other: whoever answers here at once must not be overtaken by `leave`.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Takes no sound from `phone` any more: that of its media, of its calls, or both.
pub async fn leave(phone: &str, media: bool, calls: bool) {
    let _turn = TURN.lock().await;
    let Ok(bus) = Connection::system().await else { return };
    let Ok(found) = find(&bus, phone).await else { return };
    if !found.connected {
        return;
    }
    for profile in [media.then_some(MEDIA), calls.then_some(PHONE)].into_iter().flatten() {
        // Fails if that was not connected, which is just as well.
        let end = ask(&bus, &found, "DisconnectProfile", profile).await;
        tracing::debug!("{phone} keeps its sound ({}): {end:?}", if profile == MEDIA { "media" } else { "calls" });
    }
}

/// Whether no sound of `phone` can come here any more: it is out of reach, or Bluetooth is off.
pub async fn is_gone(phone: &str) -> bool {
    let Ok(bus) = Connection::system().await else { return true };
    find(&bus, phone).await.map_or(true, |f| !f.connected)
}

/// Whether `phone` is around, though it is not connected now. One that sleeps takes its time.
pub async fn answers(phone: &str) -> bool {
    let Ok(bus) = super::session::system().await else { return false };
    let Some(at) = find(&bus, phone).await.ok().and_then(|f| address(&f.path)) else { return false };
    for _ in 0..3 {
        if super::near::answers(at).await {
            return true;
        }
    }
    false
}

/// Tells when a phone may have connected or left; now, too. Until `tell` says it is enough.
pub async fn watch(tell: impl Fn() -> bool) -> Result<()> {
    let bus = Connection::system().await?;
    let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).sender("org.bluez")?.build();
    let mut news = MessageStream::for_match_rule(rule, &bus, None).await?;
    // The sound of media and of calls connect one after the other, and some time after the
    // phone itself does.
    let mut again: Vec<Instant> = vec![Instant::now()];
    loop {
        let next = again.iter().min().copied();
        let due = async {
            match next {
                Some(t) => tokio::time::sleep_until(t.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            m = news.next() => {
                let Some(m) = m else { bail!("the bus closed") };
                if matters(&m?) {
                    let now = Instant::now();
                    again = [100, 1000, 3000, 7000].map(|ms| now + Duration::from_millis(ms)).into();
                }
            }
            _ = due => {
                again.retain(|t| *t > Instant::now());
                if !tell() {
                    return Ok(());
                }
            }
        }
    }
}

/// A device that says it is connected or no longer is, or a new way for sound.
fn matters(m: &zbus::Message) -> bool {
    let body = m.body();
    match m.header().member().map(|n| n.as_str()) {
        Some("PropertiesChanged") => body
            .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
            .is_ok_and(|(of, now, _)| of == "org.bluez.Device1" && now.contains_key("Connected")),
        Some("InterfacesAdded") => body
            .deserialize::<(OwnedObjectPath, Interfaces)>()
            .is_ok_and(|(_, i)| i.contains_key("org.bluez.MediaTransport1")),
        _ => false,
    }
}

async fn ask(bus: &Connection, phone: &Found, method: &str, profile: &str) -> Result<()> {
    let from = Instant::now();
    loop {
        let body = (profile,);
        let call = bus.call_method(Some("org.bluez"), &phone.path, Some("org.bluez.Device1"), method, &body);
        // Some requests are never answered, and others wait for this one.
        let patience = Duration::from_secs(if method == "ConnectProfile" { 15 } else { 4 });
        match tokio::time::timeout(patience, call).await {
            Ok(Ok(_)) => {
                tracing::debug!("{method} of {} after {:?}", phone.name, from.elapsed());
                return Ok(());
            }
            Ok(Err(e)) => {
                let why = e.to_string();
                // The phone is just connecting by itself.
                let busy = why.contains("busy") && from.elapsed() < Duration::from_secs(15);
                // Bluetooth has just been turned on there, and not all of it is ready.
                let early = why.contains("refused") || why.contains("unavailable");
                if !busy && !(early && method == "ConnectProfile" && from.elapsed() < Duration::from_secs(3)) {
                    return Err(e.into());
                }
                tokio::time::sleep(Duration::from_millis(400)).await
            }
            Err(_) => bail!("no answer"),
        }
    }
}

/// Keeps a link to these phones while they are around, so that a call can come here at once;
/// one that is asleep takes half a minute to answer, or does not. The link itself carries
/// nothing, and is nothing a phone would send sound to.
pub async fn stay_near(mut phones: watch::Receiver<Vec<String>>) {
    // The radio belongs to the first instance.
    if std::env::var_os("WUNOO_HOME").is_some() {
        return;
    }
    let mut near: HashMap<String, JoinHandle<()>> = HashMap::new();
    loop {
        let names = phones.borrow_and_update().clone();
        near.retain(|n, task| {
            let stays = names.contains(n);
            if !stays {
                task.abort();
            }
            stays
        });
        for n in names {
            near.entry(n.clone()).or_insert_with(|| tokio::spawn(stay_near_one(n)));
        }
        if phones.changed().await.is_err() {
            return;
        }
    }
}

async fn stay_near_one(name: String) {
    let mut failed = 0;
    loop {
        let found = match Connection::system().await {
            Ok(bus) => find(&bus, &name).await.ok().and_then(|p| address(&p.path)),
            Err(_) => None,
        };
        let from = Instant::now();
        if let Some(to) = found {
            let (tx, rx) = tokio::sync::oneshot::channel();
            // Blocks for as long as it lasts, and must not hold up closing the app.
            std::thread::spawn(move || tx.send(link::hold(to)));
            let end = rx.await;
            tracing::debug!("link to {name} ended after {:?}: {end:?}", from.elapsed());
            // Phones close it when it was idle for half a minute.
            if matches!(end, Ok(Ok(()))) && from.elapsed() > Duration::from_secs(5) {
                failed = 0;
                continue;
            }
        }
        failed = (failed + 1).min(4);
        tokio::time::sleep(Duration::from_secs(8 << failed)).await;
    }
}

/// `/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF`, in the order the radio wants.
pub(super) fn address(path: &str) -> Option<[u8; 6]> {
    let bytes: Option<Vec<u8>> =
        path.rsplit_once("/dev_")?.1.split('_').rev().map(|b| u8::from_str_radix(b, 16).ok()).collect();
    bytes?.try_into().ok()
}

mod link {
    use std::{
        io,
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
    };

    #[repr(C)]
    struct Address {
        family: libc::sa_family_t,
        psm: u16,
        device: [u8; 6],
        cid: u16,
        kind: u8,
    }

    /// Every phone answers here: it is where one asks what it offers.
    const DISCOVERY: u16 = 1;

    /// Connects, and waits until the phone hangs up.
    pub fn hold(device: [u8; 6]) -> io::Result<()> {
        let ok = |r: isize| if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) };
        let to = Address {
            family: libc::AF_BLUETOOTH as _,
            psm: DISCOVERY.to_le(),
            device,
            cid: 0,
            kind: 0,
        };
        let wait = libc::timeval { tv_sec: 30, tv_usec: 0 };
        // SAFETY: plain system calls, on a descriptor owned here and with pointers to locals.
        unsafe {
            let fd = ok(libc::socket(libc::AF_BLUETOOTH, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) as isize)?;
            let fd = OwnedFd::from_raw_fd(fd as _);
            let size = size_of::<libc::timeval>() as _;
            ok(libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_SNDTIMEO, (&raw const wait).cast(), size) as _)?;
            ok(libc::connect(fd.as_raw_fd(), (&raw const to).cast(), size_of::<Address>() as _) as _)?;
            let mut buf = [0u8; 64];
            while ok(libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0))? > 0 {}
        }
        Ok(())
    }
}

/// Brings the sound of the call on `phone` here, or gives it back.
pub async fn talk(phone: &str, here: bool) -> Result<()> {
    let _turn = TURN.lock().await;
    switch(phone, here).await
}

async fn switch(phone: &str, here: bool) -> Result<()> {
    let bus = Connection::system().await.map_err(none)?;
    let found = find(&bus, phone).await?;
    let method = if here { "ConnectProfile" } else { "DisconnectProfile" };
    match ask(&bus, &found, method, PHONE).await {
        Ok(()) => Ok(()),
        Err(e) if here && e.to_string().contains("AlreadyConnected") => Ok(()),
        Err(e) if !here && e.to_string().contains("NotConnected") => Ok(()),
        Err(e) => {
            tracing::warn!("hands-free {method} failed: {e}");
            bail!(say!("{} did not answer by Bluetooth. Check that it is on there, and close by", phone))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_address() {
        let a = address("/org/bluez/hci0/dev_02_1A_2B_3C_4D_5E");
        assert_eq!(a, Some([0x5e, 0x4d, 0x3c, 0x2b, 0x1a, 0x02]));
        assert_eq!(address("/org/bluez/hci0"), None);
    }

    #[test]
    fn finds_the_phone_that_is_meant() {
        let phones = |names: &[&str]| {
            let one = |n: &&str| Found {
                path: OwnedObjectPath::default(),
                name: n.trim_end_matches('*').into(),
                connected: n.ends_with('*'),
            };
            names.iter().map(one).collect::<Vec<_>>()
        };
        assert_eq!(pick(phones(&["Old", "Pixel 9"]), "pixel 9").unwrap().name, "Pixel 9");
        assert_eq!(pick(phones(&["Renamed"]), "Pixel 9").unwrap().name, "Renamed");
        assert!(pick(phones(&["Old", "Older"]), "Pixel 9").is_err());
        assert_eq!(pick(phones(&["Old", "Renamed*"]), "Pixel 9").unwrap().name, "Renamed");
        assert_eq!(pick(phones(&["Old*", "Pixel 9"]), "Pixel 9").unwrap().name, "Pixel 9");
        assert!(pick(phones(&["Old*", "Older*"]), "Pixel 9").is_err());
        assert!(pick(phones(&[]), "Pixel 9").is_err());
    }
}
