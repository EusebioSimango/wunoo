//! How large and how many the pictures of a screen may be, so that what one sees is never old.
//!
//! A slow link is no reason to wait: it gets pictures that fit it. What fits is known from how
//! long pictures take to arrive, from their first byte to their last. That does not depend on
//! how far away the other side is, nor on what a radio does in between: one that takes naps, to
//! save power or because something else uses it, holds everything back for a tenth of a second
//! and more, and then delivers it at once.
//!
//! The one who looks may be slow, too. It says how long each picture took it, and what fits is
//! what both of them can take: smaller ones if it is their size that takes long, and otherwise
//! fewer.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use super::Room;

/// Bits per second.
const LEAST: f64 = 150e3;
const MOST: f64 = 100e6;
/// What to begin with, when nothing has told anything about the link.
const BEGIN: f64 = 4e6;
/// For video that sets its own sizes. More than this makes no better picture.
const VIDEO: f64 = 24e6;

/// So many bytes at once are known to get through if they took no longer than this.
const EACH: Duration = Duration::from_millis(50);
/// How long a picture may have to wait for those before it.
pub const AHEAD: Duration = Duration::from_millis(25);
/// The same when they are held up, and will all come at once.
const AHEAD_OF_NAP: Duration = Duration::from_millis(60);
/// But it may be a link that has become slow. Then all of this has to get through before anything
/// new is seen.
const LOST_IN_NAP: usize = 48_000;
/// From a slow link one hears again and again that something got there. If there was no sign for so
/// long, it is a nap, and what was on its way before counts no more.
const SILENT: Duration = Duration::from_millis(30);
/// Nobody knows how long it lasts. So that what is there when it is over is new, each picture gets
/// only this share of what is left.
const SHARE_OF_NAP: f64 = 0.3;
const LEAST_IN_NAP: f64 = 2e3;
/// One may be a hiccup. But after two of them within this time there will soon be the next one, and
/// maybe only this share of what the link carries gets through.
const NAPPING: Duration = Duration::from_secs(2);
const WITH_NAPS: f64 = 0.3;
/// How large a picture may be when nothing is known, and how much larger than those that got
/// through well the next one may be.
const TRY: f64 = 24e3;
const LITTLE: f64 = 10e3;
const DARE: f64 = 4.0;
/// Something that was true this long ago is only half as likely to be true still.
const HALF_LIFE: Duration = Duration::from_secs(15);
/// What comes with the first bytes, and so says nothing about time.
const PACKET: usize = 1200;
/// Shorter times are not worth believing.
const SHORTEST: Duration = Duration::from_micros(100);
/// Fewer bytes than this do not tell how fast a link is: their times are mostly chance.
const ENOUGH: usize = 4000;
/// Of so many bytes it is known how long they took, if they are not too old.
const REMEMBERED: usize = 64_000;
const FRESH: Duration = Duration::from_secs(6);
/// A pause this long between two packets is one that the radio makes. It says nothing about how
/// fast it is when it works.
const NAP: Duration = Duration::from_millis(60);
/// One this short is nothing special on any link.
const BLINK: Duration = Duration::from_millis(8);
/// What each picture takes besides its own bytes, there and back, and how much of the link that
/// may be.
const FRAME: f64 = 250.0;
const FRAMES: f64 = 0.1;

/// If nobody confirms what should have got there for so long, something got lost. The first one
/// has more time, as nobody knows yet how far it has to go.
const STUCK: Duration = Duration::from_millis(40);
const FIRST: Duration = Duration::from_millis(300);

pub const MOST_WAITING: usize = 40;
const ASK_AGAIN: Duration = Duration::from_millis(4);
/// Pictures a second. A little more than screens have, so that it is them who set the beat.
const OFTEN: f64 = 125.0;
/// And what they should not fall below because the other side is slow.
const FEW: f64 = 20.0;
/// So long the other side may look at one on which nothing moves.
const AT_REST: f64 = 0.15;

/// When a picture came in, by the clock of the other side.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Arrival {
    /// From its first bytes to its last, without what [`Gaps`] leaves out.
    pub took: Duration,
    /// Between the end of the one before and its beginning.
    pub after: Duration,
}

/// Tells the time that bytes take from the time in which nothing comes: because a radio sleeps, or
/// because something was lost, and all that follows waits until it was sent again.
#[derive(Default)]
pub struct Gaps(VecDeque<Duration>);

impl Gaps {
    const KNOWN: usize = 16;

    /// How much of the time before `bytes` came they really took.
    pub fn count(&mut self, gap: Duration, bytes: usize) -> Duration {
        if gap < SHORTEST {
            // They were there already.
            return gap;
        }
        let packets = bytes.div_ceil(PACKET).max(1) as u32;
        self.0.push_back(gap / packets);
        if self.0.len() > Self::KNOWN {
            self.0.pop_front();
        }
        let mut v: Vec<_> = self.0.iter().copied().collect();
        v.sort();
        gap.min((v[v.len() / 2] * (packets + 3)).clamp(BLINK, NAP))
    }
}

/// Something should have got there by now, and has not.
struct Late {
    /// For so long.
    by: Duration,
    /// How many bytes more may be sent all the same.
    left: f64,
    nap: bool,
}

struct Sent {
    at: Instant,
    bytes: usize,
    /// The one before was still on its way.
    behind: bool,
    /// When all of it has left, if the link does what is expected of it.
    gone: Instant,
}

