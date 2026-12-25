//! What is on a screen, live on another device.
//!
//! The one that shows opens a stream: a header with the id of the show, then pictures, each
//! with its length (`u32`, little-endian), width and height (`u16`) and a byte of flags. The one
//! that looks answers with one byte for each picture that has arrived, and one for each that it
//! is done with. So the first knows how far behind the second is, and takes smaller or fewer
//! pictures rather than letting them queue up, see [`Pace`]: what one sees is never old.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}},
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::{
    node::{Inner, Node},
    proto::{read_frame, write_frame},
};

const MAX_PICTURE: usize = 8 << 20;
const KEY: u8 = 1;
const SEEN: u8 = 1;
const KEY_WANTED: u8 = 2;
const GOT: u8 = 3;

/// How much there may be on the way, in time. A radio that takes naps, to save power or because
/// something else uses it, holds everything back for a tenth of a second and more, and then
/// delivers it at once. Waiting for answers through that would make a slow show of a fast link.
const PATIENCE: Duration = Duration::from_millis(300);
const MOST_WAITING: usize = 40;
const ASK_AGAIN: Duration = Duration::from_millis(12);
/// Bits per second.
const LEAST: f64 = 1.5e6;
const BEGIN: f64 = 16e6;
const MOST: f64 = 40e6;
/// What may be sent ahead of the rate, for pictures that are larger than others.
const AHEAD: Duration = Duration::from_millis(50);
/// Pictures a second. A little more than screens have, so that it is them who set the beat.
const OFTEN: f64 = 125.0;
/// Nothing at all for this long is a stop. It says nothing about how much fits between stops.
const STOP: Duration = Duration::from_millis(120);
const JUDGED_EVERY: Duration = Duration::from_millis(500);
/// A queue this long, all the time, is one that we fill.
const QUEUE: Duration = Duration::from_millis(50);

/// Finds out whether things queue up on some part of the way, from how long they take.
///
/// Slowness alone means nothing, see [`PATIENCE`]. But where it is full everything is late, and
/// where there are only naps some is still fast, so the fastest of each half second tells them
/// apart.
struct Way {
    /// When the ones that are on it began, and their size.
    on: VecDeque<(Instant, usize)>,
    since: Instant,
    ended: Instant,
    fastest: Option<Duration>,
    /// Sizes that got to the end, in this half second.
    through: usize,
    /// The least it ever takes.
    floor: Duration,
    /// How many of those on it were held up by a stop, and are late for no other reason.
    held: usize,
}

struct Verdict {
    queue: Duration,
    /// What gets through in a second.
    flow: f64,
}

impl Way {
    fn new(now: Instant) -> Self {
        Self { on: VecDeque::new(), since: now, ended: now, fastest: None, through: 0, floor: Duration::MAX, held: 0 }
    }

    fn begin(&mut self, now: Instant, size: usize) {
        if self.on.is_empty() && now.duration_since(self.ended) > JUDGED_EVERY {
            // Nothing moved for a while, which says nothing about the way.
            (self.since, self.fastest, self.through) = (now, None, 0);
        }
        self.on.push_back((now, size));
    }

    fn end(&mut self, now: Instant) -> Option<Verdict> {
        let (t, size) = self.on.pop_front()?;
        let quiet = now.duration_since(self.ended.max(t));
        self.ended = now;
        if quiet > STOP {
            self.held = self.on.len() + 1;
        }
        self.through += size;
        if self.held > 0 {
            self.held -= 1;
            return None;
        }
        let took = now.duration_since(t);
        let fastest = self.fastest.map_or(took, |f| f.min(took));
        self.fastest = Some(fastest);
        self.floor = self.floor.min(took);
        let over = now.duration_since(self.since);
        if over < JUDGED_EVERY {
            return None;
        }
        let v = Verdict { queue: fastest - self.floor, flow: self.through as f64 / over.as_secs_f64() };
        (self.since, self.fastest, self.through) = (now, None, 0);
        Some(v)
    }

    fn stuck(&self, now: Instant) -> bool {
        self.on.front().is_some_and(|(t, _)| now.duration_since(*t) >= PATIENCE)
    }
}

/// How large and how many the pictures may be.
struct Pace {
    link: Way,
    /// From arriving there to being seen.
    view: Way,
    rate: f64,
    /// The rate that turned out to be all there is.
    full: f64,
    /// All that was sent is paid for at this time, going by the rate.
    paid: Instant,
    /// Pictures a second.
    often: f64,
    last: Option<Instant>,
}

impl Pace {
    fn new(now: Instant) -> Self {
        Self { link: Way::new(now), view: Way::new(now), rate: BEGIN, full: MOST, paid: now, often: OFTEN, last: None }
    }

