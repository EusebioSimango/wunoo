//! How much may be on its way to another device at a time.
//!
//! The usual answers were made for cables. They take each packet that gets lost for a sign of a
//! full link, and slow down; and while nothing gets lost they send more and more, until every
//! buffer in between is full and all that follows is late. Radios lose packets for no such
//! reason, and a file on its way must not hold up what someone types or the picture of a screen.
//!
//! So this looks at how much really gets through, and keeps so much on its way that the link
//! never has to wait, and only little more.

use std::{
    any::Any,
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use quinn::congestion::{Controller, ControllerFactory};
use quinn_proto::RttEstimator;

use crate::proto::{Msg, encode};

/// As long as nothing is known about the link: a whole picture of a screen, or nearly.
const START: f64 = 64_000.0;
/// The same if nobody waits for it. A slow link has enough to do with that for a while, and what
/// comes after it would be late.
const GENTLE: f64 = 8_000.0;
/// So much more than the way takes, for the link always has something to do.
const QUEUE: Duration = Duration::from_millis(40);
/// Radios send many packets at once. What gets through in less time says little.
const LOOK: Duration = Duration::from_millis(25);
/// The most that got through within that time is what the link can do.
const LAST: Duration = Duration::from_secs(2);
/// How long the way takes can only be seen while hardly anything is on it. If that is never so,
/// it has to be made so, that often. Sooner if more seems to wait than should.
const AGAIN: Duration = Duration::from_secs(10);
const SOONER: Duration = Duration::from_secs(1);
/// So much does not have to wait for itself.
const LITTLE: Duration = Duration::from_millis(5);
/// What was known this long ago does not keep anything from trying more.
const OLD: Duration = Duration::from_secs(5);
/// If more than this gets lost, it is because there is no room for it.
const TOO_MUCH: f64 = 0.1;
/// No packet is larger than this.
const PACKET: u64 = 1500;

pub struct Flows;

impl ControllerFactory for Flows {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(Flow::new(now, mtu))
    }
}

/// As long as this is there, nobody waits for what is sent, such as a cover or a file.
pub struct Calm(Arc<AtomicU32>);

impl Calm {
    pub fn on(conn: &quinn::Connection) -> Option<Self> {
        conn.congestion_state().into_any().downcast::<Flow>().ok().map(|f| Self::of(&f))
    }

    fn of(f: &Flow) -> Self {
        f.calm.fetch_add(1, Relaxed);
        Self(f.calm.clone())
    }
}

impl Drop for Calm {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

/// For a link on which nothing moves. What got lost is only sent again once something that left
/// later has got there. If nothing leaves, it is tried again after a while, then after twice that
/// time, and so on: a link that was gone for four seconds would be of no use for eight.
#[derive(Clone)]
pub struct Nudge {
    on_way: Arc<AtomicU64>,
    room: Arc<AtomicU64>,
    newest: Arc<Mutex<Option<Instant>>>,
}

impl Nudge {
    pub fn on(conn: &quinn::Connection) -> Option<Self> {
        conn.congestion_state().into_any().downcast::<Flow>().ok().map(|f| f.nudge)
    }

    /// When that left which got there and left last. That an answer comes does not say that the link
    /// works both ways: it may be to something from long ago.
    pub fn newest(&self) -> Option<Instant> {
        *self.newest.lock()
    }

