//! What is on a screen, live on another device.
//!
//! The one that shows opens a stream: a header with the id of the show, then pictures, each
//! with its length (`u32`, little-endian), width and height (`u16`) and a byte of flags. The one
//! that looks tells for each picture when it has arrived, and when it is done with it. So the
//! first knows what the link carries and how far behind the second is, and makes pictures that
//! fit rather than letting them queue up, see [`pace`]: what one sees is never old. If there is
//! nothing to tell, it says that it is there, so that its radio stays awake for the next picture.
//!
//! A pointer is not part of the pictures. It moves more often than anything else, and has to be
//! where the hand is, so it goes ahead of them: its shape once, on the stream, and then only
//! where it is, in packets of its own.
//!
//! Links break: a phone goes from one network to another, or a hotspot takes a break. Then both
//! sides wait for the next link for a while, and the first one opens another stream there with the
//! same id. Whoever agreed to be seen did so for this device, and is told all the time that it is so.

mod choir;
mod clock;
mod coarse;
pub mod hand;
mod pace;
mod queue;
mod sight;
mod sound;
mod steps;

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}},
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, bail};
use parking_lot::{Mutex, MutexGuard};
use serde::{Deserialize, Serialize};
use tokio::{sync::{Notify, mpsc, watch}, time::timeout};
use tokio_util::sync::CancellationToken;

use crate::{
    flow::Nudge,
    node::{Inner, Node},
    proto::{DeviceKind, Msg, decode, encode, write_frame},
};
pub use choir::Choir;
pub(crate) use choir::Choirs;
pub(crate) use clock::here;
pub use coarse::Turn;
use coarse::Coarse;
pub use hand::Hand;
use pace::{Arrival, Gaps, Pace};
pub(crate) use sound::Ears;
pub use sound::{Ear, Voice};

const MAX_PICTURE: usize = 8 << 20;

// Flags of a picture.
const KEY: u8 = 1;
const HEVC: u8 = 2;
/// Not a picture of the screen, but of the pointer: its number (`u32`) and the point in it that
/// points (two `u16`), then a PNG.
const SHAPE: u8 = 4;
/// See [`Picture::half`].
const HALF: u8 = 8;

// Answers.
const SEEN: u8 = 1;
const KEY_WANTED: u8 = 2;
const GOT: u8 = 3;
/// The same with an [`Arrival`]: two `u32`, in microseconds.
const GOT_THEN: u8 = 4;
/// Like [`SEEN`], with how long it was looked at: a `u32`, in microseconds.
const SEEN_THEN: u8 = 5;
/// Nothing but that it is there, see [`AWAKE`].
const HERE: u8 = 6;

/// To save power, the radio of a computer sleeps as soon as it has had nothing to do for a tenth
/// of a second, and looks only now and then whether there is something for it. So whatever begins
/// to move would be seen a fifth of a second late, each time. Many stay awake as long as they have
/// something to say this often. Others do not, and then it takes the user to change that.
const AWAKE: Duration = Duration::from_millis(40);
/// Once in a while that is not worth the power.
const AWAKE_FOR: Duration = Duration::from_secs(30);
/// The other side confirms that. If it did not for so many times that long, the link is broken.
const BEAT: Duration = Duration::from_millis(250);
const MISSED: u32 = 8;
/// Says about a stream that what it brought comes by another one from now on.
const MOVED: u32 = 1;
/// While a picture is on its way that should have got there, see [`Nudge`].
const AGAIN: Duration = Duration::from_millis(80);

/// So long both sides wait for each other when their link is gone.
const BACK: Duration = Duration::from_secs(120);
/// Once there is another one, it should go on by then.
const GOES_ON: Duration = Duration::from_secs(8);
/// Until then there is nothing to do.
const AWAY: Duration = Duration::from_millis(100);
/// So many shapes of a pointer may have got lost with the last link.
const SHAPES: usize = 8;

#[derive(Serialize, Deserialize)]
struct Header {
    id: String,
    /// It wants to know when pictures arrive, and not only that they do.
    #[serde(default)]
    then: bool,
    /// And how long each one is looked at.
    #[serde(default)]
    looks: bool,
    /// If the link breaks, it goes on where there is another one, on another stream: the first one
    /// is number 0.
    #[serde(default)]
    stays: bool,
    #[serde(default)]
    n: u32,
}

