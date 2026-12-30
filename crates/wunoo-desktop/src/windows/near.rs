//! Where no network leads to a device, Bluetooth may. To Windows that is a kind of network with
//! addresses of its own, so what is there is a socket. Whoever connects still has to show that it
//! belongs to the user, so Bluetooth itself does not have to know it.

use std::{
    io::{self, Read, Write},
    mem::size_of,
    net::Shutdown,
    ptr,
    sync::Arc,
    thread,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use socket2::{Domain, Protocol, SockAddr, SockAddrStorage, Socket, Type};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    runtime::Handle,
    sync::{mpsc, oneshot},
};
use windows::{
    Win32::{
        Devices::Bluetooth::{
            AF_BTH, BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BLUETOOTH_FIND_RADIO_PARAMS, BLUETOOTH_RADIO_INFO, BTHPROTO_RFCOMM,
            BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindFirstRadio, BluetoothFindNextDevice, BluetoothFindRadioClose,
            BluetoothGetRadioInfo, NS_BTH, SOCKADDR_BTH,
        },
        Foundation::{CloseHandle, ERROR_NO_MORE_ITEMS, HANDLE},
        Networking::WinSock::{
            CSADDR_INFO, RNRSERVICE_REGISTER, SOCK_STREAM, SOCKET_ADDRESS, WSAEADDRNOTAVAIL, WSAEHOSTDOWN, WSAQUERYSETW, WSASERVICE_NOT_FOUND,
            WSASetServiceW,
        },
    },
    core::{GUID, HSTRING, PWSTR},
};
use wunoo_core::store::InBluetooth;

pub use crate::nearby::{Address, pick};
use super::session::System;
use crate::nearby::{Known, LINK, written};

/// What there is between the two.
pub type Stream = DuplexStream;

/// "Any channel that is free."
const ANY: u32 = u32::MAX;
/// What waits here is late there.
const ROOM: usize = 16 * 1024;
/// Bluetooth may be turned on later, or plugged in.
const AGAIN: Duration = Duration::from_secs(30);
/// Of all kinds of devices.
const PHONE: u32 = 2;

fn text(s: &[u16]) -> String {
    String::from_utf16_lossy(s.split(|c| *c == 0).next().unwrap_or_default())
}

fn address(a: u64) -> Address {
    let b = a.to_le_bytes();
    [b[0], b[1], b[2], b[3], b[4], b[5]]
}

fn number(a: &Address) -> u64 {
    a.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b))
}

/// All of them. Windows has them written down, and looks for nobody.
pub async fn known(_: &System) -> Result<Vec<Known>> {
    tokio::task::spawn_blocking(|| {
        let which = BLUETOOTH_DEVICE_SEARCH_PARAMS { dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32, fReturnAuthenticated: true.into(), ..Default::default() };
        let mut d = BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
        // SAFETY: both are locals with their size in them, and what was opened is closed once.
        unsafe {
            let find = match BluetoothFindFirstDevice(&which, &mut d) {
                Ok(f) => f,
                Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => return Ok(vec![]),
                Err(e) => return Err(e.into()),
            };
            let mut all = vec![];
            loop {
                if d.fAuthenticated.as_bool() {
                    let name = text(&d.szName);
                    all.push(Known { names: [name.clone(), name], address: address(d.Address.Anonymous.ullLong), phone: d.ulClassofDevice >> 8 & 0x1f == PHONE });
                }
                if BluetoothFindNextDevice(find, &mut d).is_err() {
                    break;
                }
            }
            let _ = BluetoothFindDeviceClose(find);
            Ok(all)
        }
    })
    .await?
}

/// How this computer is called there.
pub async fn me(_: &System) -> Result<InBluetooth> {
    tokio::task::spawn_blocking(|| {
        let which = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
        let mut i = BLUETOOTH_RADIO_INFO { dwSize: size_of::<BLUETOOTH_RADIO_INFO>() as u32, ..Default::default() };
        let mut radio = HANDLE::default();
        // SAFETY: as above.
        let (wrong, a) = unsafe {
            let find = BluetoothFindFirstRadio(&which, &mut radio).context("this computer has no Bluetooth")?;
            let wrong = BluetoothGetRadioInfo(radio, &mut i);
            let _ = CloseHandle(radio);
            let _ = BluetoothFindRadioClose(find);
            (wrong, i.address.Anonymous.ullLong)
        };
        ensure!(wrong == 0, "Bluetooth does not say what it is called: {wrong}");
        Ok(InBluetooth { name: text(&i.szName), address: written(&address(a)) })
    })
    .await?
}