/// What gets through, in bytes a second.
#[derive(Default)]
struct Carries {
    /// When it was seen, how many bytes, and how fast they were.
    seen: VecDeque<(Instant, usize, f64)>,
    /// Too few to tell so far.
    bytes: usize,
    time: Duration,
}

impl Carries {
    fn add(&mut self, now: Instant, bytes: usize, time: Duration) {
        self.bytes += bytes;
        self.time += time;
        if self.bytes < ENOUGH {
            return;
        }
        let rate = self.bytes as f64 / self.time.max(SHORTEST).as_secs_f64();
        self.seen.push_back((now, self.bytes, rate.clamp(LEAST / 8.0, MOST / 8.0)));
        (self.bytes, self.time) = (0, Duration::ZERO);
        // The last one is worth something however old it is.
        let mut known: usize = self.seen.iter().map(|s| s.1).sum();
        while self.seen.len() > 1 && (known - self.seen[0].1 >= REMEMBERED || now.duration_since(self.seen[0].0) > FRESH) {
            known -= self.seen.pop_front().unwrap().1;
        }
    }

    /// Better than nothing. Whatever is seen later counts for more.
    fn guess(&mut self, now: Instant) {
        self.seen.push_back((now, 1, BEGIN / 8.0));
    }

    fn is_known(&self) -> bool {
        !self.seen.is_empty()
    }

    /// Half of the bytes were faster than that.
    fn rate(&self, now: Instant) -> f64 {
        let Some(last) = self.seen.back() else { return BEGIN / 8.0 };
        let mut v: Vec<_> = self.seen.iter().map(|s| (s.2, s.1)).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut half = v.iter().map(|s| s.1).sum::<usize>() / 2;
        let rate = v.iter().find(|s| { let here = half < s.1; half = half.saturating_sub(s.1); here }).map_or(last.2, |s| s.0);
        // It may have changed since.
        if now.duration_since(last.0) > HALF_LIFE { rate.min(BEGIN / 8.0) } else { rate }
    }
}

/// How long the one who looks takes for a picture: some time for each, and some for each of its
/// bytes. With a chip for video both are next to nothing. Without one, a page that is new may take
/// as long as ten that have only moved.
struct View {
    /// They got there, and have not been seen yet: when that was, and how large they are.
    on: VecDeque<(Instant, usize)>,
    ended: Instant,
    /// It has to get ready for the first one, which tells nothing about the others.
    ready: bool,
    /// Bytes and seconds of the last small ones, and of the last large ones.
    took: [VecDeque<(f64, f64)>; 2],
    /// Seconds for each picture, and for each byte.
    each: f64,
    byte: f64,
}

impl View {
    const KNOWN: usize = 12;
    const LARGE: usize = 16_000;
    /// Closer to each other than this they do not tell what a byte takes.
    const APART: f64 = 4000.0;
    /// What is assumed at first: that it is their size that takes the time.
    const USUAL: f64 = 0.003;
    /// Later than this it has stopped, or its answer has.
    const LATE: Duration = Duration::from_millis(25);

    fn new(now: Instant) -> Self {
        Self { on: VecDeque::new(), ended: now, ready: false, took: Default::default(), each: 0.0, byte: 0.0 }
    }

    fn takes(&self, bytes: f64) -> Duration {
        Duration::from_secs_f64(self.each + self.byte * bytes)
    }

    fn begin(&mut self, now: Instant, bytes: usize) {
        self.on.push_back((now, bytes));
    }

    /// For how long nothing has been seen that should have been by now.
    fn late(&self, now: Instant) -> Duration {
        let due = self.on.front().map(|(at, bytes)| self.ended.max(*at) + self.takes(*bytes as f64) + Self::LATE);
        due.map_or(Duration::ZERO, |t| now.saturating_duration_since(t))
    }

    /// `took`: by its own clock, if it says so. Otherwise the answers have to tell.
    fn end(&mut self, now: Instant, took: Option<Duration>) {
        let Some((at, bytes)) = self.on.pop_front() else { return };
        let took = took.unwrap_or_else(|| now.saturating_duration_since(self.ended.max(at)));
        self.ended = now;
        if !std::mem::replace(&mut self.ready, true) {
            return;
        }
        let known = &mut self.took[usize::from(bytes >= Self::LARGE)];
        known.push_back((bytes as f64, took.as_secs_f64()));
        if known.len() > Self::KNOWN {
            known.pop_front();
        }
        self.learn();
    }

    /// The line that most of them agree on. A few that took much longer, as something else was
    /// more important there, do not change it.
    fn learn(&mut self) {
        let middle = |mut v: Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v.get(v.len() / 2).copied()
        };
        let seen = || self.took.iter().flatten().copied();
        let all: Vec<_> = [(0.0, Self::USUAL); 3].into_iter().chain(seen()).collect();
        let mut steep = vec![];
        for (i, a) in all.iter().enumerate() {
            steep.extend(all[i + 1..].iter().filter(|b| (a.0 - b.0).abs() >= Self::APART).map(|b| (a.1 - b.1) / (a.0 - b.0)));
        }
        let byte = middle(steep).unwrap_or(0.0).max(0.0);
        let each = middle(seen().map(|(b, t)| t - byte * b).collect()).unwrap_or(0.0).clamp(0.0, 1.0);
        (self.byte, self.each) = (byte, each);
    }
}

