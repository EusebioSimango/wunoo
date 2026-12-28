//! What Wunoo does on Linux once the phone is linked: it talks with it, takes its pictures and
//! sends mouse and keyboard back. Only the player is the one of Windows.

use std::{
    cell::Cell,
    collections::VecDeque,
    io::{ErrorKind, Read, Write},
    net::{SocketAddr, SocketAddrV4, TcpStream, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Media::{
        Core::{
            MediaSource, MediaStreamSample, MediaStreamSource, MediaStreamSourceSampleRenderedEventArgs, MediaStreamSourceSampleRequest,
            MediaStreamSourceSampleRequestDeferral, MediaStreamSourceSampleRequestedEventArgs, VideoStreamDescriptor,
        },
        MediaProperties::VideoEncodingProperties,
    },
    Security::Cryptography::CryptographicBuffer,
    core::Ref,
};

use crate::{
    hands::Hands,
    report::{lock, write},
    stream::{Came, Stream, is_key},
    talk::{Do, Talk},
    window::{Did, Window},
};

const OPENS: Duration = Duration::from_secs(20);
const NO_MORE: Duration = Duration::from_millis(8);
const ASKS: Duration = Duration::from_millis(500);
/// While the player opens, some have to wait.
const MOST_WAITING: usize = 90;
/// So long before its time the player gets a picture. Those that come too late it does not show.
const AHEAD: Duration = Duration::from_millis(40);

/// How much of everything there was.
#[derive(Default)]
pub struct Seen {
    packets: AtomicU32,
    lost: AtomicU32,
    pictures: AtomicU32,
    skipped: AtomicU32,
    shown: AtomicU32,
    late: AtomicU64,
    sounds: AtomicU32,
    did: AtomicU32,
    takes_hands: AtomicBool,
}

impl Seen {
    pub fn pictures(&self) -> u32 {
        self.pictures.load(Relaxed)
    }

    pub fn shown(&self) -> u32 {
        self.shown.load(Relaxed)
    }
}

impl std::fmt::Display for Seen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = |a: &AtomicU32| a.load(Relaxed);
        write!(
            f,
            "{} packets, {} lost, {} pictures, {} skipped, {} shown, {} ms late on average, {} parts of sound, takes the mouse: {}, {} things done with it",
            n(&self.packets), n(&self.lost), n(&self.pictures), n(&self.skipped), n(&self.shown),
            self.late.load(Relaxed) / u64::from(n(&self.shown).max(1)), n(&self.sounds), self.takes_hands.load(Relaxed), n(&self.did)
        )
    }
}

/// Shows it until this is dropped.
pub struct Showing {
    stop: Arc<AtomicBool>,
    why: Arc<Mutex<Option<String>>>,
    works: Option<thread::JoinHandle<()>>,
}

impl Drop for Showing {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(w) = self.works.take() {
            let _ = w.join();
        }
    }
}

impl Showing {
    pub fn begin(phone: SocketAddrV4, from: UdpSocket, window: &Window, seen: Arc<Seen>) -> Self {
        let (stop, why) = <(Arc<AtomicBool>, Arc<Mutex<Option<String>>>)>::default();
        let (s, w, window) = (stop.clone(), why.clone(), window.clone());
        let works = thread::spawn(move || {
            let end = match show(phone, from, &window, &seen, &s) {
                Ok(()) => "The phone has ended it".into(),
                Err(e) => format!("{e:#}"),
            };
            s.store(true, Relaxed);
            write(&format!("2: over: {end}"));
            *lock(&w) = Some(end);
        });
        Self { stop, why, works: Some(works) }
    }

    /// Why, if it has.
    pub fn ended(&self) -> Option<String> {
        lock(&self.why).clone()
    }
}

