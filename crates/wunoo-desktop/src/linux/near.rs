//! Where no network leads to a device, Bluetooth may: the phone is no longer the hotspot of this
//! computer, or there is no Wi-Fi at all. A connection that carries bytes is enough, as the core
//! makes it pass for a network. Whoever connects still has to show that it belongs to the user, so
//! Bluetooth itself does not have to know it.

use std::{
    collections::HashMap,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::PathBuf,
};

use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use tokio::net::UnixStream;
use wunoo_core::store::InBluetooth;
use zbus::{
    Connection, Proxy, fdo, interface,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

use super::handsfree::{Interfaces, address, flag, offers, text};

/// By this a device finds Wunoo on another one.
const LINK: u128 = 0x8a6e2c1f_5b0d_4f53_9c67_77756e6f6f01;
const HERE: &str = "/app/wunoo/link";
/// Only phones offer the sound of their calls.
const PHONE: &str = super::handsfree::PHONE;

/// Each that is not there takes five seconds.
const TRIES: usize = 3;

/// Of a Bluetooth device, in the order the radio wants.
pub type Address = [u8; 6];
/// What there is between the two.
pub type Stream = UnixStream;

/// One that is paired with this computer by Bluetooth.
#[derive(Debug, Clone, PartialEq)]
pub struct Known {
    /// The one it has given itself, and the one it has here.
    names: [String; 2],
    address: Address,
    phone: bool,
}

async fn all(bus: &Connection) -> Result<HashMap<OwnedObjectPath, Interfaces>> {
    let all = fdo::ObjectManagerProxy::new(bus, "org.bluez", "/").await?;
    Ok(all.inner().call("GetManagedObjects", &()).await?)
}

/// All of them, if Bluetooth is on here.
pub async fn known(bus: &Connection) -> Result<Vec<Known>> {
    let all = all(bus).await?;
    let on = all.values().filter_map(|i| i.get("org.bluez.Adapter1")).any(|a| flag(a, "Powered"));
    let one = |(path, i): (&OwnedObjectPath, &Interfaces)| {
        let d = i.get("org.bluez.Device1").filter(|d| on && flag(d, "Paired"))?;
        Some(Known { names: [text(d, "Name"), text(d, "Alias")], address: address(path)?, phone: offers(d, PHONE) })
    };
    Ok(all.iter().filter_map(one).collect())
}

/// How this computer is called there.
pub async fn me(bus: &Connection) -> Result<InBluetooth> {
    let all = all(bus).await?;
    let mine = all.values().filter_map(|i| i.get("org.bluez.Adapter1")).max_by_key(|a| flag(a, "Powered"));
    let mine = mine.context("this computer has no Bluetooth")?;
    Ok(InBluetooth { name: text(mine, "Alias"), address: text(mine, "Address") })
}

/// Those that may be meant, the likeliest first: by what it has `told` about itself, or by the name
/// it has in Wunoo. Without any of that, any phone may be the one, unless it is known to be one of
/// the `others`. Whoever it is, it has to show that it is the right one.
pub fn pick(all: &[Known], name: &str, told: Option<&InBluetooth>, others: &[InBluetooth], phone: bool) -> Vec<Address> {
    let called = |k: &Known, name: &str| !name.is_empty() && k.names.iter().any(|n| n.eq_ignore_ascii_case(name));
    let at = |k: &Known, t: &InBluetooth| written(&k.address).eq_ignore_ascii_case(&t.address);
    let likely = |k: &Known| match told {
        Some(t) if at(k, t) => 0,
        Some(t) if called(k, &t.name) => 1,
        _ if called(k, name) => 2,
        None if phone && k.phone && !others.iter().any(|t| at(k, t) || called(k, &t.name)) => 3,
        _ => 9,
    };
    let mut found: Vec<_> = all.iter().map(|k| (likely(k), k.address)).filter(|k| k.0 < 9).collect();
    found.sort();
    found.into_iter().map(|k| k.1).take(TRIES).collect()
}

/// As people read it.
fn written(a: &Address) -> String {
    a.iter().rev().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Connections that others have made.
struct Door<F>(F);

#[interface(name = "org.bluez.Profile1")]
impl<F: Fn(UnixStream) + Send + Sync + 'static> Door<F> {
    async fn new_connection(&self, device: OwnedObjectPath, fd: zbus::zvariant::OwnedFd, _more: HashMap<String, OwnedValue>) {
        tracing::debug!(%device, "somebody came by Bluetooth");
        match stream(fd.into()) {
            Ok(s) => (self.0)(s),
            Err(e) => tracing::warn!("what came by Bluetooth cannot be used: {e}"),
        }
    }

    async fn request_disconnection(&self, _device: OwnedObjectPath) {}

    async fn release(&self) {}
}

/// Lets other devices connect, and tells of each that does.
pub async fn open(bus: &Connection, came: impl Fn(UnixStream) + Send + Sync + 'static) -> Result<()> {
    bus.object_server().at(HERE, Door(came)).await?;
    // Bluetooth may come up later, or anew.
    let names = fdo::DBusProxy::new(bus).await?;
    let mut owners = names.receive_name_owner_changed_with_args(&[(0, "org.bluez")]).await?;
    loop {
        match offer(bus).await {
            Ok(()) => tracing::debug!("others can come by Bluetooth"),
            Err(e) => tracing::debug!("nobody can come by Bluetooth: {e:#}"),
        }
        loop {
            let news = owners.next().await.context("the bus closed")?;
            if news.args()?.new_owner().is_some() {
                break;
            }
        }
    }
}

async fn offer(bus: &Connection) -> Result<()> {
    let manager = Proxy::new(bus, "org.bluez", "/org/bluez", "org.bluez.ProfileManager1").await?;
    let how: HashMap<&str, Value> = HashMap::from([
        ("Name", "Wunoo".into()),
        ("Role", "server".into()),
        ("RequireAuthentication", false.into()),
        ("RequireAuthorization", false.into()),
    ]);
    Ok(manager.call("RegisterProfile", &(ObjectPath::try_from(HERE)?, uuid(), how)).await?)
}

fn uuid() -> String {
    let u = format!("{LINK:032x}");
    [&u[..8], &u[8..12], &u[12..16], &u[16..20], &u[20..]].join("-")
}

/// Whether what went wrong is only that Wunoo is not open on that device.
pub fn not_open(e: &anyhow::Error) -> bool {
    e.downcast_ref::<io::Error>().is_some_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// For development: instead of the radio of this computer a folder, with a socket for each address.
fn pretended(to: &Address) -> Result<Option<PathBuf>> {
    let air = std::env::var_os("WUNOO_AIR");
    ensure!(air.is_some() || std::env::var_os("WUNOO_HOME").is_none(), "this is only a second instance");
    Ok(air.map(|air| PathBuf::from(air).join(written(to))))
}

/// Whether that device is around, whatever is open there. Takes some seconds, and five if it is not.
pub async fn answers(to: Address) -> bool {
    match pretended(&to) {
        Err(_) => return false,
        Ok(Some(air)) => return UnixStream::connect(air).await.is_ok(),
        Ok(None) => {}
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || tx.send(radio::channel(to)));
    match rx.await {
        Ok(Ok(_)) => true,
        // It has no Wunoo, or is slow to say what it has.
        Ok(Err(e)) => matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::WouldBlock),
        Err(_) => false,
    }
}

/// Connects to Wunoo on that device, if it is around. Takes some seconds, and longer if it is not.
pub async fn dial(to: Address) -> Result<UnixStream> {
    if let Some(air) = pretended(&to)? {
        return Ok(UnixStream::connect(air).await?);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    // It blocks, and must not hold up closing the app.
    std::thread::spawn(move || tx.send(radio::channel(to).and_then(|c| radio::connect(to, c))));
    Ok(stream(rx.await??)?)
}

/// It is a stream like any other, whatever made it.
fn stream(fd: OwnedFd) -> io::Result<UnixStream> {
    // What waits here is late there.
    let size: libc::c_int = 16 * 1024;
    // SAFETY: a plain system call, on a descriptor owned here and with a pointer to a local.
    unsafe { libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_SNDBUF, (&raw const size).cast(), size_of_val(&size) as _) };
    let s = std::os::unix::net::UnixStream::from(fd);
    s.set_nonblocking(true)?;
    UnixStream::from_std(s)
}

mod radio {
    use super::*;

    #[repr(C)]
    struct Packets {
        family: libc::sa_family_t,
        psm: u16,
        device: Address,
        cid: u16,
        kind: u8,
    }

    #[repr(C)]
    struct Bytes {
        family: libc::sa_family_t,
        device: Address,
        channel: u8,
    }

    /// Where one asks a device what it offers.
    const DISCOVERY: u16 = 1;
    const RFCOMM: libc::c_int = 3;

    fn ok(r: isize) -> io::Result<usize> {
        usize::try_from(r).map_err(|_| io::Error::last_os_error())
    }

    fn socket<A>(kind: libc::c_int, protocol: libc::c_int, to: &A) -> io::Result<OwnedFd> {
        // SAFETY: plain system calls, on a descriptor owned here and with pointers to what is
        // borrowed here.
        unsafe {
            let fd = ok(libc::socket(libc::AF_BLUETOOTH, kind | libc::SOCK_CLOEXEC, protocol) as isize)?;
            let fd = OwnedFd::from_raw_fd(fd as _);
            for (what, seconds) in [(libc::SO_SNDTIMEO, 12), (libc::SO_RCVTIMEO, 5)] {
                let t = libc::timeval { tv_sec: seconds, tv_usec: 0 };
                ok(libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, what, (&raw const t).cast(), size_of_val(&t) as _) as _)?;
            }
            ok(libc::connect(fd.as_raw_fd(), (to as *const A).cast(), size_of::<A>() as _) as _)?;
            Ok(fd)
        }
    }

    pub fn connect(device: Address, channel: u8) -> io::Result<OwnedFd> {
        socket(libc::SOCK_STREAM, RFCOMM, &Bytes { family: libc::AF_BLUETOOTH as _, device, channel })
    }

    /// Where Wunoo is to be found on that device. BlueZ asks only once, and remembers for long that
    /// it was not there.
    pub fn channel(device: Address) -> io::Result<u8> {
        let to = Packets { family: libc::AF_BLUETOOTH as _, psm: DISCOVERY.to_le(), device, cid: 0, kind: 0 };
        let fd = socket(libc::SOCK_SEQPACKET, 0, &to)?;
        let (q, mut b) = (question(), [0u8; 1024]);
        // SAFETY: as above.
        let n = unsafe {
            ok(libc::send(fd.as_raw_fd(), q.as_ptr().cast(), q.len(), libc::MSG_NOSIGNAL))?;
            ok(libc::recv(fd.as_raw_fd(), b.as_mut_ptr().cast(), b.len(), 0))?
        };
        answer(&b[..n]).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Wunoo is not open there"))
    }

    /// "By which protocols does one get to the service with this id?"
    pub(super) fn question() -> Vec<u8> {
        let mut q = vec![6, 0, 1, 0, 0];
        q.extend([0x35, 17, 0x1c]);
        q.extend(LINK.to_be_bytes());
        // Up to so many bytes, of the one property number 4, from the beginning.
        q.extend([0x02, 0x00, 0x35, 3, 0x09, 0, 4, 0]);
        q[4] = (q.len() - 5) as u8;
        q
    }

    /// It says: by L2CAP, and on that by RFCOMM, which is number 3, on this channel.
    pub(super) fn answer(b: &[u8]) -> Option<u8> {
        if b.first() != Some(&7) {
            return None;
        }
        b.windows(5).find(|w| w[..4] == [0x19, 0, 3, 8]).map(|w| w[4])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_of_the_service_is_the_same_everywhere() {
        assert_eq!(uuid(), "8a6e2c1f-5b0d-4f53-9c67-77756e6f6f01");
    }

    #[test]
    fn asks_and_understands_what_a_phone_says() {
        let q = radio::question();
        assert_eq!(q.len(), 5 + q[4] as usize);
        assert_eq!(&q[..8], [6, 0, 1, 0, 27, 0x35, 17, 0x1c]);
        // As Android answers: one service, with its list of protocols.
        let mut a = vec![7, 0, 1, 0, 24, 0, 21, 0x35, 19, 0x35, 17, 0x09, 0, 4, 0x35, 12, 0x35, 3, 0x19, 1, 0, 0x35, 5, 0x19, 0, 3, 8, 12, 0];
        assert_eq!(radio::answer(&a), Some(12));
        // It has none.
        assert_eq!(radio::answer(&[7, 0, 1, 0, 5, 0, 2, 0x35, 0, 0]), None);
        a[0] = 1;
        assert_eq!(radio::answer(&a), None);
        assert_eq!(radio::answer(&[]), None);
    }

    #[test]
    fn finds_the_one_that_is_meant() {
        let one = |name: &str, last, phone| Known {
            names: [name.into(), format!("my {name}")],
            address: [last, 0, 0, 0, 0, 0xa0],
            phone,
        };
        let all = [one("Buds", 1, false), one("Work", 2, false), one("Old name", 3, true), one("Pixel", 4, true)];
        let find = |name, told: Option<(&str, &str)>, phone| {
            let told = told.map(|(name, address)| InBluetooth { name: name.into(), address: address.into() });
            pick(&all, name, told.as_ref(), &[], phone).into_iter().map(|a| a[0]).collect::<Vec<_>>()
        };
        assert_eq!(find("work", None, false), [2]);
        assert_eq!(find("MY WORK", None, false), [2]);
        assert!(find("Other", None, false).is_empty());
        // It may be either of the phones, but rather the one of that name.
        assert_eq!(find("Pixel", None, true), [4, 3]);
        assert_eq!(find("Other", None, true), [3, 4]);
        // It has told.
        assert_eq!(find("Pixel", Some(("Old name", "")), true), [3, 4]);
        assert_eq!(find("Other", Some(("Old name", "")), true), [3]);
        assert!(find("Other", Some(("New name", "")), true).is_empty());
        assert_eq!(find("Other", Some(("New name", "a0:00:00:00:00:02")), false), [2]);
        assert_eq!(pick(&[], "Pixel", None, &[], true), [] as [Address; 0]);
        // Another one has said that it is this one. So nobody has to try it, but for its name.
        let other = [InBluetooth { name: "pixel".into(), address: String::new() }];
        let find = |name| pick(&all, name, None, &other, true).into_iter().map(|a| a[0]).collect::<Vec<_>>();
        assert_eq!((find("Other"), find("Pixel")), (vec![3], vec![4, 3]));
    }

    #[tokio::test]
    async fn bytes_go_through() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let (mut a, mut b) = (stream(a.into()).unwrap(), stream(b.into()).unwrap());
        a.write_all(b"wunoo").await.unwrap();
        let mut got = [0; 5];
        b.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"wunoo");
    }
}