    /// Lets one more packet leave, however much is on its way already.
    pub fn give(&self, conn: &quinn::Connection) {
        self.room.store(self.on_way.load(Relaxed) + 2 * PACKET, Relaxed);
        if let Ok(b) = encode(&Msg::Beat) {
            let _ = conn.send_datagram(b.into());
        }
    }
}

/// What was sent at the same time.
#[derive(Clone)]
struct Sent {
    at: Instant,
    /// Bytes that were on their way before it, and those of it that have arrived.
    before: u64,
    there: u64,
}

#[derive(Clone)]
struct Flow {
    mtu: f64,
    window: f64,
    /// How many of `Calm` there are, and whether it has begun gently for them.
    calm: Arc<AtomicU32>,
    gently: bool,
    nudge: Nudge,
    on_way: u64,
    sent: VecDeque<Sent>,
    /// Bytes that got through until then.
    heard: VecDeque<(Instant, u64)>,
    through: u64,
    /// Bytes per second, the best ones that nothing better followed, and the best of them all.
    rates: VecDeque<(Instant, f64)>,
    rate: f64,
    /// When there was nothing more to send, and when there was always more.
    idle: Instant,
    busy: Option<Instant>,
    /// How long it took to hear of what was sent while hardly anything was on its way.
    ways: VecDeque<Duration>,
    way: Duration,
    way_at: Instant,
    /// While it makes sure that there is little on its way: since when.
    light: Option<Instant>,
    /// Seconds that something waits in front of the link. Less if there is no room for that.
    queue: f64,
    /// Since `from`: how much got through and was lost, whether someone on the way said that it
    /// is too much, and the least time that anything took.
    from: Instant,
    arrived: u64,
    lost: u64,
    marked: bool,
    least: Duration,
    /// Of what is heard at once: when the last of it was sent, and the least that it took if
    /// there was little on its way.
    newest: Option<Instant>,
    shortest: Option<Duration>,
    before: u64,
}

impl Flow {
    fn new(now: Instant, mtu: u16) -> Self {
        Self {
            mtu: mtu.into(),
            window: START,
            calm: Arc::default(),
            gently: false,
            nudge: Nudge { on_way: Arc::default(), room: Arc::default(), newest: Arc::default() },
            on_way: 0,
            sent: VecDeque::new(),
            heard: VecDeque::new(),
            through: 0,
            rates: VecDeque::new(),
            rate: 0.0,
            idle: now,
            busy: None,
            ways: VecDeque::new(),
            way: Duration::from_millis(100),
            way_at: now,
            light: None,
            queue: QUEUE.as_secs_f64(),
            from: now,
            arrived: 0,
            lost: 0,
            marked: false,
            least: Duration::MAX,
            newest: None,
            shortest: None,
            before: 0,
        }
    }

    fn known(&self, now: Instant) -> bool {
        self.busy.is_some_and(|t| t + OLD > now)
    }

    fn sent(&mut self, now: Instant, bytes: u64) {
        let calm = self.calm.load(Relaxed) > 0;
        if calm && !self.gently && !self.known(now) {
            self.window = self.window.min(GENTLE);
        }
        self.gently = calm;
        if self.sent.back().is_none_or(|s| s.at != now) {
            self.sent.push_back(Sent { at: now, before: self.on_way, there: 0 });
            if self.sent.len() > 8192 {
                self.sent.pop_front();
            }
        }
        self.on_way += bytes;
        self.nudge.on_way.store(self.on_way, Relaxed);
    }

    fn arrived(&mut self, now: Instant, sent: Instant, bytes: u64) {
        self.through += bytes;
        self.arrived += bytes;
        self.newest = self.newest.max(Some(sent));
        {
            let mut newest = self.nudge.newest.lock();
            *newest = newest.max(Some(sent));
        }
        let took = now.duration_since(sent);
        self.least = self.least.min(took);
        // So little that it did not have to wait for something else.
        let little = self.mtu.max(self.rate * LITTLE.as_secs_f64());
        let i = self.sent.partition_point(|s| s.at < sent);
        if let Some(s) = self.sent.get_mut(i).filter(|s| s.at == sent) {
            if (s.before + s.there) as f64 <= little {
                self.shortest = Some(self.shortest.map_or(took, |s| s.min(took)));
            }
            s.there += bytes;
        }
    }