fn show(phone: SocketAddrV4, from: UdpSocket, window: &Window, seen: &Arc<Seen>, stop: &Arc<AtomicBool>) -> Result<()> {
    // A whole picture comes at once. Less room is not worth failing for.
    let _ = socket2::SockRef::from(&from).set_recv_buffer_size(4 << 20);
    let port = from.local_addr()?.port();
    let begun = Instant::now();
    let mut s = loop {
        match TcpStream::connect_timeout(&SocketAddr::V4(phone), Duration::from_secs(3)) {
            Ok(s) => break s,
            Err(e) if begun.elapsed() > OPENS => bail!("The phone is linked, but does not show anything ({e})"),
            Err(_) if stop.load(Relaxed) => return Ok(()),
            Err(_) => thread::sleep(Duration::from_millis(300)),
        }
    };
    write("2: talks with the phone");
    s.set_read_timeout(Some(Duration::from_millis(50)))?;
    let size = Arc::new(Mutex::new((1920, 1080)));
    let (key, keys) = mpsc::channel();
    let (f, w, n, st, sz) = (from.try_clone()?, window.clone(), seen.clone(), stop.clone(), size.clone());
    let taking = thread::spawn(move || {
        if let Err(e) = take(&f, phone, &w, &n, &st, &sz, &key) {
            write(&format!("2: no picture: {e:#}"));
        }
    });
    // Without the sound in AAC, which would only have to be counted here.
    let (mut talk, mut b, mut opened) = (Talk::new(port, false), vec![0; 8192], None);
    let r = 'talk: loop {
        if stop.load(Relaxed) {
            if let Some(bye) = talk.stop() {
                let _ = s.write_all(bye.as_bytes());
                // It answers once it has stopped.
                let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = s.read(&mut b);
            }
            break Ok(());
        }
        // The firewall lets in what comes from where something was sent to.
        if let Some(to) = opened.filter(|_| seen.packets.load(Relaxed) == 0) {
            let _ = from.send_to(&[0], SocketAddrV4::new(*phone.ip(), to));
        }
        let mut todo: Vec<_> = keys.try_iter().last().and_then(|()| talk.want_key()).map(Do::Say).into_iter().collect();
        match s.read(&mut b) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                let text = String::from_utf8_lossy(&b[..n]);
                tell(&text);
                opened = opened.or_else(|| server(&text));
                todo.extend(talk.take(&b[..n]));
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => break Err(e).context("The phone has gone"),
        }
        for t in todo {
            match t {
                Do::Say(m) => {
                    if let Err(e) = s.write_all(m.as_bytes()) {
                        break 'talk Err(e).context("The phone has gone");
                    }
                }
                Do::Size(w, h) => {
                    write(&format!("2: pictures of {w}x{h}"));
                    *lock(&size) = (w, h);
                }
                Do::Hands(port) => match TcpStream::connect_timeout(&SocketAddrV4::new(*phone.ip(), port).into(), Duration::from_secs(4)) {
                    Ok(to) => {
                        seen.takes_hands.store(true, Relaxed);
                        reach(to, window, seen.clone(), *lock(&size));
                    }
                    Err(e) => write(&format!("2: the phone does not take the mouse: {e}")),
                },
                Do::Begun => write("2: the phone shows its screen"),
                Do::End => break 'talk Ok(()),
            }
        }
    };
    stop.store(true, Relaxed);
    window.no_hands();
    let _ = taking.join();
    r
}

/// What the phone and this computer have agreed on, without addresses.
fn tell(text: &str) {
    const FINE: [&str; 5] = ["wfd_video_formats", "wfd_audio_codecs", "wfd_uibc_capability", "wfd_uibc_setting", "wfd_trigger_method"];
    for l in text.lines() {
        let name = l.split(':').next().unwrap_or_default();
        if name.starts_with("wfd_") {
            write(&format!("2: phone: {}", if FINE.contains(&name) { l } else { name }));
        } else if let Some(code) = l.strip_prefix("RTSP/1.0 ").filter(|c| !c.starts_with("200")) {
            write(&format!("2: phone: says {code}"));
        }
    }
}

/// Where the phone sends its pictures from.
fn server(text: &str) -> Option<u16> {
    let (_, p) = text.split_once("server_port=")?;
    p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
}

/// From now on, the mouse and the keyboard are there.
fn reach(mut to: TcpStream, window: &Window, seen: Arc<Seen>, size: (u32, u32)) {
    let _ = to.set_nodelay(true);
    let (tx, rx) = mpsc::channel();
    window.hands(tx);
    thread::spawn(move || {
        let mut hands = Hands::default();
        hands.set_size(size);
        let mut b = Hands::begin();
        loop {
            if !b.is_empty() {
                if let Err(e) = to.write_all(&b) {
                    return write(&format!("2: the phone no longer takes the mouse: {e}"));
                }
            }
            let Ok(did) = rx.recv() else { return };
            seen.did.fetch_add(1, Relaxed);
            b = match did {
                Did::Mouse(m) => hands.on(&m),
                Did::Key(k, down) => hands.key(k, down),
                Did::Left => hands.no_keys(),
            };
        }
    });
}

