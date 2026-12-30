//! When it is the turn of what was heard elsewhere, however unevenly it gets here.

use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

pub(super) const PART_MS: f64 = 20.0;

/// The first part waits as long as they did lately, but not less, in milliseconds, and not more.
const BEGIN: (f64, f64) = (40.0, 120.0);
/// Of all parts of the last seconds, the one that came last should have been so early.
const SPARE: f64 = 8.0;
/// Nothing is done about less than that.
const CLOSE: f64 = 4.0;
/// So much faster or slower than it is for each millisecond that they wait too long or too short,
/// and at most. Nobody hears that.
const BENDS: f64 = 0.0004;
const MOST_BENT: f64 = 0.006;
/// If they wait so much too long, one is left out from time to time.
const FAR: f64 = 60.0;
const FAR_EVERY: Duration = Duration::from_millis(500);
/// If nothing came for so many turns, it begins anew with what comes next.
const LOST: u32 = 5;
/// More never wait.
const MOST: usize = 50;
/// One that is so far behind belongs to something new.
const NEW: u32 = 500;

/// What it is that comes next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Next {
    Silence,
    Sound,
    /// There is one, but it is not here.
    Missing,
    /// The same, and nothing is to be heard after it.
    Ending,
    /// It is only there to be decoded: the next one follows at once.
    LeftOut,
}

/// The parts that have come, and when it is their turn.
pub(super) struct Queue {
    /// When each came, and what it is. Nothing in one means that silence begins with it.
    wait: BTreeMap<u32, (Instant, Vec<u8>)>,
    /// Whose turn it is. The ones before it are over.
    next: u32,
    /// Something is to be heard now.
    plays: bool,
    /// When somebody wanted the next one last.
    asked: Instant,
    /// None came for so many turns.
    empty: u32,
    /// How long the one with the least time waited, in milliseconds, and less than 0 if it came
    /// too late: since then, and in each of the times before, all as long as `WHILE`.
    least: [f64; 8],
    since: Instant,
    /// How long they usually wait.
    usual: f64,
    /// The turns of the last ones that were missing.
    missed: VecDeque<(u32, Instant)>,
    left_out: Instant,
    /// When something came last, be it only that it is silent there.
    pub came: Option<Instant>,
    played: u32,
    missing: u32,
}

const NONE: f64 = f64::INFINITY;
/// Nobody has listened for so long: what has come meanwhile is old.
const BREAK: Duration = Duration::from_millis(300);
const WHILE: Duration = Duration::from_secs(2);

impl Queue {
    pub fn new(now: Instant) -> Self {
        Self {
            wait: BTreeMap::new(),
            next: 0,
            plays: false,
            asked: now,
            empty: 0,
            least: [NONE; 8],
            since: now,
            usual: BEGIN.0,
            missed: VecDeque::new(),
            left_out: now,
            came: None,
            played: 0,
            missing: 0,
        }
    }

    /// `before` is the one before it, if that is there, too.
    pub fn heard(&mut self, now: Instant, n: u32, data: Vec<u8>, before: Vec<u8>) {
        if !before.is_empty() && n > 0 {
            self.add(now, n - 1, before);
        }
        self.add(now, n, data);
        self.came = Some(now);
    }

    fn add(&mut self, now: Instant, n: u32, data: Vec<u8>) {
        if n.saturating_add(NEW) < self.next {
            *self = Self::new(now);
        }
        if n < self.next {
            // Its turn is over. If there had been more time, it would have been heard.
            if let Some(i) = self.missed.iter().position(|m| m.0 == n) {
                let (_, turn) = self.missed.remove(i).unwrap();
                self.least[0] = self.least[0].min(-ms(now - turn));
            }
            return;
        }
        self.wait.entry(n).or_insert((now, data));
        while self.wait.len() > MOST {
            self.wait.pop_first();
        }
    }