/// H.264 or HEVC, Annex B, with the colours of BT.709 in their limited range.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Picture {
    pub width: u16,
    pub height: u16,
    /// It stands alone, with all it takes to begin with it.
    pub key: bool,
    pub hevc: bool,
    /// All there is to see is in the upper left quarter of it, half as wide and high as it is.
    /// Only for those who asked for it.
    pub half: bool,
    pub data: Vec<u8>,
}

/// What a pointer looks like.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PointerShape {
    /// Not 0.
    pub id: u32,
    /// The point in it that points.
    pub hot_x: u16,
    pub hot_y: u16,
    /// As large as on that screen, in its pixels.
    pub png: Vec<u8>,
}

/// What the link, and the one who looks, can take at the moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Room {
    /// Bytes a second.
    pub rate: f64,
    /// More than this in one picture may be more than fits, for all that is known.
    pub most: usize,
    /// How many seconds it is looked at, and how many more for each byte.
    pub each: f64,
    pub byte: f64,
}

impl Room {
    /// How large a picture may be that has to get through in that time, and to be seen in as much
    /// again: that begins while the next one is on its way.
    pub fn of(&self, time: Duration) -> usize {
        let time = time.as_secs_f64();
        // Whoever takes long for a small one, too, would gain nothing if it was even smaller.
        let seen = (time - self.each).max(time / 3.0) / self.byte.max(1e-12);
        ((self.rate * time).min(seen) as usize).min(self.most)
    }
}

/// Looks at the screen of another device. Called from threads of the network.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait Viewer: Send + Sync {
    /// May take as long as it needs to show it. False if it needs a key one to go on. Unless it
    /// is the `last` that has arrived so far, there is no need to show it, only to know it.
    fn on_picture(&self, picture: Picture, last: bool) -> bool;
    /// Comes before the pointer has it, but may be needed again much later.
    fn on_shape(&self, shape: PointerShape);
    /// Where the pointer is, in parts of the width and height of the pictures, and its shape. 0
    /// is none: it is hidden, or somewhere else.
    fn on_pointer(&self, x: f32, y: f32, shape: u32);
    /// Nothing is heard from there, although it should be. So what is seen is old, and nothing
    /// should be done on it. False when all is well again.
    fn on_quiet(&self, quiet: bool);
    /// No more will come. Called once.
    fn on_end(&self);
}

/// Told by whoever looks at the screen of this device.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait Watched: Send + Sync {
    fn on_key_wanted(&self);
    /// The link is gone, so nobody sees anything. False when there is another one, on which it
    /// goes on.
    fn on_away(&self, away: bool);
    /// Nobody looks any more. Called once.
    fn on_end(&self);
}

enum Out {
    Picture(Picture),
    Shape(PointerShape),
}

/// The link to whoever looks. When it breaks, there may soon be another one.
struct Link {
    conn: Mutex<quinn::Connection>,
    away: AtomicBool,
    /// What comes next has to be a picture that stands alone.
    anew: AtomicBool,
    /// How often the pointer has moved, and where to.
    pointed: Mutex<(u32, (f32, f32, u32))>,
}

impl Link {
    fn is_away(&self) -> bool {
        self.away.load(Relaxed)
    }

    fn point(&self, to: Option<(f32, f32, u32)>) {
        let mut p = self.pointed.lock();
        *p = (p.0.wrapping_add(1), to.unwrap_or(p.1));
        let (n, (x, y, shape)) = *p;
        if let Ok(b) = encode(&Msg::ScreenPointer { n, x, y, shape }) {
            let _ = self.conn.lock().send_datagram(b.into());
        }
    }

    fn goes_on(&self, conn: quinn::Connection) {
        *self.conn.lock() = conn;
        self.anew.store(true, Relaxed);
        self.away.store(false, Relaxed);
        // Phones have none.
        if self.pointed.lock().0 > 0 {
            self.point(None);
        }
    }
}

