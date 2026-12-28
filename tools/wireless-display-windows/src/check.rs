//! Tries all that can be tried without a phone, for whoever builds it: a pretended phone on this
//! computer shows a film, given as an MPEG transport stream.

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream, UdpSocket},
    process::ExitCode,
    sync::{Arc, atomic::{AtomicU32, Ordering::Relaxed}},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use windows::{
    ApplicationModel::Core::CoreApplicationView,
    Media::Miracast::MiracastReceiver,
    Win32::{Foundation::{LPARAM, WPARAM}, UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_KEYUP, WM_MOUSEMOVE}},
};

use crate::{link, ours::{Seen, Showing}, report::{path, say, soon}, theirs, window::{Window, number}};

const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;

pub fn run(window: &Window, film: Option<&str>) -> ExitCode {
    // Whoever builds it has no Wi-Fi, so these only must not break.
    say(&format!("1, listens: {:?}", theirs::try_listen()));
    for own in [false, true] {
        say(&format!("2, visible with a network of its own {own}: {:?}", link::try_offer(own)));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        crate::report::write("1: asks for a session");
        let does = MiracastReceiver::new().and_then(|r| r.CreateSessionAsync(None::<&CoreApplicationView>));
        crate::report::write("1: has asked for a session");
        let _ = tx.send(soon("a session without a view", does, 5).map(drop));
    });
    say(&format!("1, a session without a view: {:?}", rx.recv_timeout(Duration::from_secs(10))));
    let r = keys().and_then(|()| film.context("no film")).and_then(|f| show(window, f));
    say(&format!("the pretended phone: {r:?}"));
    println!("{}", std::fs::read_to_string(path()).unwrap_or_default());
    if r.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Escape, 1, Q, Enter, left Ctrl, A, left Shift, Z, Space, and up among the others.
fn keys() -> Result<()> {
    for (key, further, is) in [
        (0x01, false, 0x29), (0x02, false, 0x1e), (0x10, false, 0x14), (0x1c, false, 0x28), (0x1d, false, 0xe0), (0x1e, false, 0x04),
        (0x2a, false, 0xe1), (0x2c, false, 0x1d), (0x39, false, 0x2c), (0x48, true, 0x52),
    ] {
        ensure!(number(key, further) == Some(is), "the key {key:#x} has another number");
    }
    ensure!(number(0, false).is_none() && number(0x60, false).is_none(), "there are no such keys");
    Ok(())
}

fn show(window: &Window, film: &str) -> Result<()> {
    let film = std::fs::read(film)?;
    let (door, hands) = (TcpListener::bind((HERE, 0))?, TcpListener::bind((HERE, 0))?);
    let at = SocketAddrV4::new(HERE, door.local_addr()?.port());
    let port = hands.local_addr()?.port();
    let took = Arc::new(AtomicU32::new(0));
    let t = took.clone();
    thread::spawn(move || {
        let mut b = [0; 4096];
        if let Ok((mut s, _)) = hands.accept() {
            while let Ok(n @ 1..) = s.read(&mut b) {
                t.fetch_add(n as u32, Relaxed);
            }
        }
    });
    thread::spawn(move || {
        let r = door.accept().map_err(anyhow::Error::from).and_then(|(s, _)| phone(s, port, &film));
        say(&format!("the pretended phone has ended: {r:?}"));
    });
    let seen = Arc::new(Seen::default());
    let showing = Showing::begin(at, UdpSocket::bind((HERE, 0))?, window, seen.clone());
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(12) && showing.ended().is_none() {
        for (what, w, l) in [(WM_MOUSEMOVE, 0, 300 << 16 | 400), (WM_KEYDOWN, 0x41, 0x1e << 16), (WM_KEYUP, 0x41, 3 << 30 | 0x1e << 16)] {
            // SAFETY: only numbers, to a window of this program.
            let _ = unsafe { PostMessageW(Some(window.at()), what, WPARAM(w), LPARAM(l)) };
        }
        thread::sleep(Duration::from_millis(250));
    }
    say(&format!("{seen}, the phone took {} bytes of it", took.load(Relaxed)));
    ensure!(seen.pictures() > 60, "too few pictures");
    ensure!(seen.shown() > 60, "too few of them were shown");
    ensure!(took.load(Relaxed) > 500, "the mouse did not get there");
    Ok(())
}

