//! This computer as a wireless display, for a phone that shows its screen as it would on a
//! television: a Samsung with DeX, or any other that knows Wi-Fi Display (Miracast). Nothing is
//! needed on the phone. [`link`] gets it here, and this shows it.

mod hands;
pub mod link;
mod stream;
mod talk;
mod tone;

use std::{
    collections::VecDeque,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    os::fd::AsRawFd,
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    runtime::Handle,
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    time::{sleep, timeout},
};
use wunoo_core::{Ear, Hand, Picture, Viewer, say};

use self::{
    hands::Hands,
    stream::{Came, Stream, is_key},
    talk::{Do, Talk},
    tone::Tone,
};
use super::screen::Tones;

/// Where the phone waits for whoever it is to be seen on. It says so itself, but it is always this.
const DOOR: u16 = 7236;
/// It takes a moment until it does.
const OPENS: Duration = Duration::from_secs(20);
/// Nothing was heard of it in any way.
const GONE: Duration = Duration::from_secs(45);
/// The end of a picture that does not say how long it is, if nothing follows.
const NO_MORE: Duration = Duration::from_millis(8);
/// It was asked for a whole picture, and has had time to send one.
const ASKS: Duration = Duration::from_millis(500);
/// If so many pictures wait, it goes on with a new one.
const MOST_WAITING: usize = 8;

/// The mouse and the keyboard on their way to the phone.
#[derive(Clone, Default)]
pub struct Way(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    hands: Hands,
    /// Nobody takes it before the phone says where to.
    out: Option<UnboundedSender<Vec<u8>>>,
}

impl Way {
    /// For the mouse in the window.
    pub fn hand(&self, runtime: Handle) -> Hand {
        let me = self.clone();
        Hand::elsewhere(runtime, move |m| me.say(|h| h.on(&m)))
    }

    /// A key by its number in the tables of USB.
    pub fn key(&self, key: u8, down: bool) {
        self.say(|h| h.key(key, down));
    }

    pub fn no_keys(&self) {
        self.say(Hands::no_keys);
    }

    fn say(&self, what: impl FnOnce(&mut Hands) -> Vec<u8>) {
        let mut me = self.0.lock();
        let b = what(&mut me.hands);
        if let Some(out) = me.out.as_ref().filter(|_| !b.is_empty()) {
            let _ = out.send(b);
        }
    }
}

/// What the rest of Wunoo has to know.
pub struct Told {
    /// Mouse and keyboard work there now.
    pub hands: Box<dyn Fn() + Send + Sync>,
    /// It is over, and why if something went wrong.
    pub over: Box<dyn FnOnce(Option<String>) + Send>,
}