fn socket() -> io::Result<Socket> {
    let s = Socket::new(Domain::from(i32::from(AF_BTH)), Type::STREAM, Some(Protocol::from(BTHPROTO_RFCOMM as i32)))?;
    let _ = s.set_send_buffer_size(ROOM);
    Ok(s)
}

/// The service there, or a channel here.
fn at(device: u64, service: GUID, port: u32) -> SockAddr {
    let mut to = SockAddrStorage::zeroed();
    // SAFETY: it is an address of Windows as any other, and shorter than the room there is for one.
    unsafe {
        *to.view_as::<SOCKADDR_BTH>() = SOCKADDR_BTH { addressFamily: AF_BTH, btAddr: device, serviceClassId: service, port };
        SockAddr::new(to, size_of::<SOCKADDR_BTH>() as i32)
    }
}

/// Waits for others, and can be found by them until this program ends.
fn listen() -> Result<Socket> {
    let s = socket().context("this computer has no Bluetooth")?;
    s.bind(&at(0, GUID::zeroed(), ANY))?;
    s.listen(4)?;
    // Which channel it got.
    let mine = s.local_addr()?;
    let mine = SOCKET_ADDRESS { lpSockaddr: mine.as_ptr() as *mut _, iSockaddrLength: mine.len() };
    let mut way = CSADDR_INFO { LocalAddr: mine, RemoteAddr: mine, iSocketType: SOCK_STREAM.0, iProtocol: BTHPROTO_RFCOMM as i32 };
    let (mut service, name) = (GUID::from_u128(LINK), HSTRING::from("Wunoo"));
    let told = WSAQUERYSETW {
        dwSize: size_of::<WSAQUERYSETW>() as u32,
        lpszServiceInstanceName: PWSTR(name.as_ptr().cast_mut()),
        lpServiceClassId: &mut service,
        dwNameSpace: NS_BTH,
        dwNumberOfCsAddrs: 1,
        lpcsaBuffer: &mut way,
        lpBlob: ptr::null_mut(),
        ..Default::default()
    };
    // SAFETY: all that it points to is still here, and Windows only reads it.
    let wrong = unsafe { WSASetServiceW(&told, RNRSERVICE_REGISTER, 0) };
    ensure!(wrong == 0, "nobody can find it: {}", io::Error::last_os_error());
    Ok(s)
}

/// Lets other devices connect, and tells of each that does.
pub async fn open(_: &System, came: impl Fn(Stream) + Send + Sync + 'static) -> Result<()> {
    not_second()?;
    let (tx, mut rx) = mpsc::channel(1);
    let on = Handle::current();
    thread::spawn(move || {
        while !tx.is_closed() {
            match listen() {
                Ok(s) => {
                    tracing::debug!("others can come by Bluetooth");
                    // Until Bluetooth is turned off.
                    while let Ok((one, _)) = s.accept() {
                        tracing::debug!("somebody came by Bluetooth");
                        if tx.blocking_send(stream(one, &on)).is_err() {
                            return;
                        }
                    }
                }
                Err(e) => tracing::debug!("nobody can come by Bluetooth: {e:#}"),
            }
            thread::sleep(AGAIN);
        }
    });
    while let Some(one) = rx.recv().await {
        came(one);
    }
    Ok(())
}

/// Whether what went wrong is only that Wunoo is not open on that device.
pub fn not_open(e: &anyhow::Error) -> bool {
    let no = [WSAEADDRNOTAVAIL, WSAEHOSTDOWN, WSASERVICE_NOT_FOUND];
    e.downcast_ref::<io::Error>().and_then(io::Error::raw_os_error).is_some_and(|n| no.iter().any(|e| e.0 == n))
}