    /// That was all that was heard at once. `on_way` is what is left, and `idle` whether there was
    /// nothing more to send.
    fn heard(&mut self, now: Instant, on_way: u64, idle: bool) {
        self.on_way = on_way;
        self.nudge.on_way.store(on_way, Relaxed);
        self.nudge.room.store(0, Relaxed);
        if idle {
            self.idle = now;
        }
        let Some(newest) = self.newest.take() else { return };
        while self.sent.front().is_some_and(|s| s.at + OLD < newest) {
            self.sent.pop_front();
        }
        if let Some(way) = self.shortest.take() {
            if self.light.is_some_and(|l| self.way_at < l) {
                self.ways.clear();
            }
            self.ways.push_back(way);
            if self.ways.len() > 16 {
                self.ways.pop_front();
            }
            let mut ways: Vec<_> = self.ways.iter().copied().collect();
            ways.sort();
            (self.way, self.way_at) = (ways[ways.len() / 2], now);
        }
        self.measure(now, newest);
        // Twice as much each time the way is over, for as long as nothing has to wait.
        if !idle && self.light.is_none() && !self.is_full(now.duration_since(newest)) {
            self.window += (self.through - self.before) as f64;
        }
        self.before = self.through;
        if now.duration_since(self.from) >= LOOK.max(self.way) {
            self.look(now);
            (self.from, self.arrived, self.lost, self.marked) = (now, 0, 0, false);
            self.least = Duration::MAX;
        }
    }

    /// Whether something waits in front of the link, or there is no room for that.
    fn is_full(&self, took: Duration) -> bool {
        took > self.way + QUEUE / 2 || self.queue < QUEUE.as_secs_f64()
    }

    /// How much got through since the last time that something was heard before this was sent. If
    /// the radio slept in between, then that is part of it.
    fn measure(&mut self, now: Instant, newest: Instant) {
        let waits = now.duration_since(newest) > self.way + QUEUE;
        // If all of it had to wait, the link had enough to do all the time.
        let since = if waits { now } else { newest };
        let i = self.heard.partition_point(|h| h.0 <= since.min(now - LOOK.max(self.way)));
        if let Some((from, through)) = i.checked_sub(1).map(|i| self.heard[i]) {
            let rate = (self.through - through) as f64 / now.duration_since(from).as_secs_f64();
            let busy = self.idle < from;
            if busy {
                self.busy = Some(now);
                while self.rates.front().is_some_and(|r| r.0 + LAST.max(self.way * 10) < now) {
                    self.rates.pop_front();
                }
            }
            // It can do no less than that, even if there was not always something to send.
            if busy || rate > self.rate {
                while self.rates.back().is_some_and(|r| r.1 <= rate) {
                    self.rates.pop_back();
                }
                self.rates.push_back((now, rate));
            }
            self.rate = self.rates.front().map_or(self.rate, |r| r.1);
        }
        self.heard.push_back((now, self.through));
        while self.heard.len() > 2 && self.heard[1].0 + OLD < now || self.heard.len() > 8192 {
            self.heard.pop_front();
        }
    }

    /// What follows from the time since `from`.
    fn look(&mut self, now: Instant) {
        let lost = self.lost as f64 / (self.lost + self.arrived).max(1) as f64;
        if self.marked || lost > TOO_MUCH && self.lost as f64 > 4.0 * self.mtu {
            self.queue *= (1.0 - lost).min(0.8);
        } else {
            self.queue = (self.queue * 1.02 + 0.0001).min(QUEUE.as_secs_f64());
        }

        let way = self.way.as_secs_f64();
        let known = self.known(now);
        let much = self.least > self.way + QUEUE * 5 / 2;
        match self.light {
            // Until that is over, or it takes too long.
            Some(since) if self.way_at < since && now < since + (self.way + QUEUE) * 2 => return,
            None if known && now > self.way_at + if much { SOONER.max(self.way * 10) } else { AGAIN } => {
                self.light = Some(now);
                self.window = (self.rate * LITTLE.as_secs_f64()).max(2.0 * self.mtu);
                return;
            }
            Some(_) => self.way_at = now,
            None => {}
        }
        self.light = None;
        let window = self.rate * (way + self.queue.max(way / 3.0));
        self.window = match known {
            true if self.is_full(self.least) => window.max(4.0 * self.mtu),
            true => window.max(self.window),
            false if self.gently => window.max(self.window),
            false => window.max(START),
        };
    }
}

impl Controller for Flow {
    fn on_sent(&mut self, now: Instant, bytes: u64, _: u64) {
        self.sent(now, bytes);
    }