/// Shows it until this is dropped.
pub struct Showing(#[allow(dead_code, reason = "what counts is that it is there")] UnboundedSender<()>);

impl Showing {
    pub fn begin(phone: Ipv4Addr, own: Ipv4Addr, way: Way, viewer: Arc<dyn Viewer>, ear: Arc<Ear>, told: Told) -> Self {
        Self::at(SocketAddrV4::new(phone, DOOR), SocketAddrV4::new(own, link::PICTURES), way, viewer, ear, told)
    }

    fn at(phone: SocketAddrV4, own: SocketAddrV4, way: Way, viewer: Arc<dyn Viewer>, ear: Arc<Ear>, told: Told) -> Self {
        let (stop, mut stopped) = unbounded_channel();
        tokio::spawn(async move {
            let Told { hands, over } = told;
            let r = show(phone, own, &way, viewer, ear, &hands, &mut stopped).await;
            way.0.lock().out = None;
            over(r.inspect_err(|e| tracing::warn!("a wireless display: {e:#}")).err().map(|e| format!("{e:#}")));
        });
        Self(stop)
    }
}

async fn show(phone: SocketAddrV4, own: SocketAddrV4, way: &Way, viewer: Arc<dyn Viewer>, ear: Arc<Ear>, hands: &(dyn Fn() + Send + Sync), stopped: &mut UnboundedReceiver<()>) -> Result<()> {
    let from = UdpSocket::bind(own).with_context(|| say!("Another program is a wireless display already"))?;
    let (key, mut keys) = unbounded_channel();
    let heard = Arc::new(Mutex::new(Instant::now()));
    let _taking = Taking::begin(from, *phone.ip(), viewer, ear, key, heard.clone())?;

    let begun = Instant::now();
    let mut s = loop {
        let r = tokio::select! {
            r = timeout(Duration::from_secs(3), TcpStream::connect(phone)) => r,
            _ = stopped.recv() => return Ok(()),
        };
        match r {
            Ok(Ok(s)) => break s,
            _ if begun.elapsed() > OPENS => bail!(say!("The phone is linked, but does not show anything")),
            _ => sleep(Duration::from_millis(300)).await,
        }
    };
    let mut talk = Talk::new(own.port(), Tones::know_aac());
    let mut b = vec![0; 8192];
    let mut look = tokio::time::interval(Duration::from_secs(5));
    loop {
        let todo = tokio::select! {
            n = s.read(&mut b) => match n {
                Ok(0) | Err(_) => return Ok(()),
                Ok(n) => {
                    *heard.lock() = Instant::now();
                    talk.take(&b[..n])
                }
            },
            Some(()) = keys.recv() => talk.want_key().map(Do::Say).into_iter().collect(),
            _ = look.tick() => {
                if heard.lock().elapsed() > GONE {
                    bail!(say!("The phone is out of reach"));
                }
                vec![]
            }
            _ = stopped.recv() => {
                if let Some(bye) = talk.stop() {
                    s.write_all(bye.as_bytes()).await?;
                    // It answers once it has stopped.
                    let _ = timeout(Duration::from_millis(500), s.read(&mut b)).await;
                }
                return Ok(());
            }
        };
        for t in todo {
            match t {
                Do::Say(m) => s.write_all(m.as_bytes()).await?,
                Do::Size(w, h) => way.0.lock().hands.set_size((w, h)),
                Do::Hands(port) => match timeout(Duration::from_secs(4), TcpStream::connect((*phone.ip(), port))).await {
                    Ok(Ok(to)) => {
                        reach(to, way);
                        hands();
                    }
                    e => tracing::warn!("the phone does not take the mouse: {e:?}"),
                },
                Do::Begun => tracing::info!("a phone shows its screen on this computer"),
                Do::End => return Ok(()),
            }
        }
    }
}

/// From now on, the mouse and the keyboard are there.
fn reach(mut to: TcpStream, way: &Way) {
    let _ = to.set_nodelay(true);
    let (out, mut next) = unbounded_channel::<Vec<u8>>();
    let _ = out.send(Hands::begin());
    way.0.lock().out = Some(out);
    tokio::spawn(async move {
        while let Some(b) = next.recv().await {
            if let Err(e) = to.write_all(&b).await {
                return tracing::warn!("the phone no longer takes the mouse: {e}");
            }
        }
    });
}

/// Takes the pictures and the sound until this is dropped.
struct Taking(Arc<AtomicBool>);

impl Drop for Taking {
    fn drop(&mut self) {
        self.0.store(false, Relaxed);
    }
}

impl Taking {
    /// `key` is told when it takes a whole picture to go on.
    fn begin(from: UdpSocket, phone: Ipv4Addr, viewer: Arc<dyn Viewer>, ear: Arc<Ear>, key: UnboundedSender<()>, heard: Arc<Mutex<Instant>>) -> Result<Self> {
        let on = Arc::new(AtomicBool::new(true));
        let going = on.clone();
        // A whole picture comes at once. Less room is not worth failing for.
        let room: libc::c_int = 4 << 20;
        // SAFETY: a number of the size it is told, on a socket that is there.
        unsafe { libc::setsockopt(from.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVBUF, (&raw const room).cast(), size_of_val(&room) as _) };
        let (see, seen) = mpsc::channel();
        // Their names let them go ahead, see `hurry`. The pictures have their own, so that the
        // sound never waits for one.
        thread::Builder::new().name("screen".into()).spawn(move || look(&seen, &*viewer, &key))?;
        thread::Builder::new().name("sound".into()).spawn(move || {
            let (mut stream, mut tone, mut b, mut out) = (Stream::default(), Tone::default(), vec![0; 65536], vec![]);
            let (mut all, mut sound) = (Gaps::default(), Gaps::default());
            while going.load(Relaxed) {
                let _ = from.set_read_timeout(Some(if stream.waits() { NO_MORE } else { Duration::from_millis(500) }));
                match from.recv_from(&mut b) {
                    Ok((n, who)) if who.ip() == phone => {
                        let now = Instant::now();
                        *heard.lock() = now;
                        all.came(now);
                        stream.take(&b[..n], &mut out);
                    }
                    Ok(_) => {}
                    Err(_) => out.extend(stream.rest()),
                }
                for c in out.drain(..) {
                    match c {
                        Came::Picture(_) | Came::Lost => drop(see.send(c)),
                        c => {
                            if let Some(gap) = sound.came(Instant::now()) {
                                tracing::debug!("no sound came for {} ms", gap.as_millis());
                            }
                            tone.take(&c, |n, part| ear.bring(n, part));
                        }
                    }
                }
            }
            tracing::info!("the wireless display is over, {} packets got lost, sound: {}", stream.lost, ear.about());
            tracing::info!("nothing came {all}, no sound came {sound}");
        })?;
        Ok(Self(on))
    }
}

/// How often nothing came for longer than the sound can wait. If that is so for everything, it is
/// the link, and otherwise the phone.
#[derive(Default)]
struct Gaps {
    last: Option<Instant>,
    n: u32,
    longest: Duration,
    sum: Duration,
}

impl Gaps {
    const LONG: Duration = Duration::from_millis(100);

    fn came(&mut self, now: Instant) -> Option<Duration> {
        let gap = now.duration_since(self.last.replace(now)?);
        (gap > Self::LONG).then(|| {
            (self.n, self.longest, self.sum) = (self.n + 1, self.longest.max(gap), self.sum + gap);
            gap
        })
    }
}

impl std::fmt::Display for Gaps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} times for long, {} ms at most and {} ms in all", self.n, self.longest.as_millis(), self.sum.as_millis())
    }
}