pub struct Pace {
    link: VecDeque<Sent>,
    carries: Carries,
    /// The most that got through well in one go, and when.
    proven: (Instant, f64),
    /// What came without a gap until now, and how long that took.
    burst: (usize, Duration),
    /// The shortest time from sending a picture to the answer, and how large that one was.
    floor: (Duration, usize),
    /// When all that was sent has left.
    gone: Instant,
    /// When the last answer came.
    heard: Instant,
    /// When anything came at all, and how many packets that were until then.
    sign: (Instant, u64),
    /// Whether it takes a nap, and when the last one began and the one before.
    nap: bool,
    naps: [Option<Instant>; 2],
    view: View,
    last: Option<Instant>,
    /// For video that sets its own sizes: what share of `carries` it may take.
    share: f64,
    held: Duration,
    judged: Instant,
    told: Instant,
    /// For [`Pace::about`]: how many got there, how long all of them took, and the longest.
    trips: (u32, Duration, Duration),
}

impl Pace {
    pub fn new(now: Instant) -> Self {
        Self {
            link: VecDeque::new(),
            carries: Carries::default(),
            proven: (now, 0.0),
            burst: (0, Duration::ZERO),
            floor: (Duration::MAX, 0),
            gone: now,
            heard: now,
            sign: (now, 0),
            nap: false,
            naps: [None; 2],
            view: View::new(now),
            last: None,
            share: 0.7,
            held: Duration::ZERO,
            judged: now,
            told: now,
            trips: (0, Duration::ZERO, Duration::ZERO),
        }
    }

    fn takes(&self, now: Instant, bytes: f64) -> Duration {
        Duration::from_secs_f64(bytes / self.carries.rate(now))
    }

    /// How long it takes there and back, however small it is.
    fn way(&self, now: Instant) -> Duration {
        self.floor.0.saturating_sub(self.takes(now, self.floor.1 as f64))
    }

    fn late(&self, now: Instant) -> Option<Late> {
        if self.floor.0 == Duration::MAX {
            return None;
        }
        let first = self.link.front()?;
        let due = first.gone + self.way(now) * 5 / 4 + Duration::from_millis(8);
        let by = now.checked_duration_since(due)?;
        let nap = now.duration_since(self.sign.0) > SILENT;
        let waits: f64 = self.link.iter().map(|s| s.bytes as f64).sum();
        // What is larger than its share was being made already.
        let share = LOST_IN_NAP as f64 * SHARE_OF_NAP;
        let since = || self.link.iter().filter(|s| s.at >= due).map(|s| share.min(s.bytes as f64)).sum();
        let lost = LOST_IN_NAP as f64 - if nap { since() } else { waits };
        Some(Late { by, left: lost.min(AHEAD_OF_NAP.as_secs_f64() * self.carries.rate(now) - waits), nap })
    }

    /// Whether anything is on its way, and whether it seems to have got lost there.
    pub fn on_way(&self, now: Instant) -> Option<bool> {
        let first = self.link.front()?;
        Some(if self.floor.0 == Duration::MAX {
            now.duration_since(first.at) > FIRST
        } else {
            self.late(now).is_some_and(|l| l.by > STUCK)
        })
    }

    /// So many packets have come from the other side by now, whatever is in them.
    pub fn signs(&mut self, now: Instant, packets: u64) {
        if packets != self.sign.1 {
            self.sign = (now, packets);
        }
        let nap = self.late(now).is_some_and(|l| l.nap);
        if nap && !self.nap {
            self.naps = [Some(now), self.naps[0]];
        }
        self.nap = nap;
    }


    /// How long the next picture should wait.
    pub fn wait(&self, now: Instant) -> Duration {
        self.wait_behind(now, self.last, &[], AHEAD)
    }

    /// The same for one that takes a while until it can be sent. `last`: when the one before was
    /// begun. It may wait for so long on its way, for those that are there already and for some
    /// that are about to be, of these sizes.
    pub fn wait_behind(&self, now: Instant, last: Option<Instant>, coming: &[f64], ahead: Duration) -> Duration {
        let gap = Duration::from_secs_f64((1.0 / OFTEN).max(FRAME / FRAMES / self.carries.rate(now)));
        let (gap, full) = match self.late(now) {
            // Something new should be among what comes when the nap is over, but not all of it:
            // whoever looks has to go through all of them.
            Some(l) => (gap.max(l.by / 8), l.left < 0.0),
            // The first one tells how large the others may be.
            None => (gap, !self.carries.is_known() && !self.link.is_empty()),
        };
        // Whoever does not look right now has to go through all of them later.
        let gap = gap.max(self.view.late(now) / 4);
        let gap = last.map_or(Duration::ZERO, |t| (t + gap).saturating_duration_since(now));
        let wait = gap.max(self.behind(now, coming).saturating_sub(ahead));
        let full = full || self.link.len() + self.view.on.len() >= MOST_WAITING;
        // Then it depends on an answer, and nobody knows when that comes.
        if full { wait.max(ASK_AGAIN) } else { wait }
    }

