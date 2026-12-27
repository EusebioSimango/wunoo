//! What the Wi-Fi radio of this computer does besides carrying what goes to other devices.
//!
//! It may look for networks. For that it leaves its channel, again and again for seconds, and all
//! that is on its way waits until it is back: a picture of a screen takes 100 ms or 300 instead of
//! five. The settings of a desktop look every few seconds for as long as their page for Wi-Fi is
//! open, which is easily forgotten behind another window.
//!
//! And it may sleep to save power, between one beat of its network and the next, which is a tenth
//! of a second. Most Linux desktops let it. Good ones are awake as soon as there is something to
//! do. Others miss that there is, many times a minute, however much goes back and forth.

use std::{
    collections::HashMap,
    ffi::CString,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use tokio::process::Command;
use zbus::{
    Connection, MatchRule, MessageStream, Proxy,
    fdo::DBusProxy,
    message::Type,
    proxy::MethodFlags,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

use super::session;

const MANAGER: &str = "org.freedesktop.NetworkManager";
const RADIO: &str = "org.freedesktop.NetworkManager.Device.Wireless";
/// Those of GNOME.
const SETTINGS: &str = "org.gnome.Settings";

/// No further apart than this, they come from a list of networks that is open somewhere. GNOME
/// looks again after 15 seconds, KDE after 10. By itself a computer hardly ever does.
const OFTEN: Duration = Duration::from_secs(20);
/// Somebody may only have had a short look at that list.
const MANY: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Who {
    Settings,
    Somebody,
}

/// Whether what a link goes through is a radio, by its name.
pub fn is_one(interface: &str) -> bool {
    Path::new("/sys/class/net").join(interface).join("phy80211").exists()
}

/// Whether there was a search just now, or may be the next one of a row soon.
pub async fn searches(interface: &str) -> bool {
    let last = async {
        let bus = session::system().await.ok()?;
        let manager = Proxy::new(&bus, MANAGER, "/org/freedesktop/NetworkManager", MANAGER).await.ok()?;
        last(&bus, &manager.call("GetDeviceByIpIface", &interface).await.ok()?).await
    };
    last.await.is_some_and(|at| at.elapsed() <= OFTEN)
}

/// The first radio that there is.
pub fn any() -> Option<String> {
    std::fs::read_dir("/sys/class/net").ok()?.flatten().filter_map(|d| d.file_name().into_string().ok()).find(|n| is_one(n))
}

/// Searches that follow each other closely.
#[derive(Default)]
struct Row {
    last: Option<Instant>,
    many: usize,
}

impl Row {
    fn add(&mut self, at: Instant) {
        let goes_on = self.last.is_some_and(|l| at.saturating_duration_since(l) <= OFTEN);
        self.many = if goes_on { self.many + 1 } else { 1 };
        self.last = Some(at);
    }

    /// If the settings are open there is not much doubt.
    fn is_long(&self, settings: bool) -> bool {
        self.many >= if settings { 2 } else { MANY }
    }
}

/// Tells who does it as soon as that is sure, and `None` when it has ended. Goes on until `tell`
/// says that nobody wants to know any more.
pub async fn watch(interface: &str, tell: impl Fn(Option<Who>) -> bool) -> Result<()> {
    let bus = session::system().await?;
    let manager = Proxy::new(&bus, MANAGER, "/org/freedesktop/NetworkManager", MANAGER).await?;
    let device: OwnedObjectPath = manager.call("GetDeviceByIpIface", &interface).await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(MANAGER)?
        .path(&device)?
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .arg(0, RADIO)?
        .build();
    let mut changes = MessageStream::for_match_rule(rule, &bus, None).await?;
    let mut row = Row::default();
    // The first of them was before anybody listened.
    if let Some(at) = last(&bus, &device).await {
        row.add(at);
    }
    let mut told = None;
    loop {
        let ends = row.last.unwrap_or_else(Instant::now) + OFTEN;
        let change = tokio::select! {
            c = changes.next() => c.context("NetworkManager is gone")??,
            () = tokio::time::sleep_until(ends.into()), if told.is_some() => {
                told = None;
                if !tell(None) {
                    return Ok(());
                }
                continue;
            }
        };
        let (_, now, _): (String, HashMap<String, OwnedValue>, Vec<String>) = change.body().deserialize()?;
        if !now.contains_key("LastScan") {
            continue;
        }
        row.add(Instant::now());
        let settings = settings_are_open().await;
        tracing::debug!(settings, in_a_row = row.many, "a search for networks holds up what is on its way");
        let who = if settings { Who::Settings } else { Who::Somebody };
        if row.is_long(settings) && told != Some(who) {
            told = Some(who);
            if !tell(told) {
                return Ok(());
            }
        }
    }
}

/// When the last search was over.
async fn last(bus: &Connection, device: &OwnedObjectPath) -> Option<Instant> {
    let radio = Proxy::new(bus, MANAGER, device, RADIO).await.ok()?;
    // By a clock that goes on while the computer sleeps. There was none yet if it is negative.
    let at = u64::try_from(radio.get_property::<i64>("LastScan").await.ok()?).ok()?;
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: fills in what is given.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) } != 0 {
        return None;
    }
    let ago = (now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000).checked_sub(at)?;
    Instant::now().checked_sub(Duration::from_millis(ago))
}