/// Shows the pictures as they come. After a gap it takes a whole one to go on.
fn look(seen: &mpsc::Receiver<Came>, viewer: &dyn Viewer, key: &UnboundedSender<()>) {
    let (mut waits, mut broken, mut asked) = (VecDeque::new(), true, None::<Instant>);
    loop {
        if waits.is_empty() {
            match seen.recv() {
                Ok(c) => waits.push_back(c),
                Err(_) => return,
            }
        }
        waits.extend(seen.try_iter());
        if waits.len() > MOST_WAITING {
            // This computer cannot keep up. Old ones are of no use.
            waits.clear();
            waits.push_back(Came::Lost);
        }
        if let Some(Came::Picture(data)) = waits.pop_front() {
            let whole = is_key(&data);
            if !broken || whole {
                let last = !waits.iter().any(|c| matches!(c, Came::Picture(_)));
                broken = !viewer.on_picture(Picture { width: 0, height: 0, key: whole, hevc: false, half: false, data }, last);
            }
        } else {
            broken = true;
        }
        if !broken {
            asked = None;
        } else if asked.is_none_or(|t| t.elapsed() > ASKS) {
            asked = Some(Instant::now());
            let _ = key.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_long_gaps_count() {
        let (start, mut g) = (std::time::Instant::now(), super::Gaps::default());
        let long = [0, 90, 190, 400, 401, 701].map(|ms| g.came(start + std::time::Duration::from_millis(ms)).map(|d| d.as_millis()));
        assert_eq!(long, [None, None, None, Some(210), None, Some(300)]);
        assert_eq!(g.to_string(), "2 times for long, 300 ms at most and 510 ms in all");
    }

    use tokio::{io::BufReader, net::TcpListener, net::tcp::OwnedReadHalf};
    use wunoo_core::PointerShape;

    use super::{stream::tests::*, *};

    #[derive(Default)]
    struct Looks {
        seen: Mutex<Vec<(Vec<u8>, bool)>>,
    }

    impl Viewer for Looks {
        fn on_picture(&self, p: Picture, _: bool) -> bool {
            self.seen.lock().push((p.data, p.key));
            true
        }
        fn on_shape(&self, _: PointerShape) {}
        fn on_pointer(&self, _: f32, _: f32, _: u32) {}
        fn on_quiet(&self, _: bool) {}
        fn on_end(&self) {}
    }

    /// The next message: its first line, and all of it.
    async fn next(from: &mut BufReader<OwnedReadHalf>) -> String {
        let mut m = vec![];
        while !m.ends_with(b"\r\n\r\n") {
            m.push(from.read_u8().await.unwrap());
        }
        let head = String::from_utf8(m).unwrap();
        let long = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map_or(0, |l| l.parse().unwrap());
        let mut body = vec![0; long];
        from.read_exact(&mut body).await.unwrap();
        head + &String::from_utf8(body).unwrap()
    }

    async fn soon(what: impl Fn() -> bool) {
        for _ in 0..300 {
            if what() {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("it did not come");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_is_seen_heard_and_used() {
        let (door, back) = (TcpListener::bind("127.0.0.1:0").await.unwrap(), TcpListener::bind("127.0.0.1:0").await.unwrap());
        let at = SocketAddrV4::new(Ipv4Addr::LOCALHOST, door.local_addr().unwrap().port());
        // Whichever is free.
        let own = UdpSocket::bind("127.0.0.1:0").and_then(|s| s.local_addr()).unwrap().port();
        let own = SocketAddrV4::new(Ipv4Addr::LOCALHOST, own);
        let (looks, ear, way) = (Arc::new(Looks::default()), Ear::plain(), Way::default());
        let (tx, mut told) = unbounded_channel();
        let over = tx.clone();
        let t = Told { hands: Box::new(move || drop(tx.send("hands".to_string()))), over: Box::new(move |why| drop(over.send(format!("{why:?}")))) };
        let hand = way.hand(Handle::current());
        // Nobody takes that yet.
        way.key(4, true);
        way.no_keys();
        let showing = Showing::at(at, own, way.clone(), looks.clone(), ear.clone(), t);

        let (from, mut to) = door.accept().await.unwrap().0.into_split();
        let mut from = BufReader::new(from);
        let set = |n: u32, body: String| format!("SET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0\r\nCSeq: {n}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let port = back.local_addr().unwrap().port();
        to.write_all(set(1, format!("wfd_video_formats: 00 00 02 10 00000020 0 0 00 0000 0000 00 none none\r\nwfd_uibc_capability: hidc_cap_list=Keyboard/USB;port={port}\r\nwfd_presentation_URL: rtsp://127.0.0.1/x none\r\n")).as_bytes()).await.unwrap();
        assert!(next(&mut from).await.starts_with("RTSP/1.0 200 OK\r\nCSeq: 1"));
        let mut uses = back.accept().await.unwrap().0;
        let mut b = [0; 56];
        uses.read_exact(&mut b).await.unwrap();
        assert_eq!(b[..], Hands::begin());
        assert_eq!(told.recv().await.unwrap(), "hands");
        hand.touch(0.5, 0.5, wunoo_core::MouseButton::Left, true);
        let mut b = [0; 14];
        uses.read_exact(&mut b).await.unwrap();
        // It is 1280 wide, and 720 high.
        assert_eq!(b, [0, 0, 0, 14, 0, 0, 6, 1, 0, 2, 0x80, 1, 0x68, 0]);
        way.key(4, true);
        let mut b = [0; 18];
        uses.read_exact(&mut b).await.unwrap();
        assert_eq!(b[9..], [0, 0, 4, 0, 0, 0, 0, 0, 0]);

        to.write_all(set(2, "wfd_trigger_method: SETUP\r\n".into()).as_bytes()).await.unwrap();
        next(&mut from).await;
        let setup = next(&mut from).await;
        assert!(setup.contains(&format!("client_port={}", own.port())), "{setup}");
        to.write_all(b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nSession: 5;timeout=30\r\n\r\n").await.unwrap();
        assert!(next(&mut from).await.starts_with("PLAY"));
        to.write_all(b"RTSP/1.0 200 OK\r\nCSeq: 2\r\n\r\n").await.unwrap();

        // First one that builds on something nobody has seen, then whole ones, and one with a hole.
        let screen = UdpSocket::bind("127.0.0.1:0").unwrap();
        let send = |n: u16, ts: Vec<u8>, but: Option<usize>| {
            for (_, p) in packets(n, &ts).iter().enumerate().filter(|(i, _)| Some(*i) != but) {
                screen.send_to(p, own).unwrap();
            }
        };
        let part = [vec![0, 0, 0, 1, 0x41], vec![9; 3000]].concat();
        send(0, [tables(0x83), parts(VIDEO, &said(0xe0, &part, false))].concat(), None);
        assert!(next(&mut from).await.contains("wfd_idr_request"));
        let sound: Vec<u8> = (0..12).flat_map(|_| parts(AUDIO, &said(0xbd, &[&[0; 4][..], &[1, 0].repeat(1920)].concat(), true))).collect();
        send(100, [tables(0x83), parts(VIDEO, &said(0xe0, &picture(9000), false)), parts(VIDEO, &said(0xe0, &part, false)), sound].concat(), None);
        soon(|| looks.seen.lock().len() == 2).await;
        assert_eq!(*looks.seen.lock(), [(picture(9000), true), (part.clone(), false)]);
        sleep(Duration::from_millis(60)).await;
        assert!((0..4).any(|_| ear.next().chunks(2).any(|v| v == [0, 1])), "{}", ear.about());
        send(900, parts(VIDEO, &said(0xe0, &part, false)), Some(1));
        assert!(next(&mut from).await.contains("wfd_idr_request"));
        assert_eq!(looks.seen.lock().len(), 2);

        // Seen enough.
        drop(showing);
        assert!(next(&mut from).await.starts_with("TEARDOWN"));
        drop((from, to));
        assert_eq!(told.recv().await.unwrap(), "None");
    }
}