    /// How long something new would have to wait for what is before it: on the link, or over there
    /// until that has been seen. Some of it may not be sent yet, but is about to be.
    pub fn behind(&self, now: Instant, coming: &[f64]) -> Duration {
        let way = if self.floor.0 == Duration::MAX { Duration::ZERO } else { self.way(now) };
        // When each has left, and when the answer comes that it has been seen.
        let mut gone = self.gone.max(now);
        let mut seen = self.view.ended;
        for (at, bytes) in &self.view.on {
            seen = seen.max(*at) + self.view.takes(*bytes as f64);
        }
        seen = seen.max(now);
        for s in &self.link {
            seen = seen.max(s.gone + way) + self.view.takes(s.bytes as f64);
        }
        for bytes in coming {
            gone += self.takes(now, *bytes);
            seen = seen.max(gone + way) + self.view.takes(*bytes);
        }
        gone.max(seen.checked_sub(way).unwrap_or(gone)).saturating_duration_since(now)
    }

    pub fn room(&self, now: Instant) -> Room {
        let naps = self.naps[1].is_some_and(|t| now.duration_since(t) < NAPPING);
        let rate = self.carries.rate(now) * if naps { WITH_NAPS } else { 1.0 };
        // More than that may be more than fits, for all that is known.
        let dare = if self.carries.is_known() { LITTLE.max(self.proven(now) * DARE) } else { TRY };
        let most = match self.late(now) {
            Some(l) if l.nap => dare.min((l.left * SHARE_OF_NAP).max(LEAST_IN_NAP)),
            _ => dare,
        };
        Room { rate, most: most as usize, each: self.view.each, byte: self.view.byte }
    }

    /// The most that got through well, or less if that was long ago.
    fn proven(&self, now: Instant) -> f64 {
        self.proven.1 * (-now.duration_since(self.proven.0).as_secs_f64() / HALF_LIFE.as_secs_f64()).exp2()
    }

    /// Bits per second, for video that sets its own sizes.
    pub fn rate(&self, now: Instant) -> f64 {
        // What the other side can look at in a second, if it is never idle and never late.
        let seen = (0.8 - self.view.each * FEW).max(0.2) / self.view.byte.max(1e-12);
        ((self.carries.rate(now) * self.share).min(seen) * 8.0).clamp(LEAST, VIDEO)
    }

    /// The same for what stands still, if it is made so many times a second at most. Then it does
    /// not matter if the other side takes long for each.
    pub fn rate_at_rest(&self, now: Instant, often: f64) -> f64 {
        let seen = AT_REST / self.view.byte.max(1e-12) * often;
        ((self.carries.rate(now) * self.share).min(seen) * 8.0).clamp(LEAST, VIDEO).max(self.rate(now))
    }

    pub fn sent(&mut self, now: Instant, bytes: usize) {
        let behind = !self.link.is_empty();
        self.last = Some(now);
        self.held += self.gone.saturating_duration_since(now).saturating_sub(AHEAD);
        self.gone = self.gone.max(now) + self.takes(now, bytes as f64);
        self.link.push_back(Sent { at: now, bytes, behind, gone: self.gone });
        self.judge(now);
    }

    /// For video that sets its own sizes: less of it if it has to be held back.
    fn judge(&mut self, now: Instant) {
        let over = now.duration_since(self.judged);
        if over < Duration::from_millis(500) {
            return;
        }
        let share = self.held.as_secs_f64() / over.as_secs_f64();
        self.share = (self.share * if share > 0.2 { 0.8 } else { 1.1 }).clamp(0.2, 0.8);
        (self.held, self.judged) = (Duration::ZERO, now);
    }

    pub fn got(&mut self, now: Instant, arrival: Option<Arrival>) {
        let Some(s) = self.link.pop_front() else { return };
        self.view.begin(now, s.bytes);
        let took = now.duration_since(s.at);
        self.trips = (self.trips.0 + 1, self.trips.1 + took, self.trips.2.max(took));
        let a = arrival.unwrap_or_default();
        // Of each picture, so not together with the rest.
        tracing::debug!(
            target: "wunoo_core::screen::each",
            "got bytes={} took={:.1} came={:.1} after={:.1} left={}",
            s.bytes, took.as_secs_f64() * 1e3, a.took.as_secs_f64() * 1e3, a.after.as_secs_f64() * 1e3, self.link.len(),
        );
        let least = self.floor;
        self.floor = self.floor.min((took, s.bytes));
        // One that was sent behind another began when that one ended.
        let queued = s.behind && s.at + self.floor.0 < self.heard;
        if let Some(a) = arrival {
            // Unless it slept.
            let queued = queued && a.after < NAP;
            let after = if self.carries.is_known() { a.after.min((self.takes(now, PACKET as f64) * 4).max(BLINK)) } else { a.after };
            let (bytes, time) = if queued { (s.bytes, after + a.took) } else { (s.bytes.saturating_sub(PACKET), a.took) };
            self.carries.add(now, bytes, time);
            let before = if queued { self.burst } else { (0, Duration::ZERO) };
            self.burst = (before.0 + s.bytes, before.1 + if queued { a.after + a.took } else { a.took });
            if self.burst.1 <= EACH {
                self.proven = (now, self.proven(now).max(self.burst.0 as f64));
            } else if a.took > EACH {
                self.proven.1 = self.proven.1.min(s.bytes as f64 / 2.0);
            }
        } else if !self.carries.is_known() {
            self.carries.guess(now);
        } else {
            // It does not tell, but the answers are as far apart as the pictures were, and what a
            // large one takes longer than a small one is the time of so many bytes.
            let (bytes, time) = if queued {
                (s.bytes, now.duration_since(self.heard))
            } else {
                (s.bytes.saturating_sub(least.1), took.saturating_sub(least.0))
            };
            if queued && time < NAP || bytes >= ENOUGH {
                self.carries.add(now, bytes, time.max(BLINK / 8));
                if time <= EACH {
                    self.proven = (now, self.proven(now).max(s.bytes as f64));
                } else {
                    self.proven.1 = self.proven.1.min(s.bytes as f64 / 2.0);
                }
            }
        }
        self.heard = now;
        // It left so long ago as the way there and back takes, and then came the next ones.
        let rate = self.carries.rate(now);
        self.gone = now - self.way(now);
        for s in &mut self.link {
            self.gone = self.gone.max(s.at) + Duration::from_secs_f64(s.bytes as f64 / rate);
            s.gone = self.gone;
        }
        if now.duration_since(self.told) > Duration::from_millis(500) {
            self.told = now;
            tracing::debug!(
                ?took, floor = ?self.floor.0, on_link = self.link.len(), mbit = self.carries.rate(now) * 8.0 / 1e6,
                most = self.room(now).most, share = self.share, each = self.view.each * 1e3,
                per_kb = self.view.byte * 1e6, "screen: link"
            );
        }
    }