async fn settings_are_open() -> bool {
    let asked = async {
        let bus = Connection::session().await?;
        anyhow::Ok(DBusProxy::new(&bus).await?.name_has_owner(SETTINGS.try_into()?).await?)
    };
    asked.await.unwrap_or(false)
}

/// As if somebody had closed their window.
pub async fn close_settings() -> Result<()> {
    let bus = Connection::session().await?;
    let app = Proxy::new(&bus, SETTINGS, "/org/gnome/Settings", "org.freedesktop.Application").await?;
    // They may be closed by now, and this is not to open them.
    let how = MethodFlags::NoAutoStart | MethodFlags::NoReplyExpected;
    app.call_with_flags::<_, _, ()>("ActivateAction", how, &("quit", Vec::<Value>::new(), HashMap::<&str, Value>::new())).await?;
    Ok(())
}

/// Whether the radio may sleep while it is connected. Whoever wants to change that needs to be
/// the administrator, but not whoever only asks.
pub fn may_sleep(interface: &str) -> io::Result<bool> {
    // To try what follows from it with a radio that may not: this file says so, or is gone.
    if let Some(says) = std::env::var_os("WUNOO_RADIO_SLEEPS") {
        return Ok(Path::new(&says).exists());
    }
    // What the kernel calls these, in linux/genetlink.h and linux/nl80211.h.
    const DIRECTORY: u16 = 16;
    const FIND: (u8, u16, u16) = (3, 2, 1);
    const POWER: (u8, u16, u16) = (62, 3, 93);
    let name = CString::new(interface)?;
    // SAFETY: plain system calls, and the descriptor is owned here.
    let (socket, index) = unsafe {
        let s = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_GENERIC);
        if s < 0 {
            return Err(io::Error::last_os_error());
        }
        (OwnedFd::from_raw_fd(s), libc::if_nametoindex(name.as_ptr()))
    };
    let wait = libc::timeval { tv_sec: 1, tv_usec: 0 };
    // SAFETY: as above.
    unsafe { libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVTIMEO, (&raw const wait).cast(), size_of_val(&wait) as _) };
    let radios = ask(&socket, DIRECTORY, FIND, b"nl80211\0")?;
    let radios = u16::from_ne_bytes(radios.get(..2).and_then(|b| b.try_into().ok()).ok_or(io::ErrorKind::InvalidData)?);
    Ok(ask(&socket, radios, POWER, &index.to_ne_bytes())?.first().is_some_and(|on| *on != 0))
}

/// Asks a part of the kernel: what for, about what, and which part of the answer is wanted.
fn ask(socket: &OwnedFd, whom: u16, (what, about, want): (u8, u16, u16), which: &[u8]) -> io::Result<Vec<u8>> {
    const REFUSED: u16 = 2;
    let mut m = vec![0; 16];
    m.extend([what, 1, 0, 0]);
    m.extend((4 + which.len() as u16).to_ne_bytes());
    m.extend(about.to_ne_bytes());
    m.extend(which);
    m.resize(m.len().next_multiple_of(4), 0);
    let len = m.len() as u32;
    m[..4].copy_from_slice(&len.to_ne_bytes());
    m[4..6].copy_from_slice(&whom.to_ne_bytes());
    // That it is a request.
    m[6..8].copy_from_slice(&1u16.to_ne_bytes());
    let mut b = [0u8; 8192];
    // SAFETY: both buffers are as long as is said.
    let n = unsafe {
        if libc::send(socket.as_raw_fd(), m.as_ptr().cast(), m.len(), 0) < 0 {
            return Err(io::Error::last_os_error());
        }
        libc::recv(socket.as_raw_fd(), b.as_mut_ptr().cast(), b.len(), 0)
    };
    let n = usize::try_from(n).map_err(|_| io::Error::last_os_error())?;
    let b = &b[..n];
    if b.len() < 20 || u16::from_ne_bytes([b[4], b[5]]) == REFUSED {
        return Err(io::ErrorKind::NotFound.into());
    }
    parts(&b[20..]).into_iter().find(|p| p.0 == want).map(|p| p.1.to_vec()).ok_or(io::ErrorKind::NotFound.into())
}