/// The screen of this device, while another one looks at it.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct Show {
    link: Arc<Link>,
    out: mpsc::UnboundedSender<Out>,
    pace: Arc<Mutex<Pace>>,
    /// For an encoder that chooses with [`Show::turn`], and what the last picture showed.
    coarse: Mutex<Coarse>,
    sight: Mutex<Vec<u8>>,
    stop: CancellationToken,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Show {
    /// False if nobody looks any more.
    pub fn send(&self, picture: Picture) -> bool {
        let l = &self.link;
        // Without the ones before, which are gone, this one would make no sense.
        let lost = l.is_away() || !picture.key && l.anew.load(Relaxed);
        if picture.data.len() > MAX_PICTURE || lost || self.stop.is_cancelled() {
            return !self.stop.is_cancelled();
        }
        l.anew.store(false, Relaxed);
        self.pace.lock().sent(Instant::now(), picture.data.len());
        self.out.send(Out::Picture(picture)).is_ok()
    }

    /// Another encoder makes the pictures from now on, so large. `exact` if it can be told how
    /// coarse each of them has to be, and `film` if they are those of a camera.
    pub fn encoder(&self, width: u32, height: u32, exact: bool, halves: bool, film: bool) {
        *self.coarse.lock() = Coarse::new(width, height, exact, halves, film);
        self.sight.lock().clear();
    }

    /// The next picture stands alone.
    pub fn whole(&self) {
        self.coarse.lock().whole();
        self.sight.lock().clear();
    }

    /// How many milliseconds are left until the encoder should get the next picture. `moves` if
    /// something is not as it was on the last one. `None` if nothing is left to be done until then.
    pub fn wait(&self, moves: bool) -> Option<u32> {
        if self.link.is_away() {
            return None;
        }
        let wait = self.coarse.lock().wait(Instant::now(), moves, &self.known())?;
        Some(wait.as_micros().div_ceil(1000) as u32)
    }

    /// Then: what to tell the encoder until something moves, see [`Turn::coarse`]. So it need not
    /// be told that when everybody waits for it.
    pub fn ready(&self) -> i32 {
        self.coarse.lock().ready(Instant::now())
    }

    /// What it should do with that. `sight` is what the picture shows, seen from far away: how
    /// bright each pair of lines is, in eight strips from the left to the right, and then the
    /// same for each pair of columns, in eight strips from the top to the bottom. Nothing if it
    /// shows the same as the last one.
    pub fn turn(&self, sight: Vec<u8>, lines: u32) -> Turn {
        let mut last = self.sight.lock();
        let moved = (!sight.is_empty()).then(|| sight::compare(&last, &sight, lines as usize));
        if moved.is_some() {
            *last = sight;
        }
        self.coarse.lock().turn(Instant::now(), moved, &self.known())
    }

    /// How large the picture with [`Turn::number`] got. To be called before it is sent.
    pub fn made(&self, number: u32, bytes: u32) {
        self.coarse.lock().made(Instant::now(), number, bytes as usize);
    }

    /// How large video that sets its own sizes may be, in bits per second.
    pub fn rate(&self) -> u32 {
        self.pace.lock().rate(Instant::now()) as u32
    }

    /// What is known about the link and the one who looks, in short. For logs.
    pub fn about(&self) -> String {
        self.pace.lock().about(Instant::now())
    }

    pub fn stop(&self) {
        self.stop.cancel();
    }
}

impl Show {
    /// What is known by now about the link and the one who looks.
    fn known(&self) -> MutexGuard<'_, Pace> {
        let packets = self.link.conn.lock().stats().udp_rx.datagrams;
        let mut pace = self.pace.lock();
        pace.signs(Instant::now(), packets);
        pace
    }

    /// How long to wait until the next picture would get there in good time. One that is taken a
    /// little later is worth more than one that waits on its way.
    pub fn pause(&self) -> Duration {
        if self.link.is_away() { AWAY } else { self.known().wait(Instant::now()) }
    }

    pub fn room(&self) -> Room {
        self.known().room(Instant::now())
    }

    /// Only for those who said that they draw it.
    pub fn shape(&self, shape: PointerShape) {
        let _ = self.out.send(Out::Shape(shape));
    }

    /// See [`Viewer::on_pointer`]. It may get lost, but it never waits for anything.
    pub fn point(&self, x: f32, y: f32, shape: u32) {
        self.link.point(Some((x, y, shape)));
    }
}