    /// How long the next picture should wait. When something is stuck nobody knows: then it is
    /// how soon to ask again.
    fn wait(&self, now: Instant) -> Duration {
        let gap = Duration::from_secs_f64(1.0 / self.often);
        let gap = self.last.map_or(Duration::ZERO, |t| (t + gap).saturating_duration_since(now));
        let wait = gap.max(self.paid.saturating_duration_since(now).saturating_sub(AHEAD));
        let full = self.link.on.len() + self.view.on.len() >= MOST_WAITING;
        if full || self.link.stuck(now) || self.view.stuck(now) { wait.max(ASK_AGAIN) } else { wait }
    }

    fn ready(&self, now: Instant) -> bool {
        self.wait(now).is_zero()
    }

    fn sent(&mut self, now: Instant, bytes: usize) {
        self.link.begin(now, bytes);
        self.last = Some(now);
        self.paid = self.paid.max(now) + Duration::from_secs_f64(bytes as f64 * 8.0 / self.rate);
    }

    fn got(&mut self, now: Instant) {
        self.view.begin(now, 1);
        let Some(v) = self.link.end(now) else { return };
        let got = v.flow * 8.0;
        if v.queue > QUEUE {
            self.rate = (got * 0.8).clamp(self.rate * 0.5, self.rate * 0.85);
            self.full = got;
        } else if v.queue < QUEUE / 2 {
            // Carefully where it was full before, which may have changed since.
            self.rate *= if self.rate < self.full * 0.85 { 1.15 } else { 1.02 };
            self.full = (self.full * 1.01).min(MOST);
        }
        self.rate = self.rate.clamp(LEAST, MOST);
        tracing::debug!(queue = ?v.queue, floor = ?self.link.floor, on_link = self.link.on.len(), mbit = got / 1e6, rate = self.rate / 1e6, often = self.often, "screen: link");
    }

    fn seen(&mut self, now: Instant) {
        let Some(v) = self.view.end(now) else { return };
        if v.queue > QUEUE / 2 {
            self.often = v.flow * 0.9;
        } else {
            self.often *= 1.05;
        }
        self.often = self.often.clamp(5.0, OFTEN);
        tracing::debug!(queue = ?v.queue, floor = ?self.view.floor, seen = v.flow, often = self.often, "screen: viewer");
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    id: String,
}

/// H.264, Annex B.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Picture {
    pub width: u16,
    pub height: u16,
    /// It stands alone, with all it takes to begin with it.
    pub key: bool,
    pub data: Vec<u8>,
}

/// Looks at the screen of another device. Called from threads of the network.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait Viewer: Send + Sync {
    /// May take as long as it needs to show it. False if it needs a key one to go on. Unless it
    /// is the `last` that has arrived so far, there is no need to show it, only to know it.
    fn on_picture(&self, picture: Picture, last: bool) -> bool;
    /// No more will come. Called once.
    fn on_end(&self);
}

/// Told by whoever looks at the screen of this device.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait Watched: Send + Sync {
    fn on_key_wanted(&self);
    /// Nobody looks any more. Called once.
    fn on_end(&self);
}