    pub fn next(&mut self, now: Instant) -> (Next, Vec<u8>) {
        if now - self.since >= WHILE {
            self.least.rotate_right(1);
            self.least[0] = NONE;
            self.since = now;
        }
        if now - std::mem::replace(&mut self.asked, now) > BREAK {
            (self.plays, self.usual) = (false, BEGIN.0);
        }
        if !self.plays && !self.begin(now) {
            return (Next::Silence, vec![]);
        }
        let Some((came, data)) = self.wait.remove(&self.next) else {
            self.played += 1;
            self.missing += 1;
            if let Some((&first, _)) = self.wait.first_key_value() {
                if first - self.next > LOST {
                    // It has begun anew.
                    self.plays = false;
                    return (Next::Ending, vec![]);
                }
                self.missed.push_back((self.next, now));
                self.missed.truncate(MOST);
                self.next += 1;
                return (Next::Missing, vec![]);
            }
            // It may still come: its turn is then, and that of all others is later, too.
            self.later(PART_MS);
            self.empty += 1;
            self.plays = self.empty < LOST;
            return (if self.plays { Next::Missing } else { Next::Ending }, vec![]);
        };
        self.empty = 0;
        self.next += 1;
        if data.is_empty() {
            self.plays = false;
            return (Next::Silence, vec![]);
        }
        self.played += 1;
        // What was done about their time until now.
        self.later((1.0 - self.speed()) * PART_MS);
        let waited = ms(now - came);
        self.least[0] = self.least[0].min(waited);
        self.usual += (waited - self.usual) / 50.0;
        if self.least() > SPARE + FAR && now - self.left_out > FAR_EVERY && self.wait.contains_key(&self.next) {
            self.left_out = now;
            self.later(-PART_MS);
            return (Next::LeftOut, data);
        }
        (Next::Sound, data)
    }

    /// Whether what has come is to be heard now, as it has waited long enough.
    fn begin(&mut self, now: Instant) -> bool {
        // Before it there is nothing but silence.
        while let Some((n, _)) = self.wait.first_key_value().filter(|(_, (_, data))| data.is_empty()) {
            self.next = n + 1;
            self.wait.pop_first();
        }
        let Some((&first, (came, _))) = self.wait.first_key_value() else { return false };
        let time = self.usual.clamp(BEGIN.0, BEGIN.1);
        // The next turn is not before another one is over.
        if ms(now - *came) + PART_MS / 2.0 < time {
            return false;
        }
        // After a break, many come at once. Only the last ones of them are not too old.
        let last = *self.wait.last_key_value().unwrap().0;
        self.next = first.max((last + 1).saturating_sub((time / PART_MS).round() as u32));
        self.wait = self.wait.split_off(&self.next);
        (self.plays, self.empty, self.least) = (true, 0, [NONE; 8]);
        self.missed.clear();
        true
    }

    /// From now on, each waits so much longer.
    fn later(&mut self, ms: f64) {
        self.least = self.least.map(|l| l + ms);
    }

    pub fn about(&self) -> String {
        format!("waits {:.0} ms, {:.0} at least; {} of {} missing", self.usual, self.least(), self.missing, self.played)
    }

    fn least(&self) -> f64 {
        self.least.into_iter().fold(NONE, f64::min)
    }