impl Drop for Show {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

struct Watching {
    peer: String,
    viewer: Arc<dyn Viewer>,
    stop: CancellationToken,
    key_wanted: Notify,
    /// Its pictures come on this stream, the first of which is 1. There is a new one after each
    /// link that broke. 0 if none has come yet, and [`OVER`] if none will do any more.
    stream: watch::Sender<u64>,
    /// Held by the one that reads it.
    reads: tokio::sync::Mutex<()>,
    /// The last place of the pointer that is known. They may overtake each other.
    pointed: Mutex<Option<u32>>,
    /// What the viewer was told last, see [`Viewer::on_quiet`].
    quiet: AtomicBool,
}

const OVER: u64 = u64::MAX;

impl Watching {
    fn has_begun(&self) -> bool {
        *self.stream.borrow() != 0
    }

    fn quiet(&self, on: bool) {
        if self.quiet.swap(on, Relaxed) != on {
            self.viewer.on_quiet(on);
        }
    }

    /// It goes on there, unless it does so on a later one.
    fn goes_on(&self, n: u64) -> bool {
        self.stream.send_if_modified(|s| {
            let later = n > *s;
            *s = n.max(*s);
            later
        })
    }

    /// Nothing more comes there. False if it goes on elsewhere.
    fn ends(&self, n: u64) -> bool {
        self.stream.send_if_modified(|s| {
            let last = *s == n;
            if last {
                *s = OVER;
            }
            last
        })
    }
}

#[derive(Default)]
pub(crate) struct Screens(Mutex<HashMap<String, Arc<Watching>>>);

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Node {
    /// Gets ready for the screen of `peer`. To be called before asking for it: pictures that
    /// nobody waits for are refused.
    pub fn watch_screen(&self, peer: String, id: String, viewer: Arc<dyn Viewer>) {
        let w = Watching {
            peer,
            viewer,
            stop: CancellationToken::new(),
            key_wanted: Notify::new(),
            stream: watch::Sender::new(0),
            reads: Default::default(),
            pointed: Mutex::new(None),
            quiet: AtomicBool::new(false),
        };
        self.inner().screens.0.lock().insert(id, Arc::new(w));
    }

    /// Asks for a picture to begin with, when the last ones were not looked at.
    pub fn refresh_screen(&self, id: String) {
        if let Some(w) = self.inner().screens.0.lock().get(&id) {
            w.key_wanted.notify_one();
        }
    }

    pub fn stop_watching(&self, id: String) {
        self.inner().end_watching(&id);
    }

    /// To use `peer` by its screen, which is seen here as `id`. It says with
    /// [`Msg::ScreenHands`] whether it can be used.
    pub fn use_screen(&self, peer: String, id: String) -> Arc<Hand> {
        self.hand(peer, id, false)
    }

    /// The pointer of this device goes on to `peer`, see [`Msg::Visit`].
    pub fn visit(&self, peer: String, id: String) -> Arc<Hand> {
        self.hand(peer, id, true)
    }

    /// Lets `peer` see pictures of this screen. The user must have agreed. `stays`: also when the
    /// link breaks and there soon is another one. `None` if it is not connected.
    pub fn show_screen(&self, peer: String, id: String, stays: bool, watched: Arc<dyn Watched>) -> Option<Arc<Show>> {
        let link = Arc::new(Link {
            conn: Mutex::new(self.inner().connection(&peer)?),
            away: AtomicBool::new(false),
            anew: AtomicBool::new(false),
            pointed: Default::default(),
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let (pace, stop) = (Arc::new(Mutex::new(Pace::new(Instant::now()))), CancellationToken::new());
        let show = Show { link: link.clone(), out: tx, pace: pace.clone(), coarse: Mutex::new(Coarse::new(0, 0, false, false, false)), sight: Default::default(), stop: stop.clone() };
        let inner = self.inner().clone();
        self.inner().runtime.spawn(async move {
            let r = tokio::select! {
                r = inner.send_screen(&peer, id, stays, rx, &link, &pace, &*watched) => r,
                _ = stop.cancelled() => Ok(()),
            };
            if let Err(e) = r {
                tracing::debug!("nobody looks at the screen any more: {e:#}");
            }
            stop.cancel();
            let _ = tokio::task::spawn_blocking(move || watched.on_end()).await;
        });
        Some(Arc::new(show))
    }
}

/// What there is to send.
struct Outs {
    rx: mpsc::UnboundedReceiver<Out>,
    /// The last shapes that were sent, and how many of them are to be sent again.
    shapes: VecDeque<PointerShape>,
    again: usize,
}

impl Outs {
    async fn next(&mut self) -> Option<Out> {
        if let Some(s) = self.again.checked_sub(1).and_then(|i| self.shapes.iter().nth_back(i)) {
            self.again -= 1;
            return Some(Out::Shape(s.clone()));
        }
        let next = self.rx.recv().await;
        if let Some(Out::Shape(s)) = &next {
            self.shapes.push_back(s.clone());
            if self.shapes.len() > SHAPES {
                self.shapes.pop_front();
            }
        }
        next
    }
}

/// Both ways of a stream with pictures. One that just ends says that there is nothing more to see.
/// If it `moves` to another link, whoever looks may not know of that link yet.
struct Way<'a> {
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    moves: &'a AtomicBool,
}

impl Drop for Way<'_> {
    fn drop(&mut self) {
        if self.moves.load(Relaxed) {
            let _ = self.send.reset(MOVED.into());
            let _ = self.recv.stop(MOVED.into());
        }
    }
}

/// Whether that is what whoever shows the screen said.
fn has_moved(e: &anyhow::Error) -> bool {
    use quinn::{ReadError, ReadExactError, WriteError};
    let code = match (e.downcast_ref(), e.downcast_ref(), e.downcast_ref()) {
        (Some(ReadError::Reset(c)), ..) | (_, Some(ReadExactError::ReadError(ReadError::Reset(c))), _) | (.., Some(WriteError::Stopped(c))) => *c,
        _ => return false,
    };
    code == MOVED.into()
}

async fn send_pictures(conn: &quinn::Connection, header: &Header, outs: &mut Outs, pace: &Mutex<Pace>, watched: &dyn Watched, moves: &AtomicBool) -> Result<()> {
    let (send, recv) = conn.open_bi().await?;
    let mut way = Way { send, recv, moves };
    let Way { send, recv, .. } = &mut way;
    // Before files, after messages.
    let _ = send.set_priority(1);
    write_frame(send, header).await?;
    let sent = Notify::new();
    let pictures = async {
        while let Some(o) = outs.next().await {
            let (len, width, height, flags) = match &o {
                Out::Picture(p) => {
                    (p.data.len(), p.width, p.height, if p.key { KEY } else { 0 } | if p.hevc { HEVC } else { 0 } | if p.half { HALF } else { 0 })
                }
                Out::Shape(s) => (s.png.len() + 8, 0, 0, SHAPE),
            };
            let mut head = Vec::with_capacity(17);
            head.extend_from_slice(&(len as u32).to_le_bytes());
            head.extend_from_slice(&width.to_le_bytes());
            head.extend_from_slice(&height.to_le_bytes());
            head.push(flags);
            if let Out::Shape(s) = &o {
                head.extend_from_slice(&s.id.to_le_bytes());
                head.extend_from_slice(&s.hot_x.to_le_bytes());
                head.extend_from_slice(&s.hot_y.to_le_bytes());
            }
            send.write_all(&head).await?;
            sent.notify_one();
            send.write_chunk(match o { Out::Picture(p) => p.data, Out::Shape(s) => s.png }.into()).await?;
        }
        anyhow::Ok(())
    };
    let nudges = async {
        let Some(nudge) = Nudge::on(conn) else { return std::future::pending().await };
        loop {
            sent.notified().await;
            loop {
                tokio::time::sleep(AGAIN).await;
                let lost = pace.lock().on_way(Instant::now());
                match lost {
                    None => break,
                    Some(true) => nudge.give(conn),
                    Some(false) => {}
                }
            }
        }
    };
    let answers = async {
        let mut b = [0; 1];
        let us = |b: [u8; 4]| Duration::from_micros(u32::from_le_bytes(b).into());
        loop {
            recv.read_exact(&mut b).await?;
            match b[0] {
                GOT => pace.lock().got(Instant::now(), None),
                GOT_THEN => {
                    let mut b = [[0; 4]; 2];
                    recv.read_exact(b.as_flattened_mut()).await?;
                    pace.lock().got(Instant::now(), Some(Arrival { took: us(b[0]), after: us(b[1]) }));
                }
                SEEN => pace.lock().seen(Instant::now(), None),
                SEEN_THEN => {
                    let mut b = [0; 4];
                    recv.read_exact(&mut b).await?;
                    pace.lock().seen(Instant::now(), Some(us(b)));
                }
                KEY_WANTED => watched.on_key_wanted(),
                _ => {}
            }
        }
    };
    tokio::select! { r = pictures => r, r = answers => r, () = nudges => Ok(()) }
}

/// Whoever closed it did so for good.
fn is_goodbye(conn: &quinn::Connection) -> bool {
    matches!(conn.close_reason(), Some(quinn::ConnectionError::ApplicationClosed(c)) if matches!(&c.reason[..], b"bye" | b"unpaired"))
}

impl Node {
    fn hand(&self, peer: String, id: String, visits: bool) -> Arc<Hand> {
        let fingers = self.peers().iter().any(|p| p.id == peer && matches!(p.kind, DeviceKind::Phone | DeviceKind::Tablet));
        let inner = self.inner().clone();
        let runtime = inner.runtime.clone();
        Arc::new(Hand::new(id, fingers, visits, runtime, move |m| {
            inner.send(&peer, m);
        }))
    }
}

impl Inner {
    /// On one link after the other, until whoever looks has seen enough, or does not come back.
    async fn send_screen(&self, peer: &str, id: String, stays: bool, rx: mpsc::UnboundedReceiver<Out>, link: &Link, pace: &Mutex<Pace>, watched: &dyn Watched) -> Result<()> {
        let mut outs = Outs { rx, shapes: VecDeque::new(), again: 0 };
        let mut header = Header { id, then: true, looks: true, stays, n: 0 };
        loop {
            let conn = link.conn.lock().clone();
            let moves = AtomicBool::new(false);
            let r = tokio::select! {
                r = send_pictures(&conn, &header, &mut outs, pace, watched, &moves) => r,
                // Whichever is newer is better, and the other one will soon be closed.
                () = async {
                    self.another_way(peer, &conn).await;
                    moves.store(true, Relaxed);
                }, if stays => Err(anyhow!("there is another link")),
            };
            let Err(e) = r else { return Ok(()) };
            let mut next = self.other_way(peer, &conn);
            if !stays || is_goodbye(&conn) || next.is_none() && conn.close_reason().is_none() {
                return Err(e);
            }
            link.away.store(true, Relaxed);
            if next.is_none() {
                tracing::debug!("whoever looks at the screen is out of reach: {e:#}");
                watched.on_away(true);
                next = timeout(BACK, self.another_way(peer, &conn)).await.ok().flatten();
                if next.is_some() {
                    watched.on_away(false);
                }
            }
            let Some(next) = next else { bail!("they did not come back") };
            tracing::debug!("the screen is shown on another link");
            header.n += 1;
            outs.again = outs.shapes.len();
            // It may be another network, which carries more or less.
            *pace.lock() = Pace::new(Instant::now());
            link.goes_on(next);
            watched.on_key_wanted();
        }
    }