/// Says one thing and hears the answer.
fn turn(s: &mut TcpStream, say: &str) -> Result<String> {
    s.write_all(say.as_bytes())?;
    hear(s)
}

fn hear(s: &mut TcpStream) -> Result<String> {
    let mut b = vec![0; 8192];
    let n = s.read(&mut b)?;
    ensure!(n > 0, "it has gone");
    Ok(String::from_utf8_lossy(&b[..n]).into_owned())
}

fn phone(mut s: TcpStream, hands: u16, film: &[u8]) -> Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let (peer, own) = (s.peer_addr()?.ip(), UdpSocket::bind((HERE, 0))?);
    let set = |n: u32, body: String| format!("SET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0\r\nCSeq: {n}\r\nContent-Type: text/parameters\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    // Its own question may come together with the answer, or after it.
    let mut a = turn(&mut s, "OPTIONS * RTSP/1.0\r\nCSeq: 1\r\nRequire: org.wfa.wfd1.0\r\n\r\n")?;
    while !a.contains("OPTIONS *") {
        a += &hear(&mut s)?;
    }
    s.write_all(b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nPublic: org.wfa.wfd1.0, SETUP, TEARDOWN, PLAY\r\n\r\n")?;
    let ask = "wfd_video_formats\r\nwfd_audio_codecs\r\nwfd_client_rtp_ports\r\n";
    turn(&mut s, &format!("GET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0\r\nCSeq: 2\r\nContent-Type: text/parameters\r\nContent-Length: {}\r\n\r\n{ask}", ask.len()))?;
    let all = format!(
        "wfd_video_formats: 00 00 02 10 00000080 00000000 00000000 00 0000 0000 00 none none\r\nwfd_presentation_URL: rtsp://127.0.0.1/wfd1.0/streamid=0 none\r\nwfd_uibc_capability: input_category_list=GENERIC;generic_cap_list=Keyboard, Mouse;hidc_cap_list=none;port={hands}\r\n"
    );
    turn(&mut s, &set(3, all))?;
    let mut a = turn(&mut s, &set(4, "wfd_trigger_method: SETUP\r\n".into()))?;
    while !a.contains("client_port=") {
        a += &hear(&mut s)?;
    }
    let to: u16 = a.split("client_port=").nth(1).unwrap_or_default().chars().take_while(char::is_ascii_digit).collect::<String>().parse()?;
    let from = own.local_addr()?.port();
    turn(&mut s, &format!("RTSP/1.0 200 OK\r\nCSeq: 2\r\nSession: 7;timeout=30\r\nTransport: RTP/AVP/UDP;unicast;client_port={to};server_port={from}\r\n\r\n"))?;
    s.write_all(b"RTSP/1.0 200 OK\r\nCSeq: 3\r\n\r\n")?;

    // One picture after the other: each begins where its part says so.
    let parts: Vec<&[u8]> = film.chunks_exact(188).collect();
    let begins = |p: &[u8]| p[1] & 0x40 != 0 && p[1] & 31 == 1 && p[2] == 0;
    let (mut seq, begun, mut n) = (0u16, Instant::now(), 0);
    while begun.elapsed() < Duration::from_secs(60) {
        let mut at = 0;
        while at < parts.len() {
            let end = (at + 1..parts.len()).find(|i| begins(parts[*i])).unwrap_or(parts.len());
            for p in parts[at..end].chunks(7) {
                let mut b = vec![0x80, 33, (seq >> 8) as u8, seq as u8, 0, 0, 0, 0, 0, 0, 0, 0];
                b.extend(p.concat());
                if own.send_to(&b, (peer, to)).is_err() {
                    return Ok(());
                }
                seq = seq.wrapping_add(1);
            }
            (at, n) = (end, n + 1);
            thread::sleep((begun + Duration::from_millis(33) * n).saturating_duration_since(Instant::now()));
        }
    }
    Ok(())
}