/// There is one radio, and it is for the Wunoo that somebody uses.
fn not_second() -> Result<()> {
    ensure!(std::env::var_os("WUNOO_HOME").is_none(), "this is only a second instance");
    Ok(())
}

/// Connects to Wunoo on that device, if it is around. Takes some seconds, and longer if it is not.
pub async fn dial(to: Address) -> Result<Stream> {
    not_second()?;
    let (tx, rx) = oneshot::channel();
    // It blocks, and must not hold up closing the app. Without a channel Windows asks the device for it.
    thread::spawn(move || {
        let there = socket().and_then(|s| s.connect(&at(number(&to), GUID::from_u128(LINK), 0)).map(|()| s));
        let _ = tx.send(there);
    });
    Ok(stream(rx.await??, &Handle::current()))
}

/// It is a stream like any other. Nobody promises that Windows can wait for one of Bluetooth together
/// with all others, so each has two threads, which only wait.
fn stream(s: Socket, on: &Handle) -> Stream {
    let (ours, theirs) = tokio::io::duplex(ROOM);
    let (mut from, mut to) = tokio::io::split(theirs);
    let (s, h) = (Arc::new(s), on.clone());
    let out = s.clone();
    thread::spawn(move || {
        let mut b = [0; 4096];
        while let Ok(n @ 1..) = h.block_on(from.read(&mut b)) {
            if (&*out).write_all(&b[..n]).is_err() {
                break;
            }
        }
        // That ends the other thread as well.
        let _ = out.shutdown(Shutdown::Both);
    });
    let h = on.clone();
    thread::spawn(move || {
        let mut b = [0; 4096];
        while let Ok(n @ 1..) = (&*s).read(&mut b) {
            if h.block_on(to.write_all(&b[..n])).is_err() {
                break;
            }
        }
        let _ = h.block_on(to.shutdown());
        let _ = s.shutdown(Shutdown::Both);
    });
    ours
}

#[cfg(test)]
mod tests {
    use std::{net::{TcpListener, TcpStream}, time::Instant};

    use tokio::time::timeout;

    use super::*;

    #[test]
    fn addresses_are_the_same_both_ways() {
        let a = address(0xa0b1_c2d3_e4f5);
        assert_eq!((written(&a).as_str(), number(&a)), ("A0:B1:C2:D3:E4:F5", 0xa0b1_c2d3_e4f5));
        let to = at(number(&a), GUID::from_u128(LINK), 0);
        // As in ws2bth.h, where nothing is left out between the parts.
        assert_eq!((to.len(), to.family()), (30, AF_BTH));
    }

    #[tokio::test]
    async fn bytes_go_through_and_the_end_is_seen() {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let far = TcpStream::connect(door.local_addr().unwrap()).unwrap();
        let on = Handle::current();
        let (mut a, mut b) = (stream(far.into(), &on), stream(door.accept().unwrap().0.into(), &on));
        let much: Vec<u8> = (0..300_000u32).map(|n| (n % 251) as u8).collect();
        let both = async {
            let mut got = vec![0; much.len()];
            let (w, r) = tokio::join!(a.write_all(&much), b.read_exact(&mut got));
            w.unwrap();
            r.unwrap();
            assert!(got == much);
            b.write_all(b"wunoo").await.unwrap();
            let mut got = [0; 5];
            a.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"wunoo");
            drop(a);
            assert_eq!(b.read(&mut got).await.unwrap(), 0);
        };
        timeout(Duration::from_secs(20), both).await.unwrap();
    }

    /// With Bluetooth or without: it says so, and soon.
    #[tokio::test]
    async fn asks_windows() {
        let since = Instant::now();
        let (all, me) = (known(&System).await, me(&System).await);
        println!("paired: {:?}, here: {}, others can come: {}", all.as_ref().map(Vec::len), me.is_ok(), listen().map_or_else(|e| format!("{e:#}"), |_| "yes".into()));
        assert!(since.elapsed() < Duration::from_secs(20));
        if me.is_err() {
            assert!(all.unwrap_or_default().is_empty());
        }
    }
}