    fn end_watching(&self, id: &str) {
        if let Some(w) = self.screens.0.lock().remove(id) {
            w.stop.cancel();
            // Otherwise the stream says so when it is done.
            if w.ends(0) {
                self.runtime.spawn_blocking(move || w.viewer.on_end());
            }
        }
    }

    /// Whoever is gone answers no more. What has begun may go on once there is another link, unless
    /// it is about `all`.
    pub(crate) fn end_screens_of(&self, peer: &str, all: bool) {
        let ends = |w: &Watching| w.peer == peer && (all || !w.has_begun());
        let ids: Vec<_> = self.screens.0.lock().iter().filter(|(_, w)| ends(w)).map(|(id, _)| id.clone()).collect();
        for id in ids {
            self.end_watching(&id);
        }
    }

    /// Where the pointer of `peer` is, whose screen may be seen here.
    pub(crate) fn pointed(&self, peer: &str, n: u32, (x, y): (f32, f32), shape: u32) {
        let w = self.screens.0.lock().values().find(|w| w.peer == peer && w.has_begun()).cloned();
        let Some(w) = w else { return };
        let mut last = w.pointed.lock();
        if last.is_none_or(|l| n.wrapping_sub(l) as i32 > 0) {
            *last = Some(n);
            w.viewer.on_pointer(x, y, shape);
        }
    }