    /// How much faster than it is it should be played.
    pub fn speed(&self) -> f64 {
        let over = self.least() - SPARE;
        // Nobody knows yet whether they wait too long.
        if !self.plays || self.least[1] == NONE && over > 0.0 || over.abs() < CLOSE {
            return 1.0;
        }
        1.0 + (over * BENDS).clamp(-MOST_BENT, MOST_BENT)
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[cfg(test)]
/// Chance, for tests: the same numbers each time.
pub(super) fn dice() -> impl FnMut() -> f64 {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sound system may take a while until it wants more, as with Bluetooth in a call.
    #[test]
    fn what_came_while_nobody_listened_is_left_out() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut q = Queue::new(t0);
        let mut last = 0;
        for n in 0..200u32 {
            let now = u64::from(n) * 20;
            q.heard(at(now), n, vec![1, n as u8], vec![]);
            // It listens for a moment, and then not for two seconds.
            if !(400..2400).contains(&now) && matches!(q.next(at(now + 1)).0, Next::Sound) {
                last = n - (q.next - 1);
            }
            assert!(now < 2600 || last <= 5, "{last} parts behind at {now} ms");
        }
        assert!(q.usual < 100.0, "{}", q.about());
    }

    /// A tenth of a millisecond at a time, for so many seconds: `arrives` says for each part when
    /// it gets there after it was sent, in milliseconds, and `ppm` how much faster the clock of the
    /// loudspeaker is than the one of the microphone.
    struct Run {
        /// How long each part took from being sent to being played, and when that was.
        took: Vec<(f64, f64)>,
        missing: Vec<f64>,
        left_out: usize,
    }

    fn run(seconds: f64, ppm: f64, twice: bool, mut arrives: impl FnMut(u32) -> Option<f64>) -> Run {
        let t0 = Instant::now();
        let at = |ms: f64| t0 + Duration::from_secs_f64(ms / 1000.0);
        let mut p = Queue::new(t0);
        let mut come: Vec<(f64, u32, bool)> = vec![];
        let mut before_there;
        for n in 0..(seconds * 50.0) as u32 {
            if let Some(d) = arrives(n) {
                before_there = twice && n > 0;
                come.push((f64::from(n) * PART_MS + d, n, before_there));
            }
        }
        come.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut come = come.into_iter().peekable();
        let mut r = Run { took: vec![], missing: vec![], left_out: 0 };
        // It wants the next part when it has played the last one.
        let mut now = 0.0;
        while now < seconds * 1000.0 {
            while let Some((t, n, both)) = come.next_if(|c| c.0 <= now) {
                p.heard(at(t), n, vec![1, n as u8], if both { vec![1, (n - 1) as u8] } else { vec![] });
            }
            let (turn, _) = p.next(at(now));
            let speed = p.speed();
            match turn {
                Next::Sound => r.took.push((now, now - f64::from(p.next - 1) * PART_MS)),
                Next::Missing | Next::Ending => r.missing.push(now),
                Next::LeftOut => {
                    r.left_out += 1;
                    continue;
                }
                _ => {}
            }
            now += PART_MS / speed / (1.0 + ppm / 1e6);
        }
        r
    }

    fn mean(v: impl Iterator<Item = f64>) -> f64 {
        let v: Vec<f64> = v.collect();
        v.iter().sum::<f64>() / v.len() as f64
    }

    #[test]
    fn on_a_good_link_it_hardly_waits() {
        let mut d = dice();
        let r = run(60.0, 0.0, false, |_| Some(3.0 + 5.0 * d()));
        assert!(r.missing.is_empty(), "{:?}", r.missing);
        let late = mean(r.took.iter().filter(|t| t.0 > 20_000.0).map(|t| t.1));
        assert!(late < 40.0, "{late} ms");
    }

    #[test]
    fn it_waits_as_long_as_an_uneven_link_needs() {
        let mut d = dice();
        // Most take a few milliseconds, one of twenty up to 60.
        let r = run(120.0, 0.0, false, |_| Some(if d() < 0.05 { 60.0 * d() } else { 8.0 * d() }));
        let missing = r.missing.iter().filter(|t| **t > 10_000.0).count();
        assert!(missing < 12, "{missing} of 5500");
        let took = mean(r.took.iter().filter(|t| t.0 > 20_000.0).map(|t| t.1));
        assert!((30.0..100.0).contains(&took), "{took} ms");
    }

    #[test]
    fn clocks_never_run_alike() {
        for ppm in [-200.0, 200.0] {
            let mut d = dice();
            let r = run(900.0, ppm, false, |_| Some(3.0 + 5.0 * d()));
            assert!(r.missing.len() < 3, "{ppm}: {:?}", r.missing);
            let last = mean(r.took.iter().rev().take(500).map(|t| t.1));
            assert!((10.0..45.0).contains(&last), "{ppm}: {last} ms");
        }
    }

    #[test]
    fn what_got_lost_is_in_the_next_packet() {
        let (mut d, mut e) = (dice(), dice());
        let mut gone = vec![];
        let r = run(60.0, 0.0, true, |n| {
            let there = e() > 0.05;
            if !there {
                gone.push(n);
            }
            there.then(|| 3.0 + 5.0 * d())
        });
        let both = gone.windows(2).filter(|w| w[1] == w[0] + 1).count();
        // It takes a moment to notice that each packet may be needed for two.
        // Nobody knows whether one is lost or late, so two turns may go by for it.
        assert!(r.missing.iter().filter(|t| **t > 5000.0).count() <= 2 * both + 2, "{:?}, {both}", r.missing.len());
    }

    #[test]
    fn after_a_break_it_is_soon_as_quick_as_before() {
        let mut d = dice();
        // Nothing for 700 ms, then all of it at once.
        let r = run(30.0, 0.0, false, |n| {
            let t = f64::from(n) * PART_MS;
            Some(if (10_000.0..10_700.0).contains(&t) { 10_700.0 - t } else { 0.0 } + 3.0 + 5.0 * d())
        });
        let took = mean(r.took.iter().filter(|t| (11_000.0..12_000.0).contains(&t.0)).map(|t| t.1));
        assert!(took < 70.0, "{took} ms");
        assert!(r.missing.iter().all(|t| (9_900.0..11_000.0).contains(t)), "{:?}", r.missing);
    }

    #[test]
    fn what_waits_much_too_long_catches_up() {
        let mut d = dice();
        // For three seconds, some take a fifth of a second.
        let r = run(60.0, 0.0, false, |n| Some(if (500..650).contains(&n) && d() < 0.2 { 200.0 * d() } else { 5.0 * d() }));
        assert!(r.left_out > 0);
        let took = mean(r.took.iter().filter(|t| t.0 > 40_000.0).map(|t| t.1));
        assert!(took < 45.0, "{took} ms");
    }
}