    fn on_ack(&mut self, now: Instant, sent: Instant, bytes: u64, _: bool, _: &RttEstimator) {
        self.arrived(now, sent, bytes);
    }

    fn on_end_acks(&mut self, now: Instant, in_flight: u64, app_limited: bool, _: Option<u64>) {
        self.heard(now, in_flight, app_limited);
    }

    fn on_congestion_event(&mut self, _: Instant, _: Instant, _: bool, lost: u64) {
        self.lost += lost;
        self.marked |= lost == 0;
    }

    fn on_mtu_update(&mut self, mtu: u16) {
        self.mtu = mtu.into();
        self.window = self.window.max(4.0 * self.mtu);
    }

    fn window(&self) -> u64 {
        (self.window as u64).max(self.nudge.room.load(Relaxed))
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        START as u64
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const PACKET: u64 = 1200;

    struct Link {
        /// Bytes per second.
        carries: f64,
        /// In each direction.
        far: Duration,
        /// How many bytes may wait in front of it.
        waits: f64,
        /// One in so many packets.
        loses: Option<u64>,
        /// More time for something sent at a time.
        jitter: Box<dyn Fn(Duration) -> Duration>,
        /// Until when it sleeps, if it does at that time.
        sleeps: Box<dyn Fn(Duration) -> Option<Duration>>,
    }

    impl Link {
        fn new(mbit: f64, far: Duration) -> Self {
            Self {
                carries: mbit * 1e6 / 8.0,
                far,
                waits: f64::INFINITY,
                loses: None,
                jitter: Box::new(|_| Duration::ZERO),
                sleeps: Box::new(|_| None),
            }
        }
    }

    struct World {
        start: Instant,
        now: Duration,
        flow: Flow,
        link: Link,
        free: Duration,
        there: Duration,
        on_way: u64,
        n: u64,
        /// Packets on their way: number, when sent, when it is known that they are there. And
        /// those that got lost.
        packets: VecDeque<(u64, Duration, Duration)>,
        lost: VecDeque<u64>,
        idle: bool,
    }

    #[derive(Debug, Default)]
    struct Seen {
        mbit: f64,
        /// How long what is sent waits in front of the link.
        waits: Vec<Duration>,
        lost: f64,
    }

    impl Seen {
        fn wait(&self, part: f64) -> Duration {
            let mut w = self.waits.clone();
            w.sort();
            w[(w.len() as f64 * part) as usize]
        }
    }

    impl World {
        fn new(link: Link) -> Self {
            let start = Instant::now();
            Self {
                start,
                now: Duration::ZERO,
                flow: Flow::new(start, PACKET as u16),
                link,
                free: Duration::ZERO,
                there: Duration::ZERO,
                on_way: 0,
                n: 0,
                packets: VecDeque::new(),
                lost: VecDeque::new(),
                idle: false,
            }
        }

        fn send(&mut self) {
            let l = &self.link;
            self.n += 1;
            self.on_way += PACKET;
            self.flow.sent(self.start + self.now, PACKET);
            let waits = self.free.saturating_sub(self.now).as_secs_f64() * l.carries;
            let lost = waits > l.waits || l.loses.is_some_and(|n| self.n * 7919 % n == 0);
            if lost {
                self.lost.push_back(self.n);
                return;
            }
            self.free = self.free.max(self.now);
            while let Some(until) = (l.sleeps)(self.free) {
                self.free = until;
            }
            self.free += Duration::from_secs_f64(PACKET as f64 / l.carries);
            self.there = self.there.max(self.free + l.far * 2 + (l.jitter)(self.now));
            self.packets.push_back((self.n, self.now, self.there));
        }

        /// Sends for so many seconds as much as it may, or `each` bytes 60 times a second.
        fn run(&mut self, seconds: f64, each: Option<u64>) -> Seen {
            let (mut seen, mut through, mut lost, mut left) = (Seen::default(), 0, 0, 0u64);
            let end = self.now + Duration::from_secs_f64(seconds);
            let mut next = self.now;
            while self.now < end {
                self.now += MS / 10;
                let now = self.start + self.now;
                // Two at a time are told of, or one that waits for 25 ms.
                if self.packets.get(1).is_some_and(|p| p.2 <= self.now)
                    || self.packets.front().is_some_and(|p| p.2 + 25 * MS <= self.now)
                {
                    let mut last = 0;
                    while let Some(p) = self.packets.pop_front_if(|p| p.2 <= self.now) {
                        self.flow.arrived(now, self.start + p.1, PACKET);
                        (last, through, self.on_way) = (p.0, through + 1, self.on_way - PACKET);
                    }
                    self.flow.heard(now, self.on_way, self.idle);
                    while self.lost.pop_front_if(|n| *n + 3 <= last).is_some() {
                        self.on_way -= PACKET;
                        self.flow.lost += PACKET;
                        lost += 1;
                    }
                }
                if let Some(each) = each {
                    if self.now >= next {
                        (next, left) = (self.now + Duration::from_secs_f64(1.0 / 60.0), left + each);
                    }
                }
                self.idle = false;
                for _ in 0..10 {
                    if each.is_some() && left == 0 {
                        self.idle = true;
                    }
                    if self.idle || self.on_way >= self.flow.window as u64 {
                        break;
                    }
                    left = left.saturating_sub(PACKET);
                    self.send();
                }
                seen.waits.push(self.free.saturating_sub(self.now));
            }
            seen.mbit = through as f64 * PACKET as f64 * 8.0 / 1e6 / seconds;
            seen.lost = lost as f64 / (through + lost).max(1) as f64;
            seen
        }
    }

    #[test]
    fn any_link_is_used_and_nothing_waits_long() {
        for (mbit, far, used) in [
            (0.6, 40 * MS, 0.93),
            (2.0, 15 * MS, 0.95),
            (12.0, 3 * MS, 0.95),
            (50.0, 100 * MS, 0.9),
            (200.0, MS, 0.93),
            (600.0, MS / 2, 0.93),
        ] {
            let mut w = World::new(Link::new(mbit, far));
            let first = w.run(2.0, None);
            // It is twice as much each time that the way is over.
            let most = if far > 50 * MS { 0.45 } else { 0.7 };
            assert!(first.mbit > mbit * most, "{mbit}: {} in the beginning", first.mbit);
            let s = w.run(if mbit > 100.0 { 3.0 } else { 12.0 }, None);
            assert!(s.mbit > mbit * used, "{mbit}: {}", s.mbit);
            assert!(s.wait(0.9) < 95 * MS, "{mbit}: {:?}", s.wait(0.9));
        }
    }

    #[test]
    fn what_nobody_waits_for_begins_gently() {
        for (mbit, far, used) in [(0.3, 10 * MS, 0.8), (2.0, 15 * MS, 0.8), (200.0, MS, 0.7)] {
            let mut w = World::new(Link::new(mbit, far));
            // Something was said now and then, but nothing that filled the link.
            w.run(6.0, Some(100));
            let _calm = Calm::of(&w.flow);
            let s = w.run(2.0, None);
            assert!(s.mbit > mbit * used, "{mbit}: {}", s.mbit);
            assert!(s.wait(0.999) < 250 * MS, "{mbit}: {:?}", s.wait(0.999));
        }
    }

    #[test]
    fn what_gets_lost_costs_no_more_than_that() {
        for (mbit, far, each) in [(8.0, 20 * MS, 30), (2.0, 50 * MS, 20), (100.0, 2 * MS, 50)] {
            let mut w = World::new(Link { loses: Some(each), ..Link::new(mbit, far) });
            w.run(2.0, None);
            let s = w.run(8.0, None);
            assert!(s.mbit > mbit * 0.85, "{mbit}: {}", s.mbit);
        }
    }

    #[test]
    fn small_buffers_do_not_overflow_all_the_time() {
        // One for 5 ms, and the one that Linux gives to a program.
        for (mbit, far, waits) in [(100.0, 3 * MS, 60e3), (900.0, MS / 4, 200e3)] {
            let mut w = World::new(Link { waits, ..Link::new(mbit, far) });
            w.run(3.0, None);
            let s = w.run(5.0, None);
            assert!(s.mbit > mbit * 0.75, "{mbit}: {}", s.mbit);
            assert!(s.lost < 0.08, "{mbit}: {}", s.lost);
        }
    }

    #[test]
    fn radios_that_sleep_or_take_turns_are_used_too() {
        // Every third of a second it sleeps for 100 ms.
        let sleeps = Box::new(|t: Duration| {
            let into = t.as_micros() as u64 % 333_000;
            (into < 100_000).then(|| t + Duration::from_micros(100_000 - into))
        });
        let mut w = World::new(Link { sleeps, ..Link::new(40.0, 2 * MS) });
        w.run(3.0, None);
        let s = w.run(10.0, None);
        assert!(s.mbit > 40.0 * 0.7 * 0.9, "{}", s.mbit);
        // What waits is what came while it slept, and little more.
        assert!(s.wait(0.5) < 90 * MS, "{:?}", s.wait(0.5));

        // Others use it as well: mostly it takes 50 ms more, whatever is sent.
        let jitter = Box::new(|t: Duration| if t.as_millis() % 200 < 150 { 50 * MS } else { Duration::ZERO });
        let mut w = World::new(Link { jitter, ..Link::new(20.0, 3 * MS) });
        w.run(3.0, None);
        let s = w.run(20.0, None);
        assert!(s.mbit > 20.0 * 0.8, "{}", s.mbit);
    }

    #[test]
    fn a_link_that_changes_is_noticed() {
        let mut w = World::new(Link::new(50.0, 3 * MS));
        w.run(3.0, None);
        w.link.carries = 5e6 / 8.0;
        w.run(3.0, None);
        let s = w.run(3.0, None);
        assert!(s.wait(0.9) < 70 * MS, "{:?}", s.wait(0.9));
        assert!(s.mbit > 4.5, "{}", s.mbit);
        w.link.carries = 50e6 / 8.0;
        w.run(0.5, None);
        let s = w.run(1.0, None);
        assert!(s.mbit > 45.0, "{}", s.mbit);
        // Farther away than all that it knows.
        w.link.far = 80 * MS;
        w.run(15.0, None);
        let s = w.run(5.0, None);
        assert!(s.mbit > 40.0, "{}", s.mbit);
    }

    #[test]
    fn pictures_never_wait_for_the_window() {
        let mut w = World::new(Link { loses: Some(30), ..Link::new(20.0, 10 * MS) });
        // Small ones for long, with losses, do not make it smaller.
        w.run(10.0, Some(2400));
        assert!(w.flow.window >= START, "{}", w.flow.window);
        // Nor does a file, some time after it.
        w.link.carries = 0.5e6 / 8.0;
        w.run(5.0, None);
        assert!(w.flow.window < 10_000.0, "{}", w.flow.window);
        w.link.carries = 20e6 / 8.0;
        w.run(7.0, Some(2400));
        assert!(w.flow.window >= START, "{}", w.flow.window);
    }
}