    /// Another device has opened a stream for pictures.
    pub(crate) async fn receive_screen(
        &self,
        peer: String,
        conn: quinn::Connection,
        mut send: quinn::SendStream,
        mut recv: quinn::RecvStream,
        first: &[u8],
    ) {
        let Ok(h) = decode::<Header>(first) else { return };
        let n = u64::from(h.n) + 1;
        let w = self.screens.0.lock().get(&h.id).filter(|w| w.peer == peer).cloned();
        let Some(w) = w.filter(|w| w.goes_on(n)) else {
            tracing::warn!("refusing a screen that nobody asked for");
            return;
        };
        let mut streams = w.stream.subscribe();
        let r = tokio::select! {
            r = async {
                // Another one may still wait for a link that is gone.
                let _one = w.reads.lock().await;
                receive_pictures(&w, &h, &conn, &mut send, &mut recv).await
            } => r,
            _ = w.stop.cancelled() => Ok(()),
            // It goes on there.
            _ = streams.wait_for(|s| *s > n) => return,
        };
        if let Err(e) = r {
            tracing::debug!("the screen has ended: {e:#}");
            let broken = has_moved(&e) || conn.close_reason().is_some() || self.other_way(&peer, &conn).is_some();
            if h.stays && broken && !is_goodbye(&conn) {
                w.quiet(true);
                tokio::select! {
                    _ = streams.wait_for(|s| *s > n) => return,
                    _ = w.stop.cancelled() => {}
                    () = async {
                        if let Ok(Some(_)) = timeout(BACK, self.another_way(&peer, &conn)).await {
                            tokio::time::sleep(GOES_ON).await;
                        }
                    } => tracing::debug!("it does not go on"),
                }
            }
        }
        if !w.ends(n) {
            return;
        }
        self.screens.0.lock().remove(&h.id);
        let _ = send.reset(0u32.into());
        let _ = recv.stop(0u32.into());
        let _ = tokio::task::spawn_blocking(move || w.viewer.on_end()).await;
    }
}

/// The way back from the one that looks.
struct Answers<'a> {
    send: tokio::sync::Mutex<&'a mut quinn::SendStream>,
    last: Mutex<Instant>,
}