/// The screen of this device, while another one looks at it.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct Show {
    pictures: mpsc::UnboundedSender<Picture>,
    pace: Arc<Mutex<Pace>>,
    stop: CancellationToken,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Show {
    /// False if nobody looks any more.
    pub fn send(&self, picture: Picture) -> bool {
        if picture.data.len() > MAX_PICTURE || self.stop.is_cancelled() {
            return !self.stop.is_cancelled();
        }
        self.pace.lock().sent(Instant::now(), picture.data.len());
        self.pictures.send(picture).is_ok()
    }

    /// Whether the next picture would get there in good time. If not, one taken a little later
    /// is worth more.
    pub fn ready(&self) -> bool {
        self.pace.lock().ready(Instant::now())
    }

    /// How many milliseconds are left until then. A few of them do not matter to an encoder that
    /// is fed by the display.
    pub fn wait(&self) -> u32 {
        self.pace.lock().wait(Instant::now()).as_micros().div_ceil(1000) as u32
    }

    /// How large the video may be to get there without delay, in bits per second.
    pub fn rate(&self) -> u32 {
        self.pace.lock().rate as u32
    }

    pub fn stop(&self) {
        self.stop.cancel();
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
    /// Its pictures come. There is only one stream for each.
    open: AtomicBool,
}

#[derive(Default)]
pub(crate) struct Screens(Mutex<HashMap<String, Arc<Watching>>>);

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Node {
    /// Gets ready for the screen of `peer`. To be called before asking for it: pictures that
    /// nobody waits for are refused.
    pub fn watch_screen(&self, peer: String, id: String, viewer: Arc<dyn Viewer>) {
        let w = Watching { peer, viewer, stop: CancellationToken::new(), key_wanted: Notify::new(), open: AtomicBool::new(false) };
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

    /// Lets `peer` see pictures of this screen. The user must have agreed. `None` if it is not
    /// connected.
    pub fn show_screen(&self, peer: String, id: String, watched: Arc<dyn Watched>) -> Option<Arc<Show>> {
        let conn = self.inner().connection(&peer)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let (pace, stop) = (Arc::new(Mutex::new(Pace::new(Instant::now()))), CancellationToken::new());
        let show = Show { pictures: tx, pace: pace.clone(), stop: stop.clone() };
        self.inner().runtime.spawn(async move {
            let r = tokio::select! {
                r = send_pictures(conn, id, rx, &pace, &*watched) => r,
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

async fn send_pictures(
    conn: quinn::Connection,
    id: String,
    mut rx: mpsc::UnboundedReceiver<Picture>,
    pace: &Mutex<Pace>,
    watched: &dyn Watched,
) -> Result<()> {
    let (mut send, mut recv) = conn.open_bi().await?;
    // Before files, after messages.
    let _ = send.set_priority(1);
    write_frame(&mut send, &Header { id }).await?;
    let pictures = async {
        while let Some(p) = rx.recv().await {
            let mut head = [0; 9];
            head[..4].copy_from_slice(&(p.data.len() as u32).to_le_bytes());
            head[4..6].copy_from_slice(&p.width.to_le_bytes());
            head[6..8].copy_from_slice(&p.height.to_le_bytes());
            head[8] = if p.key { KEY } else { 0 };
            send.write_all(&head).await?;
            send.write_chunk(p.data.into()).await?;
        }
        anyhow::Ok(())
    };
    let answers = async {
        let mut b = [0; 1];
        loop {
            recv.read_exact(&mut b).await?;
            match b[0] {
                GOT => pace.lock().got(Instant::now()),
                SEEN => pace.lock().seen(Instant::now()),
                KEY_WANTED => watched.on_key_wanted(),
                _ => {}
            }
        }
    };
    tokio::select! { r = pictures => r, r = answers => r }
}

impl Inner {
    fn end_watching(&self, id: &str) {
        if let Some(w) = self.screens.0.lock().remove(id) {
            w.stop.cancel();
            // Otherwise the stream says so when it is done.
            if !w.open.swap(true, Relaxed) {
                self.runtime.spawn_blocking(move || w.viewer.on_end());
            }
        }
    }

    /// Whoever is gone shows nothing more, also if it never began.
    pub(crate) fn end_screens_of(&self, peer: &str) {
        let ids: Vec<_> =
            self.screens.0.lock().iter().filter(|(_, w)| w.peer == peer).map(|(id, _)| id.clone()).collect();
        for id in ids {
            self.end_watching(&id);
        }
    }

    /// Another device has opened a stream for pictures.
    pub(crate) async fn receive_screen(&self, peer: String, mut send: quinn::SendStream, mut recv: quinn::RecvStream) {
        let Ok(h) = read_frame::<Header>(&mut recv).await else { return };
        let w = self.screens.0.lock().get(&h.id).filter(|w| w.peer == peer).cloned();
        let Some(w) = w.filter(|w| !w.open.swap(true, Relaxed)) else {
            tracing::warn!("refusing a screen that nobody asked for");
            return;
        };
        let r = tokio::select! {
            r = receive_pictures(&w, &mut send, &mut recv) => r,
            _ = w.stop.cancelled() => Ok(()),
        };
        if let Err(e) = r {
            tracing::debug!("the screen has ended: {e:#}");
        }
        self.screens.0.lock().remove(&h.id);
        let _ = send.reset(0u32.into());
        let _ = recv.stop(0u32.into());
        let _ = tokio::task::spawn_blocking(move || w.viewer.on_end()).await;
    }
}

async fn receive_pictures(
    w: &Watching,
    send: &mut quinn::SendStream,
    recv: &mut quinn::RecvStream,
) -> Result<()> {
    let send = tokio::sync::Mutex::new(send);
    let wishes = async {
        loop {
            w.key_wanted.notified().await;
            send.lock().await.write_all(&[KEY_WANTED]).await?;
        }
    };
    // As many as come before the one that is being looked at is done with.
    let (tx, mut rx) = mpsc::channel(MOST_WAITING);
    let arriving = async {
        loop {
            let mut head = [0; 9];
            recv.read_exact(&mut head).await?;
            let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
            if len > MAX_PICTURE {
                bail!("a picture of {len} bytes");
            }
            let mut data = vec![0; len];
            recv.read_exact(&mut data).await?;
            send.lock().await.write_all(&[GOT]).await?;
            let picture = Picture {
                width: u16::from_le_bytes([head[4], head[5]]),
                height: u16::from_le_bytes([head[6], head[7]]),
                key: head[8] & KEY != 0,
                data,
            };
            // Full only if the other side sends more than it should: then it has to wait.
            let _ = tx.send(picture).await;
        }
    };
    let looking = async {
        while let Some(picture) = rx.recv().await {
            let (v, last) = (w.viewer.clone(), rx.is_empty());
            let good = tokio::task::spawn_blocking(move || v.on_picture(picture, last)).await?;
            send.lock().await.write_all(if good { &[SEEN] } else { &[SEEN, KEY_WANTED] }).await?;
        }
        anyhow::Ok(())
    };
    tokio::select! { r = arriving => r, r = looking => r, r = wishes => r }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(16_667);

    /// Sends video that fills its rate over a link, for so many seconds. `there` gives the time
    /// a picture sent at some time arrives. Returns pictures a second and the last rate.
    fn over(seconds: u32, mut there: impl FnMut(Duration, usize) -> Duration) -> (f64, f64) {
        let start = Instant::now();
        let mut p = Pace::new(start);
        let mut coming = VecDeque::new();
        let mut n = 0;
        for i in 0..seconds * 60 {
            let now = FRAME * i;
            while coming.front().is_some_and(|t| *t <= now) {
                let t = start + coming.pop_front().unwrap();
                p.got(t);
                p.seen(t);
            }
            if p.ready(start + now) {
                let bytes = (p.rate / 8.0 / 60.0) as usize;
                p.sent(start + now, bytes);
                coming.push_back(there(now, bytes));
                n += 1;
            }
        }
        (n as f64 / seconds as f64, p.rate)
    }

    #[test]
    fn naps_of_the_radio_do_not_slow_it_down() {
        // It sleeps for 200 ms of every 300.
        let (n, rate) = over(20, |t, _| {
            let into = t.as_millis() % 300;
            t + Duration::from_millis(if into < 200 { 200 - into as u64 } else { 0 } + 4)
        });
        assert!(n > 55.0, "{n} pictures a second");
        assert!(rate > 30e6, "{rate}");
    }

    #[test]
    fn stops_do_not_cost_quality() {
        // As measured: 10 Mbit/s, and again and again nothing for 600 ms.
        let mut free = Duration::ZERO;
        let (_, rate) = over(40, |t, bytes| {
            free = free.max(t) + Duration::from_secs_f64(bytes as f64 * 8.0 / 10e6);
            let into = free.as_millis() as u64 % 2000;
            if into < 600 {
                free += Duration::from_millis(600 - into);
            }
            free + Duration::from_millis(5)
        });
        assert!((5e6..15e6).contains(&rate), "{rate}");
    }

    #[test]
    fn a_thin_link_gets_what_fits() {
        let mut free = Duration::ZERO;
        let mut late = vec![];
        let (n, rate) = over(30, |t, bytes| {
            free = free.max(t) + Duration::from_secs_f64(bytes as f64 * 8.0 / 6e6);
            late.push(free - t);
            free + Duration::from_millis(5)
        });
        assert!((3e6..9e6).contains(&rate), "{rate}");
        assert!(n > 40.0, "{n} pictures a second");
        let half = late.len() / 2;
        let settled = &mut late[half..];
        settled.sort();
        assert!(settled[settled.len() / 2] < Duration::from_millis(90), "{:?}", settled[settled.len() / 2]);
    }

    #[test]
    fn slow_eyes_get_fewer_pictures_but_good_ones() {
        // 30 ms for each, over a fast link.
        let start = Instant::now();
        let mut p = Pace::new(start);
        let (mut done, mut coming, mut late, mut n) = (Duration::ZERO, VecDeque::new(), vec![], 0);
        for i in 0..20_000 {
            let now = Duration::from_millis(i);
            while coming.front().is_some_and(|t| *t <= now) {
                p.seen(start + coming.pop_front().unwrap());
            }
            if i % 16 == 0 && p.ready(start + now) {
                p.sent(start + now, 20_000);
                p.got(start + now + Duration::from_millis(3));
                done = done.max(now) + Duration::from_millis(30);
                coming.push_back(done);
                late.push(done - now);
                n += 1;
            }
        }
        assert!(n > 20 * 25, "{n}");
        assert!(p.rate > 30e6, "{}", p.rate);
        let half = late.len() / 2;
        late[half..].sort();
        assert!(late[half + half / 2] < Duration::from_millis(80), "{:?}", late[half + half / 2]);
    }

    #[test]
    fn nothing_is_sent_into_the_void() {
        let (n, _) = over(10, |t, _| t + Duration::from_secs(60));
        assert!(n * 10.0 <= MOST_WAITING as f64);
    }
}
