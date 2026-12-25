//! How large and how many the pictures of a screen may be, so that what one sees is never old.
//!
//! A slow link is no reason to wait: it gets pictures that fit it. What fits is known from how
//! long pictures take to arrive, from their first byte to their last. That does not depend on
//! how far away the other side is, nor on what a radio does in between: one that takes naps, to
//! save power or because something else uses it, holds everything back for a tenth of a second
//! and more, and then delivers it at once.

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
const AHEAD: Duration = Duration::from_millis(25);
/// The same when they are held up, and will all come at once.
const AHEAD_OF_NAP: Duration = Duration::from_millis(80);
/// It may be no nap but a link that has become slow. Then all of this has to get through before
/// anything new is seen.
const LOST_IN_NAP: usize = 48_000;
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

pub const MOST_WAITING: usize = 40;
const ASK_AGAIN: Duration = Duration::from_millis(4);
/// Pictures a second. A little more than screens have, so that it is them who set the beat.
const OFTEN: f64 = 125.0;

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

/// Whether the one who looks keeps up, from how long pictures stay there. What is slow is not
/// told from what naps, so the fastest of each half second counts.
struct View {
    on: VecDeque<Instant>,
    since: Instant,
    ended: Instant,
    fastest: Option<Duration>,
    /// How long each took that had to wait for the one before.
    each: Vec<Duration>,
    floor: Duration,
    /// Pictures a second that turned out to be all it can do.
    full: f64,
}

impl View {
    const JUDGED_EVERY: Duration = Duration::from_millis(500);
    const QUEUE: Duration = Duration::from_millis(25);
    /// Fewer pictures than this do not tell how fast it is.
    const ENOUGH: usize = 4;

    fn new(now: Instant) -> Self {
        Self { on: VecDeque::new(), since: now, ended: now, fastest: None, each: vec![], floor: Duration::MAX, full: OFTEN }
    }

    fn begin(&mut self, now: Instant) {
        if self.on.is_empty() && now.duration_since(self.ended) > Self::JUDGED_EVERY {
            // Nothing came for a while, which says nothing about the eyes.
            (self.since, self.fastest) = (now, None);
            self.each.clear();
        }
        self.on.push_back(now);
    }

    /// For how long nothing has been seen that should have been by now.
    fn late(&self, now: Instant) -> Duration {
        let usual = if self.floor == Duration::MAX { Duration::ZERO } else { self.floor };
        self.on.front().map_or(Duration::ZERO, |t| now.saturating_duration_since(*t + usual + Self::QUEUE))
    }