/// Takes the pictures.
fn take(from: &UdpSocket, phone: SocketAddrV4, window: &Window, seen: &Arc<Seen>, stop: &AtomicBool, size: &Mutex<(u32, u32)>, key: &mpsc::Sender<()>) -> Result<()> {
    let (mut stream, mut b, mut out) = (Stream::default(), vec![0; 65536], vec![]);
    let (mut feed, mut broken, mut asked) = (None::<Feed>, true, None::<Instant>);
    while !stop.load(Relaxed) {
        from.set_read_timeout(Some(if stream.waits() { NO_MORE } else { Duration::from_millis(100) }))?;
        match from.recv_from(&mut b) {
            Ok((n, who)) if who.ip() == *phone.ip() => {
                if seen.packets.fetch_add(1, Relaxed) == 0 {
                    write("2: the first packet is here");
                }
                stream.take(&b[..n], &mut out);
            }
            Ok(_) => {}
            // Windows says it here too if the phone did not take what was sent to it.
            Err(_) => out.extend(stream.rest()),
        }
        seen.lost.store(stream.lost, Relaxed);
        for c in out.drain(..) {
            match c {
                Came::Picture(p) => {
                    seen.pictures.fetch_add(1, Relaxed);
                    let whole = is_key(&p);
                    if broken && !whole {
                        continue;
                    }
                    let f = match &feed {
                        Some(f) => f,
                        None => {
                            let size = *lock(size);
                            let f = Feed::new(size, window.clone(), seen.clone()).context("Windows cannot play it")?;
                            window.show(MediaSource::CreateFromMediaStreamSource(&f.source)?, size, None);
                            feed.insert(f)
                        }
                    };
                    broken = !f.push(&p, whole)?;
                }
                Came::Lost => broken = true,
                Came::Aac(_) | Came::Plain(_) => _ = seen.sounds.fetch_add(1, Relaxed),
            }
        }
        if !broken {
            asked = None;
        } else if seen.packets.load(Relaxed) > 0 && asked.is_none_or(|t| t.elapsed() > ASKS) {
            asked = Some(Instant::now());
            let _ = key.send(());
        }
    }
    Ok(())
}

/// Pictures for the player of Windows, which asks for each.
struct Feed {
    source: MediaStreamSource,
    waits: Arc<Mutex<Waits>>,
    /// The time of the one before.
    last: Cell<Duration>,
    window: Window,
    seen: Arc<Seen>,
}

#[derive(Default)]
struct Waits {
    pictures: VecDeque<MediaStreamSample>,
    asks: Option<(MediaStreamSourceSampleRequest, MediaStreamSourceSampleRequestDeferral)>,
}

fn span(d: Duration) -> TimeSpan {
    TimeSpan { Duration: (d.as_nanos() / 100) as i64 }
}

impl Feed {
    fn new((w, h): (u32, u32), window: Window, seen: Arc<Seen>) -> windows::core::Result<Self> {
        let p = VideoEncodingProperties::CreateH264()?;
        p.SetWidth(w)?;
        p.SetHeight(h)?;
        p.FrameRate()?.SetNumerator(30)?;
        p.FrameRate()?.SetDenominator(1)?;
        let source = MediaStreamSource::CreateFromDescriptor(&VideoStreamDescriptor::Create(&p)?)?;
        source.SetCanSeek(false)?;
        source.SetBufferTime(TimeSpan::default())?;
        source.SetIsLive(true)?;
        let waits = Arc::<Mutex<Waits>>::default();
        let w = waits.clone();
        source.SampleRequested(&TypedEventHandler::new(move |_, a: Ref<MediaStreamSourceSampleRequestedEventArgs>| {
            let r = a.ok()?.Request()?;
            let mut w = lock(&w);
            match w.pictures.pop_front() {
                Some(p) => r.SetSample(&p)?,
                None => {
                    let later = r.GetDeferral()?;
                    w.asks = Some((r, later));
                }
            }
            Ok(())
        }))?;
        let s = seen.clone();
        source.SampleRendered(&TypedEventHandler::new(move |_, a: Ref<MediaStreamSourceSampleRenderedEventArgs>| {
            s.shown.fetch_add(1, Relaxed);
            let late = a.ok()?.SampleLag()?.Duration / 10_000;
            s.late.fetch_add(late.max(0) as u64, Relaxed);
            Ok(())
        }))?;
        Ok(Self { source, waits, last: Cell::default(), window, seen })
    }

    /// Whether it goes on from here. Otherwise only a whole picture helps.
    fn push(&self, data: &[u8], whole: bool) -> windows::core::Result<bool> {
        let at = (self.window.now() + AHEAD).max(self.last.get() + Duration::from_millis(5));
        self.last.set(at);
        let p = MediaStreamSample::CreateFromBuffer(&CryptographicBuffer::CreateFromByteArray(data)?, span(at))?;
        p.SetKeyFrame(whole)?;
        let (r, later) = {
            let mut w = lock(&self.waits);
            match w.asks.take() {
                Some(a) => a,
                None if w.pictures.len() >= MOST_WAITING => {
                    // This computer cannot keep up. Old ones are of no use.
                    self.seen.skipped.fetch_add(w.pictures.len() as u32 + 1, Relaxed);
                    w.pictures.clear();
                    return Ok(false);
                }
                None => {
                    w.pictures.push_back(p);
                    return Ok(true);
                }
            }
        };
        r.SetSample(&p)?;
        later.Complete()?;
        Ok(true)
    }
}