impl Answers<'_> {
    async fn say(&self, answer: &[u8]) -> Result<()> {
        self.send.lock().await.write_all(answer).await?;
        *self.last.lock() = Instant::now();
        Ok(())
    }
}

/// How a screen comes in, for the log.
struct Seen {
    since: Instant,
    pictures: u32,
    bytes: usize,
    /// So long the slowest of them took to come in, and so long it took until the next one began,
    /// of those that belong to the same movement.
    slowest: Duration,
    stop: Duration,
}

impl Seen {
    fn new() -> Self {
        Self { since: Instant::now(), pictures: 0, bytes: 0, slowest: Duration::ZERO, stop: Duration::ZERO }
    }

    fn count(&mut self, bytes: usize, took: Duration, stop: Duration, conn: &quinn::Connection) {
        self.pictures += 1;
        self.bytes += bytes;
        self.slowest = self.slowest.max(took);
        if stop < Duration::from_secs(1) {
            self.stop = self.stop.max(stop);
        }
        let time = self.since.elapsed();
        if time > Duration::from_secs(10) {
            tracing::debug!(
                "seen: {} pictures and {} KB in {:.0} s, the slowest took {} ms, the longest stop {} ms; {} ms there and back",
                self.pictures,
                self.bytes / 1000,
                time.as_secs_f64(),
                self.slowest.as_millis(),
                self.stop.as_millis(),
                conn.rtt().as_millis()
            );
            *self = Self::new();
        }
    }
}