    /// Pictures a second that may come from now on.
    fn end(&mut self, now: Instant, often: f64) -> f64 {
        let Some(t) = self.on.pop_front() else { return often };
        if t < self.ended {
            self.each.push(now.duration_since(self.ended));
        }
        self.ended = now;
        let took = now.duration_since(t);
        let fastest = self.fastest.map_or(took, |f| f.min(took));
        self.fastest = Some(fastest);
        self.floor = self.floor.min(took);
        let over = now.duration_since(self.since);
        if over < Self::JUDGED_EVERY {
            return often;
        }
        let queue = fastest - self.floor;
        let often = if queue > Self::QUEUE {
            if self.each.len() < Self::ENOUGH {
                // It may have stopped only once, which does not make it slow.
                return often;
            }
            self.each.sort();
            let but_one = &self.each[..self.each.len() - 1];
            let each = but_one.iter().sum::<Duration>() / but_one.len() as u32;
            self.full = (1.0 / each.max(SHORTEST).as_secs_f64()).min(OFTEN);
            often.min(self.full * 0.9)
        } else {
            // Carefully where it was too much before, which may have changed since.
            let more = if often < self.full * 0.8 { 1.5 } else { 1.05 };
            self.full = (self.full * 1.02).min(OFTEN);
            often * more
        };
        tracing::debug!(?queue, floor = ?self.floor, full = self.full, often, "screen: viewer");
        (self.since, self.fastest) = (now, None);
        self.each.clear();
        often.clamp(5.0, OFTEN)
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
    view: View,
    often: f64,
    last: Option<Instant>,
    /// For video that sets its own sizes: what share of `carries` it may take.
    share: f64,
    held: Duration,
    judged: Instant,
    told: Instant,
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
            view: View::new(now),
            often: OFTEN,
            last: None,
            share: 0.7,
            held: Duration::ZERO,
            judged: now,
            told: now,
        }
    }

    fn takes(&self, now: Instant, bytes: f64) -> Duration {
        Duration::from_secs_f64(bytes / self.carries.rate(now))
    }

    /// How long it takes there and back, however small it is.
    fn way(&self, now: Instant) -> Duration {
        self.floor.0.saturating_sub(self.takes(now, self.floor.1 as f64))
    }

    /// How long the oldest one that should have got there by now is late, and how much waits
    /// with it.
    fn late(&self, now: Instant) -> Option<(Duration, usize)> {
        if self.floor.0 == Duration::MAX {
            return None;
        }
        let first = self.link.front()?;
        let due = first.gone + self.way(now) * 5 / 4 + Duration::from_millis(8);
        let by = now.checked_duration_since(due)?;
        Some((by, self.link.iter().map(|s| s.bytes).sum()))
    }

    /// How long the next picture should wait.
    pub fn wait(&self, now: Instant) -> Duration {
        let gap = Duration::from_secs_f64((1.0 / self.often).max(FRAME / FRAMES / self.carries.rate(now)));
        let (gap, full) = match self.late(now) {
            // Something new should be among what comes when the nap is over, but not all of it:
            // whoever looks has to go through all of them.
            Some((by, bytes)) => (gap.max(by / 8), bytes > LOST_IN_NAP || self.takes(now, bytes as f64) > AHEAD_OF_NAP),
            // The first one tells how large the others may be.
            None => (gap, !self.carries.is_known() && !self.link.is_empty()),
        };
        // Whoever does not look right now has to go through all of them later.
        let gap = gap.max(self.view.late(now) / 4);
        let gap = self.last.map_or(Duration::ZERO, |t| (t + gap).saturating_duration_since(now));
        let wait = gap.max(self.gone.saturating_duration_since(now).saturating_sub(AHEAD));
        let full = full || self.link.len() + self.view.on.len() >= MOST_WAITING;
        // Then it depends on an answer, and nobody knows when that comes.
        if full { wait.max(ASK_AGAIN) } else { wait }
    }

    pub fn room(&self, now: Instant) -> Room {
        let rate = self.carries.rate(now);
        // More than that may be more than fits, for all that is known.
        let dare = if self.carries.is_known() { LITTLE.max(self.proven(now) * DARE) } else { TRY };
        Room { rate, most: dare as usize }
    }

    /// The most that got through well, or less if that was long ago.
    fn proven(&self, now: Instant) -> f64 {
        self.proven.1 * (-now.duration_since(self.proven.0).as_secs_f64() / HALF_LIFE.as_secs_f64()).exp2()
    }

    /// Bits per second, for video that sets its own sizes.
    pub fn rate(&self, now: Instant) -> f64 {
        (self.carries.rate(now) * 8.0 * self.share).clamp(LEAST, VIDEO)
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
        self.view.begin(now);
        let Some(s) = self.link.pop_front() else { return };
        let took = now.duration_since(s.at);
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
                most = self.room(now).most, share = self.share, often = self.often, "screen: link"
            );
        }
    }

    pub fn seen(&mut self, now: Instant) {
        self.often = self.view.end(now, self.often);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(16_667);
    const MS: Duration = Duration::from_millis(1);
    /// What moves, and what gets sharper.
    const GOOD: Duration = Duration::from_millis(33);
    const STILL: Duration = Duration::from_millis(70);

    /// A link in a world of its own: bytes a second, how far it is to the other side, and
    /// whether it sleeps at a time, until when.
    struct World {
        carries: f64,
        far: Duration,
        sleeps: Box<dyn Fn(Duration) -> Option<Duration>>,
        free: Duration,
        before: Duration,
        /// When the answer comes, when it was taken, and what the answer says.
        coming: VecDeque<(Duration, Duration, Arrival)>,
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
        fn new(mbit: f64, far: Duration) -> Self {
            Self {
                carries: mbit * 1e6 / 8.0,
                far,
                sleeps: Box::new(|_| None),
                free: Duration::ZERO,
                before: Duration::ZERO,
                coming: VecDeque::new(),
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
        fn carry(&mut self, now: Duration, bytes: usize) -> (Duration, Arrival) {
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
            }
            let took = there.windows(2).map(|w| self.gaps.count(w[1].0 - w[0].0, w[1].1)).sum();
            let (first, last) = (there[0].0, there[there.len() - 1].0);
            let after = first.saturating_sub(self.before);
            self.before = last;
            (last, Arrival { took, after })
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
                while self.coming.front().is_some_and(|c| c.0 <= now) {
                    let (at, taken, a) = self.coming.pop_front().unwrap();
                    p.got(start + at, Some(a).filter(|_| self.tells));
                    p.seen(start + at + MS);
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
        // A page then comes as sharp as it can, and not as if the link were slow.
        let page = w.show(&mut p, start, 9, 10, |_| 110_000);
        assert!(page.sizes[..6].iter().sum::<usize>() > 200_000, "{:?}", &page.sizes[..6]);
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

    #[test]
    fn slow_eyes_get_fewer_pictures_but_good_ones() {
        // 30 ms for each, over a fast link.
        let start = Instant::now();
        let mut p = Pace::new(start);
        let (mut done, mut coming, mut late, mut n) = (Duration::ZERO, VecDeque::new(), vec![], 0);
        for i in 0..20_000 {
            let now = MS * i;
            while coming.front().is_some_and(|t| *t <= now) {
                p.seen(start + coming.pop_front().unwrap());
            }
            if i % 16 == 0 && p.wait(start + now).is_zero() {
                p.sent(start + now, 20_000);
                p.got(start + now + 3 * MS, Some(Arrival { took: MS, after: 10 * MS }));
                done = done.max(now) + 30 * MS;
                coming.push_back(done);
                late.push(done - now);
                n += 1;
            }
        }
        assert!(n > 20 * 25, "{n}");
        assert!(p.room(start + 20_000 * MS).of(GOOD) > 60_000);
        let half = late.len() / 2;
        late[half..].sort();
        assert!(late[half + half / 2] < 80 * MS, "{:?}", late[half + half / 2]);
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
                p.seen(start + coming.pop_front().unwrap());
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
                p.seen(start + at + MS);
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
