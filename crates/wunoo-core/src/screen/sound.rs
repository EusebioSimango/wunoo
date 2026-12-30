//! What is heard on a device whose screen is seen, as it comes out where that is seen.
//!
//! It goes in parts of a fiftieth of a second, as Opus, in packets that wait for nothing: not
//! for a picture, and not for one that got lost. Some take longer than others. So where they are
//! heard, each waits until it is its turn, see [`queue`](super::queue), and is played a little
//! faster or slower than it is, so that they never have to wait long.

use std::{
    collections::HashMap,
    ptr,
    sync::{Arc, Weak, atomic::{AtomicU32, Ordering::Relaxed}},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use parking_lot::Mutex;
use tokio_util::sync::CancellationToken;
use unsafe_libopus as opus;

use super::{
    AGAIN, Link, Show,
    clock::{Clock, here},
    pace::Pace,
    queue::{Next, PART_MS, Queue},
    steps::Steps,
};
use crate::{
    flow::Nudge,
    node::Node,
    proto::{Msg, encode},
};

const HZ: u32 = 48_000;
/// So many samples are one part.
pub(super) const PART: usize = 960;

/// It says so often that silence begins, as some get lost.
const SILENCE: u32 = 3;
/// And after so many parts again: otherwise nobody could tell a silent device from one that is gone.
const STILL_SILENT: u32 = 50;
/// But first it has been silent for so many parts.
const QUIET: u32 = 10;
/// So long, each packet also has what was in the one before, once some get lost.
const TWICE_FOR: Duration = Duration::from_secs(15);
/// Two of them are to fit into one packet.
const LARGEST: usize = 480;
/// If so many bytes have not even left, the next ones would be too old when they arrive.
const STUCK: usize = 4000;
/// Every packet is answered at once. If nothing came back for so long, nobody is there.
const NOBODY: Duration = Duration::from_secs(3);
/// And if it is so much later than usual, something may have got lost, see [`Nudge`].
const LATE: Duration = Duration::from_millis(100);
/// What goes on somewhere else does so within so many samples.
const SOFT: usize = 240;

type Sample = [f32; 2];

/// Hears what is heard on another device. See [`Node::hear`].
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct Ear {
    queue: Mutex<Queue>,
    /// Whoever brings something new never waits for this one.
    form: Mutex<Form>,
    /// It is heard at the same moment as on other devices, instead of as soon as it can be.
    along: Option<Along>,
}

struct Along {
    steps: Mutex<Steps>,
    /// Of the device it comes from.
    clock: Arc<Mutex<Clock>>,
    /// How long it took from here to the loudspeaker when that was asked last, in microseconds.
    takes: AtomicU32,
}

/// Whoever does not say it gets this, in microseconds.
const TAKES: u32 = 60_000;

impl Along {
    /// When it is heard if it leaves here now, by the clock there.
    fn heard_at(&self) -> Option<f64> {
        self.clock.lock().there(here(Instant::now()) + f64::from(self.takes.load(Relaxed)))
    }
}

impl Ear {
    /// Samples a second, of which each has a left and a right one.
    pub const HZ: u32 = HZ;

    /// For sound that does not come from one of the user's devices, and that somebody else has
    /// made sense of: each part is as long as those of [`Ear::next`], and in the same form.
    pub fn plain() -> Arc<Self> {
        Arc::new(Self { queue: Mutex::new(Queue::new(Instant::now())), form: Mutex::new(Form::plain()), along: None })
    }

    /// See [`Node::play_along`]. `plain`: nobody has made it smaller.
    pub(super) fn along(clock: Arc<Mutex<Clock>>, plain: bool) -> Self {
        let form = if plain { Form::plain() } else { Form::default() };
        let along = Along { steps: Mutex::new(Steps::new()), clock, takes: TAKES.into() };
        Self { queue: Mutex::new(Queue::new(Instant::now())), form: Mutex::new(form), along: Some(along) }
    }

    /// The part with this number has come, to be heard at that time there.
    pub(super) fn bring_at(&self, n: u32, at: f64, part: Vec<u8>) {
        self.heard(n, at, part, vec![]);
    }

    fn heard(&self, n: u32, at: f64, data: Vec<u8>, before: Vec<u8>) {
        match &self.along {
            Some(a) => {
                let now = a.heard_at();
                a.steps.lock().heard(n, at, data, before, now);
            }
            None => self.queue.lock().heard(Instant::now(), n, data, before),
        }
    }

    /// How many milliseconds the latest part had left, now and then: whether that is known yet.
    pub(super) fn spare(&self, asked: u32) -> Option<i32> {
        self.along.as_ref().filter(|_| asked.is_multiple_of(4)).and_then(|a| a.steps.lock().spare())
    }

    /// The part with this number has come.
    pub fn bring(&self, n: u32, part: Vec<u8>) {
        self.heard(n, 0.0, part, vec![]);
    }

    /// When something came from there last. While it is silent there, that is said once a second.
    pub fn came(&self) -> Option<Instant> {
        match &self.along {
            Some(a) => a.steps.lock().came,
            None => self.queue.lock().came,
        }
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Ear {
    /// What to play next, for about a fiftieth of a second: 48000 samples a second, left and
    /// right in turns, 16 bits each, little-endian. To be called when there is room for it: if
    /// that is too early, something may be missing.
    pub fn next(&self) -> Vec<u8> {
        if let Some(a) = &self.along {
            return self.next_in(a.takes.load(Relaxed));
        }
        loop {
            let (next, data, speed) = {
                let mut q = self.queue.lock();
                let (next, data) = q.next(Instant::now());
                (next, data, q.speed())
            };
            if let Some(play) = self.form.lock().make(next, &data, speed) {
                return play;
            }
        }
    }

    /// The same for whoever knows how long it takes from now until the first sample of it is
    /// heard, in microseconds: with all that waits before it, and as long as the loudspeaker
    /// itself takes. It matters where several devices play the same thing, see
    /// [`Node::play_along`]. There may be less of it, but never nothing.
    pub fn next_in(&self, takes: u32) -> Vec<u8> {
        let Some(a) = &self.along else { return self.next() };
        a.takes.store(takes, Relaxed);
        let now = a.heard_at();
        let t = a.steps.lock().next(now);
        let mut form = self.form.lock();
        if t.next == Next::Silence && t.samples < PART {
            form.instead = vec![[0.0; 2]; SOFT];
            return vec![0; t.samples * 4];
        }
        form.make(t.next, &t.data, t.speed).unwrap_or_else(|| vec![0; PART * 4])
    }

    /// How long it waits, and what was missing. For logs.
    pub fn about(&self) -> String {
        match &self.along {
            Some(a) => a.steps.lock().about(),
            None => self.queue.lock().about(),
        }
    }
}

/// Who is heard here: what they play, what they hear by their microphone, and what several
/// devices play at the same moment.
#[derive(Default)]
pub(crate) struct Ears([Mutex<HashMap<String, Weak<Ear>>>; 3]);

const ALONG: usize = 2;

impl Ears {
    pub(crate) fn heard(&self, peer: &str, mic: bool, at: u64, n: u32, data: Vec<u8>, before: Vec<u8>) {
        let which = if at == 0 { usize::from(mic) } else { ALONG };
        let ear = self.0[which].lock().get(peer).and_then(Weak::upgrade);
        if let Some(e) = ear {
            e.heard(n, at as f64, data, before);
        }
    }

    pub(super) fn put(&self, peer: &str, ear: &Arc<Ear>) {
        self.0[ALONG].lock().insert(peer.into(), Arc::downgrade(ear));
    }

    fn open(&self, peer: String, mic: bool) -> Arc<Ear> {
        let e = Arc::new(Ear { queue: Mutex::new(Queue::new(Instant::now())), form: Default::default(), along: None });
        let mut ears = self.0[usize::from(mic)].lock();
        ears.retain(|_, e| e.strong_count() > 0);
        ears.insert(peer, Arc::downgrade(&e));
        e
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Node {
    /// Hears what `peer` sends of its sound, until nobody has the ear any more. Only the last
    /// one for each device hears something. To be called before asking for it with
    /// [`Msg::ScreenSoundAsk`].
    pub fn hear(&self, peer: String) -> Arc<Ear> {
        self.inner().ears.open(peer, false)
    }

    /// Hears through the microphone of `peer`, in the same way. To be called before asking for it
    /// with [`Msg::MicAsk`].
    pub fn listen(&self, peer: String) -> Arc<Ear> {
        self.inner().ears.open(peer, true)
    }
}

/// What makes samples of what has come.
enum Sense {
    Opus(Decoder),
    Plain(Plain),
}

impl Default for Sense {
    fn default() -> Self {
        Self::Opus(Decoder::default())
    }
}

impl Sense {
    fn decode(&mut self, data: &[u8]) -> Option<Vec<Sample>> {
        match self {
            Self::Opus(d) => d.decode(data),
            Self::Plain(p) => p.decode(data),
        }
    }

    fn guess(&mut self) -> Vec<Sample> {
        match self {
            Self::Opus(d) => d.guess(),
            Self::Plain(p) => p.guess(),
        }
    }
}

/// Samples as they are. What is missing cannot be known, but it can go and come softly.
#[derive(Default)]
struct Plain {
    last: Vec<Sample>,
    /// Something was missing.
    silent: bool,
}

impl Plain {
    fn decode(&mut self, data: &[u8]) -> Option<Vec<Sample>> {
        let v = |b: &[u8]| f32::from(i16::from_le_bytes([b[0], b[1]]));
        let mut part: Vec<Sample> = data.chunks_exact(4).map(|s| [v(s), v(&s[2..])]).collect();
        if part.len() != PART {
            return None;
        }
        self.last = part.clone();
        if std::mem::take(&mut self.silent) {
            fade(part.iter_mut());
        }
        Some(part)
    }

    /// Back the way it came, so that there is no crack, until nothing is left.
    fn guess(&mut self) -> Vec<Sample> {
        self.silent = true;
        let mut part: Vec<_> = std::mem::take(&mut self.last).into_iter().rev().take(SOFT).collect();
        fade(part.iter_mut().rev());
        part.resize(PART, [0.0; 2]);
        part
    }
}

/// From nothing to all of it.
fn fade<'a>(part: impl Iterator<Item = &'a mut Sample>) {
    for (i, s) in part.take(SOFT).enumerate() {
        *s = s.map(|v| v * i as f32 / SOFT as f32);
    }
}

/// Makes one sound of the parts, without a crack between them.
#[derive(Default)]
struct Form {
    sense: Sense,
    /// The last samples that came in, as each that goes out is between four of them, and how far
    /// it is from the second one of them to the next that goes out.
    past: [Sample; 3],
    at: f64,
    /// What would have come next if one had not been left out, or if it had not begun again.
    instead: Vec<Sample>,
}

impl Form {
    fn plain() -> Self {
        Self { sense: Sense::Plain(Plain::default()), ..Default::default() }
    }

    /// What to play for it. Nothing if the next one follows at once.
    fn make(&mut self, next: Next, data: &[u8], speed: f64) -> Option<Vec<u8>> {
        let mut part = match next {
            Next::Silence => vec![[0.0; 2]; PART],
            // What is missing becomes something that fits to what was before.
            Next::Sound | Next::LeftOut => self.sense.decode(data).unwrap_or_else(|| self.sense.guess()),
            Next::Missing | Next::Ending => self.sense.guess(),
        };
        if next == Next::LeftOut {
            self.instead = part;
            return None;
        }
        if next == Next::Ending {
            let all = part.len() as f32;
            for (i, s) in part.iter_mut().enumerate() {
                *s = s.map(|v| v * (1.0 - i as f32 / all));
            }
        }
        let instead = std::mem::take(&mut self.instead);
        for (i, (s, from)) in part.iter_mut().zip(instead).take(SOFT).enumerate() {
            let to = i as f32 / SOFT as f32;
            *s = [0, 1].map(|c| s[c] * to + from[c] * (1.0 - to));
        }
        if matches!(next, Next::Silence | Next::Ending) {
            self.instead = vec![[0.0; 2]; SOFT];
        }
        Some(self.bend(&part, speed))
    }

    /// Makes it a little shorter or longer.
    fn bend(&mut self, part: &[Sample], speed: f64) -> Vec<u8> {
        // Between two samples it would sound a little dull: soon back to one of them.
        const BACK: f64 = 1.002;
        let back = speed == 1.0 && self.at != 0.0;
        let get = |i: usize| if i < 3 { self.past[i] } else { part[i - 3] };
        let all = part.len() + 3;
        let mut out = Vec::with_capacity(part.len() * 4 + 64);
        let mut at = self.at + 1.0;
        while at as usize + 2 < all {
            let (i, t) = (at as usize, at.fract() as f32);
            let s = if t == 0.0 {
                get(i)
            } else {
                let (a, b, c, d) = (get(i - 1), get(i), get(i + 1), get(i + 2));
                [0, 1].map(|k| {
                    let (a, b, c, d) = (a[k], b[k], c[k], d[k]);
                    b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
                })
            };
            for v in s {
                out.extend_from_slice(&(v.round().clamp(-32768.0, 32767.0) as i16).to_le_bytes());
            }
            at = match back {
                false => at + speed,
                // There.
                true if t == 0.0 || at.fract() + BACK - 1.0 >= 1.0 => (at + BACK).floor(),
                true => at + BACK,
            };
        }
        self.past = [get(all - 3), get(all - 2), get(all - 1)];
        self.at = at - 1.0 - part.len() as f64;
        out
    }
}

/// What is heard on this device, on its way to one that sees its screen. See [`Show::voice`].
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct Voice {
    /// It is what the microphone hears.
    mic: bool,
    link: Arc<Link>,
    pace: Arc<Mutex<Pace>>,
    stop: CancellationToken,
    /// So many bytes could wait to leave when none did.
    room: usize,
    speaks: Mutex<Speaks>,
}

#[derive(Default)]
struct Speaks {
    encoder: Encoder,
    /// Not enough for a part yet.
    rest: Vec<i16>,
    /// So many parts were silent.
    quiet: u32,
    says: Says,
    asks: Asks,
    /// Of the link with this number.
    nudge: Option<(usize, Nudge)>,
}

impl Speaks {
    fn nudge(&mut self, conn: &quinn::Connection) -> Option<Nudge> {
        let link = conn.stable_id();
        if self.nudge.as_ref().is_none_or(|n| n.0 != link) {
            self.asks = Asks::default();
            self.nudge = Nudge::on(conn).map(|n| (link, n));
        }
        self.nudge.as_ref().map(|n| n.1.clone())
    }
}

/// Whether what is said gets there.
#[derive(Default)]
struct Asks {
    /// When the first and the last one left of which nobody knows yet.
    since: Option<Instant>,
    last: Option<Instant>,
    nudged: Option<Instant>,
}

impl Asks {
    /// What left then has got there. After a while without a link that can be something from before it.
    fn there(&mut self, left: Instant) {
        if self.last.is_some_and(|l| l <= left) {
            (self.since, self.last) = (None, None);
        } else {
            self.since = self.since.map(|s| s.max(left));
        }
    }

    fn says(&mut self, now: Instant) {
        self.since.get_or_insert(now);
        self.last = Some(now);
    }

    fn answered(&self, now: Instant) -> bool {
        self.since.is_none_or(|t| now.saturating_duration_since(t) < NOBODY)
    }

    /// Whether the link is to be nudged now. `way`: as long as an answer takes.
    fn nudges(&mut self, now: Instant, way: Duration) -> bool {
        let for_ = |t: Option<Instant>, d| t.map(|t| now.saturating_duration_since(t) >= d);
        let due = for_(self.since, 2 * way + LATE) == Some(true) && for_(self.nudged, AGAIN) != Some(false);
        if due {
            self.nudged = Some(now);
        }
        due
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Show {
    /// Lets whoever sees the screen hear this device, too.
    pub fn voice(&self) -> Arc<Voice> {
        self.speak(false)
    }

    /// Lets them hear through the microphone of this device.
    pub fn microphone(&self) -> Arc<Voice> {
        self.speak(true)
    }
}

impl Show {
    fn speak(&self, mic: bool) -> Arc<Voice> {
        Arc::new(Voice {
            mic,
            link: self.link.clone(),
            pace: self.pace.clone(),
            stop: self.stop.clone(),
            room: self.link.conn.lock().datagram_send_buffer_space(),
            speaks: Default::default(),
        })
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Voice {
    /// What was heard here next, as much of it as there is by now, in the form of
    /// [`Ear::next`]. False if nobody hears it any more.
    pub fn say(&self, samples: Vec<u8>) -> bool {
        let mut s = self.speaks.lock();
        s.rest.extend(samples.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        while s.rest.len() >= PART * 2 {
            let part: Vec<i16> = s.rest.drain(..PART * 2).collect();
            self.part(&mut s, &part, 0);
        }
        !self.stop.is_cancelled()
    }

    /// False while nobody answers. The link may only be gone for a moment, but until then this
    /// device had better be heard itself.
    pub fn is_heard(&self) -> bool {
        !self.link.is_away() && self.speaks.lock().asks.answered(Instant::now())
    }
}

impl Voice {
    pub(super) fn is_over(&self) -> bool {
        self.stop.is_cancelled()
    }

    /// A whole part, that is to be heard there at that time.
    pub(super) fn say_at(&self, part: &[i16], at: u64) {
        self.part(&mut self.speaks.lock(), part, at);
    }

    fn part(&self, s: &mut Speaks, part: &[i16], at: u64) {
        let now = Instant::now();
        let conn = self.link.conn.lock().clone();
        let link = conn.stats();
        let lost = link.path.lost_packets;
        if let Some(n) = s.nudge(&conn) {
            if let Some(left) = n.newest() {
                s.asks.there(left);
            }
            if s.asks.nudges(now, link.path.rtt) {
                n.give(&conn);
            }
        }
        let worth = Worth::of(self.pace.lock().rate(now));
        s.quiet = if part.iter().all(|v| v.abs() <= 1) { s.quiet + 1 } else { 0 };
        let data = if s.quiet > QUIET { vec![] } else { s.encoder.encode(part, worth.rate, s.says.twice(now)) };
        let Some((n, data, before)) = s.says.say(now, data, lost, worth.pairs) else { return };
        s.asks.says(now);
        if self.room.saturating_sub(conn.datagram_send_buffer_space()) > STUCK {
            return;
        }
        let packet = |data, before| encode(&Msg::Sound { n, data, before, mic: self.mic, at }).unwrap_or_default();
        let mut b = packet(data.clone(), before);
        if conn.max_datagram_size().is_none_or(|most| b.len() > most) {
            b = packet(data, vec![]);
        }
        let _ = conn.send_datagram(b.into());
    }
}

/// What it may cost.
struct Worth {
    /// Bits a second.
    rate: i32,
    /// Two parts in each packet: half of what a small one costs is the packet itself.
    pairs: bool,
}

impl Worth {
    /// On a link that carries so many bits a second.
    fn of(link: f64) -> Self {
        let (rate, pairs) = match link {
            l if l > 3e6 => (128_000, false),
            l if l > 1.2e6 => (80_000, false),
            l if l > 5e5 => (40_000, true),
            _ => (28_000, true),
        };
        Self { rate, pairs }
    }
}

/// Decides which part goes into which packet.
struct Says {
    n: u32,
    silent: u32,
    before: Vec<u8>,
    twice: Option<Instant>,
    lost: u64,
}

impl Default for Says {
    fn default() -> Self {
        // So that whatever begins later has higher numbers.
        let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_millis());
        Self { n: (ms / PART_MS as u128) as u32, silent: 0, before: vec![], twice: None, lost: u64::MAX }
    }
}

impl Says {
    /// The number of the packet for this part, what is in it, and what of the one before. No
    /// data mean silence, and `lost` counts the packets that did not get there. `None` if there
    /// is nothing to send for it, or not yet.
    fn say(&mut self, now: Instant, data: Vec<u8>, lost: u64, pairs: bool) -> Option<(u32, Vec<u8>, Vec<u8>)> {
        let n = self.n;
        self.n = n.wrapping_add(1);
        self.silent = if data.is_empty() { self.silent + 1 } else { 0 };
        if self.silent > SILENCE && !self.silent.is_multiple_of(STILL_SILENT) {
            return None;
        }
        if lost > self.lost {
            self.twice = Some(now + TWICE_FOR);
        }
        self.lost = lost;
        let before = std::mem::replace(&mut self.before, data.clone());
        let twice = self.twice(now);
        // It goes with the next one.
        if pairs && !twice && n.is_multiple_of(2) && !data.is_empty() {
            return None;
        }
        Some((n, data, if twice || pairs { before } else { vec![] }))
    }

    fn twice(&self, now: Instant) -> bool {
        self.twice.is_some_and(|until| now < until)
    }
}

struct Encoder(*mut opus::OpusEncoder);

// Nothing in it belongs to a thread.
unsafe impl Send for Encoder {}

impl Default for Encoder {
    fn default() -> Self {
        let mut e = 0;
        // Safety: these numbers are ones it knows.
        let it = unsafe { opus::opus_encoder_create(HZ as i32, 2, opus::OPUS_APPLICATION_AUDIO, &mut e) };
        assert!(!it.is_null(), "Opus: {e}");
        let it = Self(it);
        // It takes half as long as with 10, and nobody hears that.
        it.set(opus::OPUS_SET_COMPLEXITY_REQUEST, 5);
        it
    }
}

impl Encoder {
    fn set(&self, what: i32, to: i32) {
        // Safety: it is there until this is dropped. What it does not know, it refuses.
        unsafe { opus::opus_encoder_ctl_impl(self.0, what, opus::varargs!(to)) };
    }

    /// `lossy` if some of them do not arrive: then it builds less on the ones before.
    fn encode(&mut self, part: &[i16], rate: i32, lossy: bool) -> Vec<u8> {
        assert_eq!(part.len(), PART * 2);
        self.set(opus::OPUS_SET_BITRATE_REQUEST, rate);
        self.set(opus::OPUS_SET_PACKET_LOSS_PERC_REQUEST, if lossy { 10 } else { 0 });
        let mut out = vec![0; LARGEST];
        // Safety: both are as long as it is told.
        let n = unsafe { opus::opus_encode(self.0, part.as_ptr(), PART as i32, out.as_mut_ptr(), LARGEST as i32) };
        out.truncate(n.max(0) as usize);
        out
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // Safety: it is not used after this.
        unsafe { opus::opus_encoder_destroy(self.0) };
    }
}

struct Decoder(*mut opus::OpusDecoder);

// Nothing in it belongs to a thread.
unsafe impl Send for Decoder {}

impl Default for Decoder {
    fn default() -> Self {
        let mut e = 0;
        // Safety: these numbers are ones it knows.
        let it = unsafe { opus::opus_decoder_create(HZ as i32, 2, &mut e) };
        assert!(!it.is_null(), "Opus: {e}");
        Self(it)
    }
}

impl Decoder {
    /// `None` if it makes no sense.
    fn decode(&mut self, data: &[u8]) -> Option<Vec<Sample>> {
        (!data.is_empty()).then(|| self.part(data)).flatten()
    }

    /// Goes on as it was, but ever softer.
    fn guess(&mut self) -> Vec<Sample> {
        self.part(&[]).unwrap_or_else(|| vec![[0.0; 2]; PART])
    }

    fn part(&mut self, data: &[u8]) -> Option<Vec<Sample>> {
        let mut out = vec![0i16; PART * 2];
        let at = if data.is_empty() { ptr::null() } else { data.as_ptr() };
        // Safety: it reads what is in `data`, and there is room for as much as it may write.
        let n = unsafe { opus::opus_decode(self.0, at, data.len() as i32, out.as_mut_ptr(), PART as i32, 0) };
        (n == PART as i32).then(|| out.chunks_exact(2).map(|s| [s[0].into(), s[1].into()]).collect())
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // Safety: it is not used after this.
        unsafe { opus::opus_decoder_destroy(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn tone(from: usize, len: usize) -> Vec<i16> {
        let v = |i: usize| (10_000.0 * (i as f64 * 440.0 * std::f64::consts::TAU / f64::from(HZ)).sin()) as i16;
        (from..from + len).flat_map(|i| [v(i), -v(i)]).collect()
    }

    fn samples(b: &[i16]) -> Vec<Sample> {
        b.chunks_exact(2).map(|s| [s[0].into(), s[1].into()]).collect()
    }

    fn bytes(b: &[i16]) -> Vec<u8> {
        b.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn left(b: &[u8]) -> Vec<i32> {
        b.chunks_exact(4).map(|b| i16::from_le_bytes([b[0], b[1]]).into()).collect()
    }

    /// The largest step from one sample to the next. A tone of 440 Hz moves by 576 at most.
    fn step(v: &[i32]) -> i32 {
        v.windows(2).map(|w| (w[1] - w[0]).abs()).max().unwrap()
    }

    #[test]
    fn notices_that_nobody_is_there() {
        let (now, mut a) = (Instant::now(), Asks::default());
        assert!(a.answered(now + 9 * NOBODY), "it has said nothing that could be answered");
        a.says(now);
        a.says(now + NOBODY / 2);
        assert!(a.answered(now + NOBODY / 2));
        assert!(!a.answered(now + NOBODY));
        a.there(now + NOBODY / 2);
        assert!(a.answered(now + NOBODY));
        a.says(now + 2 * NOBODY);
        a.there(now + NOBODY / 2);
        assert!(!a.answered(now + 3 * NOBODY), "nothing new has come");
    }

    #[test]
    fn nudges_the_link_when_an_answer_is_late() {
        let (now, mut a, ms) = (Instant::now(), Asks::default(), Duration::from_millis);
        assert!(!a.nudges(now + ms(900), ms(10)), "it has said nothing that could be answered");
        a.says(now);
        assert!(!a.nudges(now + ms(110), ms(10)));
        assert!(!a.nudges(now + ms(900), ms(500)), "it always takes that long");
        let often = (0..500).step_by(20).filter(|t| a.nudges(now + ms(120 + t), ms(10))).count();
        assert!((5..=7).contains(&often), "{often}");
        a.says(now + ms(800));
        a.there(now - ms(5));
        assert!(a.nudges(now + ms(900), ms(300)), "that was from before");
        a.there(now + ms(700));
        assert!(!a.nudges(now + ms(900), ms(100)) && a.nudges(now + ms(1100), ms(100)), "the last one is still on its way");
        a.there(now + ms(800));
        assert!(!a.nudges(now + ms(1900), ms(10)), "there it is");
    }

    #[test]
    fn there_is_no_crack_when_it_goes_faster_or_slower() {
        let (mut f, mut all) = (Form::default(), vec![]);
        for (i, speed) in [1.0, 1.0, 1.006, 1.006, 1.0, 1.0, 0.994, 0.994, 1.0, 1.0].into_iter().enumerate() {
            all.extend(left(&f.bend(&samples(&tone(i * PART, PART)), speed)));
        }
        assert!(step(&all) < 590, "{}", step(&all));
        assert!((all.len() as i64 - 10 * PART as i64).abs() < 20, "{}", all.len());
        assert_eq!(f.at, 0.0);
    }

    #[test]
    fn as_it_is_it_stays_as_it_is() {
        let mut f = Form::default();
        let tones = tone(0, 3 * PART);
        let all: Vec<u8> = tones.chunks(PART * 2).flat_map(|p| f.bend(&samples(p), 1.0)).collect();
        // Two samples wait, as they may be needed.
        assert!(all[8..] == bytes(&tones)[..all.len() - 8]);
    }

    #[test]
    fn what_is_missing_or_left_out_makes_no_crack() {
        use Next::*;
        let (mut f, mut e) = (Form::default(), Encoder::default());
        let mut all = vec![];
        let turns = [Sound, Sound, Sound, Missing, Sound, Sound, LeftOut, Sound, Sound, Missing, Missing, Missing, Missing, Ending, Silence, Silence, Sound];
        for (i, turn) in turns.into_iter().enumerate() {
            let data = e.encode(&tone(i * PART, PART), 128_000, false);
            assert!((100..=LARGEST).contains(&data.len()), "{}", data.len());
            let play = f.make(turn, if matches!(turn, Sound | LeftOut) { &data } else { &[] }, 1.0);
            assert_eq!(play.is_none(), turn == LeftOut);
            all.extend(left(&play.unwrap_or_default()));
        }
        assert_eq!(all.len(), (turns.len() - 1) * PART);
        let loud = |i: usize| all[i * PART..][..PART].iter().map(|v| v.abs()).max().unwrap();
        assert!(step(&all) < 700, "{}", step(&all));
        // It is as loud as it was, and what is missing is not silent, but the end is.
        assert!((9_000..11_000).contains(&loud(2)) && loud(3) > 5_000 && loud(4) > 8_000, "{} {} {}", loud(2), loud(3), loud(4));
        assert_eq!(loud(14), 0);
    }

    #[test]
    fn plain_sound_stays_as_it_is_and_has_no_cracks() {
        use Next::*;
        let mut f = Form { sense: Sense::Plain(Plain::default()), ..Default::default() };
        let (mut all, mut asked) = (vec![], vec![]);
        for (i, turn) in [Sound, Sound, Missing, Missing, Sound, Sound, Missing, Ending, Silence, Sound].into_iter().enumerate() {
            let data = bytes(&tone(i * PART, PART));
            all.extend(left(&f.make(turn, if turn == Sound { &data } else { &[] }, 1.0).unwrap()));
            asked.extend(left(&data));
        }
        assert!(step(&all) < 700, "{}", step(&all));
        // Two samples wait.
        assert_eq!(all[2..2 * PART], asked[..2 * PART - 2]);
        assert_eq!(all[4 * PART + SOFT + 2..6 * PART], asked[4 * PART + SOFT..6 * PART - 2]);
        assert!(all[3 * PART..4 * PART].iter().all(|v| *v == 0));
    }

    #[test]
    fn nonsense_is_not_heard() {
        let mut f = Form::default();
        for data in [&[][..], &[0xff; 3], &[1, 2, 3, 4, 5, 6, 7, 8], &[0xfc; 400]] {
            assert!((900..1100).contains(&(f.make(Next::Sound, data, 1.0).unwrap().len() / 4)));
        }
    }

    #[test]
    fn silence_costs_nothing_and_ends_at_once() {
        let t0 = Instant::now();
        let (mut v, mut t) = (Says::default(), Queue::new(t0));
        let (mut sent, mut turns) = (0, vec![]);
        for i in 0..200u32 {
            let now = t0 + MS * 20 * i;
            // Sound, then two seconds of silence, then sound again.
            let data = if (50..150).contains(&i) { vec![] } else { vec![1, 2, 3] };
            if let Some((n, data, before)) = v.say(now, data, 0, false) {
                sent += 1;
                t.heard(now, n, data, before);
            }
            turns.push(t.next(now + MS * 10).0);
        }
        assert_eq!(sent, 100 + SILENCE + 100 / STILL_SILENT);
        assert!(!turns.contains(&Next::Missing));
        let heard: Vec<_> = turns.iter().enumerate().filter(|(_, t)| **t == Next::Sound).map(|(i, _)| i).collect();
        // It begins one turn after what comes first, and nothing of it is left out.
        assert_eq!((heard[0], heard.iter().find(|i| **i > 100)), (1, Some(&151)), "{heard:?}");
        assert_eq!(heard.len(), 99);
    }

    #[test]
    fn packets_only_have_two_parts_while_some_get_lost() {
        let t0 = Instant::now();
        let mut v = Says::default();
        let mut say = |s: u64, lost| v.say(t0 + Duration::from_secs(s), vec![7], lost, false).unwrap().2.len();
        // Those that got lost before it began do not count.
        assert_eq!([say(0, 8), say(1, 8), say(2, 9), say(3, 9), say(16, 9), say(18, 9), say(19, 10)], [0, 0, 1, 1, 1, 0, 1]);
    }

    #[test]
    fn on_a_slow_link_two_parts_share_a_packet() {
        let t0 = Instant::now();
        let mut v = Says { n: 10, ..Default::default() };
        let mut say = |data: &[u8]| v.say(t0, data.to_vec(), 0, true);
        assert_eq!(say(&[1]), None);
        assert_eq!(say(&[2]), Some((11, vec![2], vec![1])));
        assert_eq!(say(&[3]), None);
        // The last one before a silence does not wait until that is over.
        assert_eq!(say(&[]), Some((13, vec![], vec![3])));
    }

    #[test]
    fn a_new_beginning_is_heard_even_if_the_clock_was_set_back() {
        let t0 = Instant::now();
        let mut t = Queue::new(t0);
        for (begin, from) in [(0, 100_000), (2_000, 3_000), (4_000, 200_000)] {
            let mut heard = 0;
            for i in 0..50 {
                let now = t0 + MS * (begin + 20 * i);
                t.heard(now, from + i, vec![1], vec![]);
                heard += usize::from(t.next(now + MS * 10).0 == Next::Sound);
            }
            assert!(heard > 45, "{from}: {heard}");
        }
    }
}