async fn receive_pictures(
    w: &Watching,
    wants: &Header,
    conn: &quinn::Connection,
    send: &mut quinn::SendStream,
    recv: &mut quinn::RecvStream,
) -> Result<()> {
    let answers = Answers { send: tokio::sync::Mutex::new(send), last: Mutex::new(Instant::now()) };
    let (came, news) = (Mutex::new(Instant::now()), Notify::new());
    // After another link, what is seen is old until there is something new.
    let is_old = AtomicBool::new(wants.n > 0);
    let us = |d: Duration| u32::try_from(d.as_micros()).unwrap_or(u32::MAX).to_le_bytes();
    let wishes = async {
        loop {
            w.key_wanted.notified().await;
            answers.say(&[KEY_WANTED]).await?;
        }
    };
    let awake = async {
        loop {
            let last = *answers.last.lock();
            tokio::time::sleep_until((last + AWAKE).into()).await;
            if came.lock().elapsed() > AWAKE_FOR {
                news.notified().await;
            } else if *answers.last.lock() == last {
                answers.say(&[HERE]).await?;
            }
        }
    };
    let listening = async {
        let (mut heard, mut missed) = (0, 0);
        loop {
            tokio::time::sleep(BEAT).await;
            let now = conn.stats().udp_rx.datagrams;
            // Who says nothing gets no answer.
            let asks = answers.last.lock().elapsed() < BEAT;
            missed = if asks && now == heard { missed + 1 } else { 0 };
            heard = now;
            w.quiet(missed >= MISSED || is_old.load(Relaxed));
        }
    };
    // As many as come before the one that is being looked at is done with.
    let (tx, mut rx) = mpsc::channel(pace::MOST_WAITING);
    let arriving = async {
        let (mut before, mut gaps, mut seen) = (Instant::now(), Gaps::default(), Seen::new());
        loop {
            let mut head = [0; 9];
            recv.read_exact(&mut head).await?;
            let first = Instant::now();
            let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
            if len > MAX_PICTURE {
                bail!("a picture of {len} bytes");
            }
            let mut data = vec![0; len];
            let (mut filled, mut all, mut took) = (0, first, Duration::ZERO);
            while filled < len {
                let Some(n) = recv.read(&mut data[filled..]).await? else { bail!("half a picture") };
                filled += n;
                took += gaps.count(all.elapsed(), n);
                all = Instant::now();
            }
            if head[8] & SHAPE != 0 {
                if len > 8 {
                    let png = data.split_off(8);
                    let id = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
                    let at = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
                    w.viewer.on_shape(PointerShape { id, hot_x: at(4), hot_y: at(6), png });
                }
                continue;
            }
            let mut answer = vec![if wants.then { GOT_THEN } else { GOT }];
            if wants.then {
                answer.extend(us(took));
                answer.extend(us(first - before));
            }
            seen.count(len, all - first, first - before, conn);
            before = all;
            *came.lock() = all;
            news.notify_one();
            answers.say(&answer).await?;
            let picture = Picture {
                width: u16::from_le_bytes([head[4], head[5]]),
                height: u16::from_le_bytes([head[6], head[7]]),
                key: head[8] & KEY != 0,
                hevc: head[8] & HEVC != 0,
                half: head[8] & HALF != 0,
                data,
            };
            // Full only if the other side sends more than it should: then it has to wait.
            let _ = tx.send(picture).await;
        }
    };
    let looking = async {
        while let Some(picture) = rx.recv().await {
            let (v, last, begun) = (w.viewer.clone(), rx.is_empty(), Instant::now());
            let good = tokio::task::spawn_blocking(move || v.on_picture(picture, last)).await?;
            if is_old.swap(false, Relaxed) {
                w.quiet(false);
            }
            let mut answer = vec![if wants.looks { SEEN_THEN } else { SEEN }];
            if wants.looks {
                answer.extend(us(begun.elapsed()));
            }
            if !good {
                answer.push(KEY_WANTED);
            }
            answers.say(&answer).await?;
        }
        anyhow::Ok(())
    };
    tokio::select! { r = arriving => r, r = looking => r, r = wishes => r, r = awake => r, () = listening => Ok(()) }
}