/// The parts of such an answer: which it is, and what is in it.
fn parts(mut b: &[u8]) -> Vec<(u16, &[u8])> {
    let mut all = vec![];
    while b.len() >= 4 {
        let (len, kind) = (u16::from_ne_bytes([b[0], b[1]]) as usize, u16::from_ne_bytes([b[2], b[3]]) & 0x3fff);
        let Some(p) = b.get(4..len) else { break };
        all.push((kind, p));
        b = b.get(len.next_multiple_of(4)..).unwrap_or_default();
    }
    all
}

/// The program of NetworkManager. It changes a network without losing its password.
async fn nmcli(args: &[&str]) -> Result<String> {
    // Whoever may not ask there may not change anything, either.
    drop(session::system().await?);
    let out = Command::new("nmcli").args(args).env("LC_ALL", "C").stdin(Stdio::null()).output().await.context("nmcli")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

const SLEEP: &str = "802-11-wireless.powersave";

/// The network that the radio is in now.
async fn network(interface: &str) -> Result<String> {
    let id = nmcli(&["-g", "GENERAL.CON-UUID", "device", "show", interface]).await?;
    if id.is_empty() {
        bail!("Wi-Fi is not connected");
    }
    Ok(id)
}

/// Whether somebody has said that it is to stay awake in the network it is in now.
pub async fn stays_awake(interface: &str) -> Result<bool> {
    let set = nmcli(&["-g", SLEEP, "connection", "show", "uuid", &network(interface).await?]).await?;
    Ok(set.starts_with('2') || set.starts_with("disable"))
}

/// Lets the radio stay awake in the network it is in now, from now on, or do as it likes again.
/// It hears of that only when it connects, so the network is gone for some seconds. There is no
/// hurry to let it sleep again.
pub async fn keep_awake(interface: &str, on: bool) -> Result<()> {
    let id = network(interface).await?;
    nmcli(&["connection", "modify", "uuid", &id, SLEEP, if on { "2" } else { "0" }]).await?;
    let done = || may_sleep(interface).is_ok_and(|s| !s);
    if on && !done() {
        // Some may be able to do it without that.
        let _ = nmcli(&["device", "reapply", interface]).await;
        if !done() {
            nmcli(&["connection", "up", "uuid", &id, "ifname", interface]).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_kernel_says_is_taken_apart() {
        let b = [6u8, 0, 1, 0, 0x1c, 0, 0, 0, 8, 0, 93, 0x80, 1, 0, 0, 0, 4, 0, 7, 0];
        let all: Vec<_> = parts(&b).into_iter().map(|(k, p)| (k, p.to_vec())).collect();
        if cfg!(target_endian = "little") {
            assert_eq!(all, [(1, vec![0x1c, 0]), (93, vec![1, 0, 0, 0]), (7, vec![])]);
        }
        // Cut off, or nonsense.
        assert_eq!(parts(&b[..11]).len(), 1);
        assert!(parts(&[1, 0, 1, 0]).is_empty());
        assert!(parts(&[]).is_empty());
    }

    #[test]
    fn what_is_no_radio_does_not_sleep() {
        assert!(may_sleep("lo").is_err());
        assert!(may_sleep("there is no such thing").is_err());
    }

    #[test]
    fn only_searches_close_to_each_other_count() {
        let start = Instant::now();
        let after = |seconds: &[u64]| {
            let mut r = Row::default();
            seconds.iter().for_each(|s| r.add(start + Duration::from_secs(*s)));
            (r.is_long(true), r.is_long(false))
        };
        assert_eq!(after(&[]), (false, false));
        assert_eq!(after(&[0]), (false, false));
        // GNOME's settings.
        assert_eq!(after(&[0, 15]), (true, false));
        assert_eq!(after(&[0, 15, 31]), (true, true));
        // A radio that looks for a better place by itself, because it hardly hears this one.
        assert_eq!(after(&[0, 30, 60, 90]), (false, false));
        // A list that was open for a while, long ago.
        assert_eq!(after(&[0, 10, 20, 30, 600]), (false, false));
    }

    #[test]
    fn a_cable_is_no_radio() {
        assert!(!is_one("lo"));
        assert!(!is_one(""));
        assert!(!is_one("there is no such thing"));
    }

    /// Prints what is told, for a while. Open and close the page for Wi-Fi in the settings.
    #[tokio::test]
    #[ignore = "needs NetworkManager and a Wi-Fi radio"]
    async fn searches_on_this_computer_are_told() {
        let radio = any().expect("no radio");
        println!("{radio} may sleep: {:?}, searches: {}", may_sleep(&radio), searches(&radio).await);
        let start = Instant::now();
        let told = watch(&radio, |who| {
            println!("{:4.1} s: {who:?}", start.elapsed().as_secs_f32());
            true
        });
        let _ = tokio::time::timeout(Duration::from_secs(45), told).await;
    }
}