    /// `took`: how long it was looked at, if the other side says that.
    pub fn seen(&mut self, now: Instant, took: Option<Duration>) {
        self.view.end(now, took);
    }

    /// What is known, in short, and how long pictures took since the last time that this was asked.
    pub fn about(&mut self, now: Instant) -> String {
        let ms = |d: Duration| (d.as_secs_f64() * 1e3).round();
        let (n, all, most) = std::mem::take(&mut self.trips);
        format!(
            "there and back in {} ms, most {}; link {:.1} Mbit/s and {} ms far, {} KB at once; looked at for {:.1} ms and {:.2} for each KB",
            ms(all / n.max(1)),
            ms(most),
            self.carries.rate(now) * 8.0 / 1e6,
            if self.floor.0 == Duration::MAX { 0.0 } else { ms(self.way(now)) },
            self.room(now).most / 1000,
            self.view.each * 1e3,
            self.view.byte * 1e6,
        )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(16_667);
    const MS: Duration = Duration::from_millis(1);
    /// What moves, and what gets sharper.
    const GOOD: Duration = Duration::from_millis(33);
    const STILL: Duration = Duration::from_millis(70);

    /// A link in a world of its own: bytes a second, how far it is to the other side, and
    /// whether it sleeps at a time, until when.
    pub struct World {
        carries: f64,
        pub far: Duration,
        pub sleeps: Box<dyn Fn(Duration) -> Option<Duration>>,
        free: Duration,
        before: Duration,
        /// When the answer comes, when it was taken, and what the answer says.
        pub coming: VecDeque<(Duration, Duration, Arrival)>,
        /// When it is known here that packets have got there.
        signs: VecDeque<Duration>,
        heard: u64,
        /// One in so many packets.
        loses: Option<u64>,
        packets: u64,
        gaps: Gaps,
        tells: bool,
    }

    #[derive(Debug, Default)]
    struct Seen {
        /// How old what one sees was when it came, for each picture.
        ages: Vec<Duration>,
        sizes: Vec<usize>,
    }

    impl Seen {
        fn age(&mut self, part: f64) -> Duration {
            self.ages.sort();
            self.ages[(self.ages.len() as f64 * part) as usize]
        }
    }

    impl World {
        pub fn new(mbit: f64, far: Duration) -> Self {
            Self {
                carries: mbit * 1e6 / 8.0,
                far,
                sleeps: Box::new(|_| None),
                free: Duration::ZERO,
                before: Duration::ZERO,
                coming: VecDeque::new(),
                signs: VecDeque::new(),
                heard: 0,
                loses: None,
                packets: 0,
                gaps: Gaps::default(),
                tells: true,
            }
        }

        fn awake(&self, mut t: Duration) -> Duration {
            while let Some(until) = (self.sleeps)(t) {
                t = until;
            }
            t
        }

        /// A packet after the other. When its last one arrives, and what the other side says.
        pub fn carry(&mut self, now: Duration, bytes: usize) -> (Duration, Arrival) {
            // What is there at the same time is taken together.
            let mut there: Vec<(Duration, usize)> = vec![];
            for i in 0..bytes.div_ceil(PACKET) {
                let size = PACKET.min(bytes - i * PACKET);
                self.free = self.awake(self.free.max(now)) + Duration::from_secs_f64(size as f64 / self.carries);
                self.packets += 1;
                let mut at = self.free + self.far;
                if self.loses.is_some_and(|n| self.packets % n == 0) {
                    // It is noticed over there, asked for and sent again.
                    at += self.far * 2 + 5 * MS;
                }
                match there.last_mut() {
                    Some((last, n)) if at <= *last => *n += size,
                    _ => there.push((at, size)),
                }
                self.signs.push_back(at + self.far);
            }
            let took = there.windows(2).map(|w| self.gaps.count(w[1].0 - w[0].0, w[1].1)).sum();
            let (first, last) = (there[0].0, there[there.len() - 1].0);
            let after = first.saturating_sub(self.before);
            self.before = last;
            (last, Arrival { took, after })
        }

        /// How many packets have come back by now.
        pub fn heard(&mut self, now: Duration) -> u64 {
            while self.signs.pop_front_if(|t| *t <= now).is_some() {
                self.heard += 1;
            }
            self.heard
        }

        /// Shows something for some seconds: `wants` says how large the picture at a time would
        /// be if nothing limited it.
        fn show(&mut self, p: &mut Pace, start: Instant, from: u64, to: u64, wants: impl Fn(u64) -> usize) -> Seen {
            self.fill(p, start, from, to, |n, room| wants(n).min(room.of(GOOD)))
        }

        fn fill(&mut self, p: &mut Pace, start: Instant, from: u64, to: u64, wants: impl Fn(u64, Room) -> usize) -> Seen {
            let mut seen = Seen::default();
            let mut next = MS * (from * 1000) as u32;
            let mut n = 0;
            for t in from * 4000..to * 4000 {
                let now = MS / 4 * t as u32;
                p.signs(start + now, self.heard(now));
                while self.coming.front().is_some_and(|c| c.0 <= now) {
                    let (at, taken, a) = self.coming.pop_front().unwrap();
                    p.got(start + at, Some(a).filter(|_| self.tells));
                    p.seen(start + at + MS, Some(MS));
                    seen.ages.push(at - self.far - taken);
                }
                if now >= next && p.wait(start + now).is_zero() {
                    let bytes = wants(n, p.room(start + now)).max(200);
                    n += 1;
                    next = now + FRAME;
                    p.sent(start + now, bytes);
                    let (last, arrival) = self.carry(now, bytes);
                    seen.sizes.push(bytes);
                    self.coming.push_back((last + self.far, now, arrival));
                }
            }
            seen
        }
    }

    /// A page that scrolls, in HEVC.
    fn scroll(_: u64) -> usize {
        2700
    }

    #[test]
    fn a_fast_link_is_used_at_once() {
        let start = Instant::now();
        let (mut p, mut w) = (Pace::new(start), World::new(150.0, 2 * MS));
        // A new page each time: large pictures.
        let mut s = w.show(&mut p, start, 0, 1, |_| 110_000);
        assert!(s.sizes[0] <= 40_000, "careful at first: {}", s.sizes[0]);
        assert!(s.sizes[2] > 100_000, "{:?}", &s.sizes[..5]);
        assert!(s.age(0.5) < 15 * MS, "{:?}", s.age(0.5));
        assert!(p.rate(start + 1000 * MS) > 20e6);
    }

    #[test]
    fn a_thin_link_is_known_after_the_first_picture() {
        for mbit in [0.5, 1.0, 2.0, 6.0] {
            let start = Instant::now();
            let (mut p, mut w) = (Pace::new(start), World::new(mbit, 15 * MS));
            let mut s = w.show(&mut p, start, 0, 2, |_| 100_000);
            // Each takes no longer than it should, from the second on.
            let most = (mbit * 1e6 / 8.0 * 0.045) as usize;
            assert!(s.sizes[2..].iter().all(|b| *b <= most.max(200)), "{mbit}: {:?}", &s.sizes[..8]);
            s.ages.drain(..3);
            assert!(s.age(0.9) < 110 * MS, "{mbit}: {:?}", s.age(0.9));
            let used = s.sizes.iter().sum::<usize>() as f64 * 8.0 / 2e6;
            assert!(used > mbit * 0.6, "{mbit}: only {used} used");
        }
    }

    #[test]
    fn a_link_is_never_idle_while_there_is_something_to_send() {
        for (mbit, far) in [(0.6, 100 * MS), (2.0, 30 * MS), (2.0, 5 * MS), (8.0, 100 * MS), (20.0, 20 * MS)] {
            let start = Instant::now();
            let (mut p, mut w) = (Pace::new(start), World::new(mbit, far));
            w.show(&mut p, start, 0, 1, scroll);
            let mut s = w.fill(&mut p, start, 1, 4, |_, room| room.of(STILL));
            let used = s.sizes.iter().sum::<usize>() as f64 * 8.0 / 3e6;
            assert!(used > mbit * 0.85, "{mbit}: only {used} used");
            // Each takes 70 ms, and the next one is there a little before that one has left.
            assert!(s.age(0.9) < far + 110 * MS, "{mbit}: {:?}", s.age(0.9));
        }
    }

    #[test]
    fn scrolling_is_smooth_on_one_megabit() {
        let start = Instant::now();
        let (mut p, mut w) = (Pace::new(start), World::new(1.0, 20 * MS));
        w.show(&mut p, start, 0, 1, scroll);
        let mut s = w.show(&mut p, start, 1, 5, scroll);
        assert!(s.ages.len() > 4 * 28, "{} pictures", s.ages.len());
        assert!(s.age(0.9) < 90 * MS, "{:?}", s.age(0.9));
    }

    #[test]
    fn naps_of_the_radio_cost_neither_pictures_nor_quality() {
        // As measured on a hotspot with 2.4 GHz: awake for 100 ms, then asleep for 200.
        let start = Instant::now();
        let (mut p, mut w) = (Pace::new(start), World::new(40.0, 2 * MS));
        w.sleeps = Box::new(|t| {
            let into = t.as_micros() as u64 % 300_000;
            (into < 200_000).then(|| t + Duration::from_micros(200_000 - into))
        });
        w.show(&mut p, start, 0, 1, scroll);
        let s = w.show(&mut p, start, 1, 9, scroll);
        assert!(s.sizes.len() > 8 * 40, "{} pictures", s.sizes.len());
        // A page is then not as sharp as it could be, or the next one would come later. But not as
        // if the link were slow either.
        let page = w.show(&mut p, start, 9, 10, |_| 110_000);
        assert!(page.sizes[..6].iter().sum::<usize>() > 120_000, "{:?}", &page.sizes[..6]);
    }

    #[test]
    fn a_single_nap_costs_no_quality() {
        let start = Instant::now();
        let (mut p, mut w) = (Pace::new(start), World::new(10.0, 3 * MS));
        w.sleeps = Box::new(|t| (2000 * MS..2150 * MS).contains(&t).then_some(2150 * MS));
        w.show(&mut p, start, 0, 2, scroll);
        let before = p.room(start + 2000 * MS).of(GOOD);
        let s = w.show(&mut p, start, 2, 3, |_| 110_000);
        // Small ones while it lasts, and then as before.
        assert!(s.sizes[1..5].iter().all(|b| *b <= 15_000), "{:?}", &s.sizes[..8]);
        let after = p.room(start + 3000 * MS).of(GOOD);
        assert!(after as f64 > before as f64 * 0.8, "{before} before, {after} after");
    }

    #[test]
    fn stops_do_not_cost_quality() {
        // As measured: 10 Mbit/s, and again and again nothing for 600 ms.
        let start = Instant::now();
        let (mut p, mut w) = (Pace::new(start), World::new(10.0, 3 * MS));
        w.sleeps = Box::new(|t| {
            let into = t.as_micros() as u64 % 2_000_000;
            (into < 600_000).then(|| t + Duration::from_micros(600_000 - into))
        });
        w.show(&mut p, start, 0, 4, scroll);
        // Soon after a stop.
        let rate = p.carries.rate(start + 4000 * MS) * 8.0;
        assert!(rate > 6e6, "{rate}");
    }

    #[test]
    fn one_that_does_not_tell_is_no_problem() {
        for (mbit, far) in [(150.0, 2 * MS), (10.0, 5 * MS), (2.0, 20 * MS), (0.8, 40 * MS)] {
            let start = Instant::now();
            let (mut p, mut w) = (Pace::new(start), World::new(mbit, far));
            w.tells = false;
            w.show(&mut p, start, 0, 2, |n| if n % 30 == 0 { 60_000 } else { 2700 });
            let mut s = w.show(&mut p, start, 2, 4, |n| if n % 30 == 0 { 60_000 } else { 2700 });
            let rate = p.carries.rate(start + 4000 * MS) * 8.0 / 1e6;
            assert!((mbit.min(40.0) * 0.4..mbit * 1.5).contains(&rate), "{mbit}: {rate} Mbit/s");
            let possible = mbit * 1e6 / 8.0 * 2.0 / 2700.0;
            assert!(s.sizes.len() as f64 > possible.min(100.0) * 0.9, "{mbit}: {} pictures", s.sizes.len());
            assert!(s.age(0.9) < far + 70 * MS, "{mbit}: {:?}", s.age(0.9));
        }
    }

    #[test]
    fn what_gets_lost_does_not_make_a_link_slow() {
        for (mbit, each) in [(8.0, 30), (2.0, 25), (20.0, 100)] {
            let start = Instant::now();
            let (mut p, mut w) = (Pace::new(start), World::new(mbit, 20 * MS));
            w.loses = Some(each);
            w.show(&mut p, start, 0, 3, |n| if n % 20 == 0 { 60_000 } else { 2700 });
            let rate = p.carries.rate(start + 3000 * MS) * 8.0 / 1e6;
            assert!((mbit * 0.7..mbit * 1.4).contains(&rate), "{mbit}: {rate}");
        }
    }

    #[test]
    fn a_link_that_gets_better_or_worse_is_noticed_soon() {
        let start = Instant::now();
        let (mut p, mut w) = (Pace::new(start), World::new(40.0, 3 * MS));
        w.show(&mut p, start, 0, 2, |_| 20_000);
        w.carries = 1e6 / 8.0;
        w.show(&mut p, start, 2, 3, |_| 20_000);
        let mut s = w.show(&mut p, start, 3, 5, |_| 20_000);
        assert!(s.age(0.9) < 110 * MS, "{:?}", s.age(0.9));
        w.carries = 40e6 / 8.0;
        w.show(&mut p, start, 5, 6, |_| 100_000);
        let room = p.room(start + 6000 * MS).of(GOOD);
        assert!(room > 80_000, "after a second: {room}");
    }

    #[test]
    fn far_away_is_not_slow() {
        // 20 Mbit/s, but 100 ms in each direction.
        let start = Instant::now();
        let (mut p, mut w) = (Pace::new(start), World::new(20.0, 100 * MS));
        w.show(&mut p, start, 0, 1, scroll);
        let mut s = w.show(&mut p, start, 1, 5, scroll);
        assert!(s.sizes.len() > 4 * 55, "{} pictures", s.sizes.len());
        assert!(s.age(0.9) < 110 * MS, "{:?}", s.age(0.9));
    }

    /// Over a fast link to one that takes so long for each, with these sizes in turn. How many
    /// there are in the last ten of twenty seconds, how old most of them are when they have been
    /// seen, and what is known in the end.
    fn look(takes: impl Fn(usize) -> Duration, tells: bool, sizes: &[usize]) -> (usize, Duration, Room) {
        let start = Instant::now();
        let mut p = Pace::new(start);
        let (mut done, mut coming, mut late) = (Duration::ZERO, VecDeque::new(), vec![]);
        for i in 0..20_000 {
            let now = MS * i;
            while coming.front().is_some_and(|(t, _)| *t <= now) {
                let (at, took) = coming.pop_front().unwrap();
                p.seen(start + at, Some(took).filter(|_| tells));
            }
            if i % 16 == 0 && p.wait(start + now).is_zero() {
                let bytes = sizes[late.len() % sizes.len()];
                p.sent(start + now, bytes);
                p.got(start + now + 3 * MS, Some(Arrival { took: MS, after: 10 * MS }));
                done = done.max(now + 3 * MS) + takes(bytes);
                coming.push_back((done, takes(bytes)));
                late.push((now, done - now));
            }
        }
        let mut ages: Vec<_> = late.iter().filter(|l| l.0 >= 10_000 * MS).map(|l| l.1).collect();
        ages.sort();
        (ages.len(), ages[ages.len() * 9 / 10], p.room(start + 20_000 * MS))
    }

    #[test]
    fn slow_eyes_get_fewer_pictures_but_good_ones() {
        for tells in [true, false] {
            // 30 ms for each, however large.
            let (n, age, room) = look(|_| 30 * MS, tells, &[20_000, 2000, 90_000]);
            assert!(n > 10 * 28, "{n}");
            assert!(age < 80 * MS, "{age:?}");
            assert!(room.of(GOOD) > 60_000, "{room:?}");
        }
    }

    #[test]
    fn eyes_that_are_slow_for_large_ones_get_smaller_ones() {
        for tells in [true, false] {
            // 9 ms for each, and as much again for 13 KB.
            let takes = |bytes: usize| 9 * MS + Duration::from_micros(bytes as u64 * 7 / 10);
            for sizes in [&[90_000, 2000, 2000, 2000][..], &[60_000]] {
                let (_, _, room) = look(takes, tells, sizes);
                let of = room.of(GOOD);
                assert!((20_000..45_000).contains(&of), "{sizes:?}: {of} {room:?}");
            }
            let (n, age, _) = look(takes, tells, &[2700]);
            assert!(n > 10 * 55, "{n}");
            assert!(age < 40 * MS, "{age:?}");
        }
    }

    #[test]
    fn eyes_that_stop_once_are_not_slow() {
        // 3 ms for each, but nothing for more than a second, at first and once more.
        let start = Instant::now();
        let mut p = Pace::new(start);
        let (mut done, mut coming, mut sent) = (Duration::ZERO, VecDeque::new(), vec![]);
        for i in 0..8000 {
            let now = MS * i;
            while coming.front().is_some_and(|t| *t <= now) {
                p.seen(start + coming.pop_front().unwrap(), None);
            }
            if i % 16 == 0 && p.wait(start + now).is_zero() {
                p.sent(start + now, 2700);
                p.got(start + now + 3 * MS, Some(Arrival { took: MS, after: 10 * MS }));
                let stop = if sent.is_empty() || (4000..4016).contains(&i) { 1100 * MS } else { 3 * MS };
                done = done.max(now + 3 * MS) + stop;
                coming.push_back(done);
                sent.push(i);
            }
        }
        let within = |r: std::ops::Range<u32>| sent.iter().filter(|i| r.contains(i)).count();
        assert!(within(0..1100) < 25, "{} while it stops", within(0..1100));
        for second in [1500..2500, 5500..6500] {
            assert!(within(second.clone()) > 55, "{second:?}: {}", within(second.clone()));
        }
    }

    #[test]
    fn nothing_is_sent_into_the_void() {
        let start = Instant::now();
        let (mut p, mut w) = (Pace::new(start), World::new(40.0, MS));
        w.show(&mut p, start, 0, 1, scroll);
        w.sleeps = Box::new(|t| (t < Duration::from_secs(1000)).then_some(Duration::from_secs(1000)));
        let s = w.show(&mut p, start, 1, 11, |_| 2700);
        assert!(s.sizes.len() <= MOST_WAITING, "{}", s.sizes.len());
        // Most of them in the beginning, as naps are short.
        assert!(s.sizes.len() > 15);
    }

    #[test]
    fn video_that_sets_its_own_sizes_finds_what_fits() {
        // Of a phone: it only takes a rate, and what it makes is what it is.
        let start = Instant::now();
        let (mut p, mut w) = (Pace::new(start), World::new(3.0, 5 * MS));
        let mut ages = vec![];
        let mut coming: VecDeque<(Duration, Duration, Arrival)> = VecDeque::new();
        for i in 0..60 * 20 {
            let now = FRAME * i;
            while coming.front().is_some_and(|c| c.0 <= now) {
                let (at, taken, a) = coming.pop_front().unwrap();
                p.got(start + at, Some(a));
                p.seen(start + at + MS, Some(MS));
                if i > 60 * 10 {
                    ages.push(at - taken);
                }
            }
            if p.wait(start + now) <= 14 * MS {
                let bytes = (p.rate(start + now) / 8.0 / 60.0) as usize;
                p.sent(start + now, bytes);
                let (last, arrival) = w.carry(now, bytes);
                coming.push_back((last + w.far, now, arrival));
            }
        }
        let rate = p.rate(start + FRAME * 1200);
        assert!((1.2e6..3.2e6).contains(&rate), "{rate}");
        ages.sort();
        assert!(ages.len() > 500, "{} pictures in ten seconds", ages.len());
        assert!(ages[ages.len() * 9 / 10] < 90 * MS, "{:?}", ages[ages.len() * 9 / 10]);
    }
}
