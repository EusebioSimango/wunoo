//! When it is the turn of what several devices play at the same time.
//!
//! Each part says when it is to be heard, by the clock of the device it comes from. Whoever plays
//! it knows how long its own loudspeaker takes. So the first part waits to the sample, and from then
//! on it only has to be a little faster or slower, as no two loudspeakers play equally fast.

use std::{collections::BTreeMap, time::Instant};

use super::queue::{Next, PART_MS};

/// How long one part lasts, in microseconds, like all times here.
pub(super) const PART: f64 = PART_MS * 1000.0;
/// So many samples are one part.
const SAMPLES: usize = 960;
const SAMPLE: f64 = PART / SAMPLES as f64;
/// Nobody hears that two are so far apart.
const CLOSE: f64 = 400.0;
/// To begin with.
const SHARP: f64 = 1000.0;
/// So much faster or slower for each that it is off, and at most.
const BENDS: f64 = 5e-7;
const MOST_BENT: f64 = 0.005;
/// What the loudspeaker says about itself is a little uneven. This is over how many parts.
const EVEN: f64 = 25.0;
/// Bending would take too long for so much, if it stays that way for so many parts.
const FAR: f64 = 30_000.0;
const STAYS: u32 = 8;
/// While a loudspeaker begins, what it says about itself jumps. It is believed once it was as good
/// as even for so many turns, or in any case after so many.
const JUMPS: f64 = 10_000.0;
const SETTLED: u32 = 8;
const PATIENCE: u32 = 75;
/// If nothing came for so many turns, it begins anew with what comes next.
const LOST: u32 = 5;
/// More never wait: four seconds.
const MOST: usize = 200;
/// One that is so far behind belongs to something new.
const NEW: u32 = 500;

/// What to play next.
pub(super) struct Turn {
    pub next: Next,
    pub data: Vec<u8>,
    pub speed: f64,
    /// Of silence.
    pub samples: usize,
}

impl Turn {
    fn silence(samples: usize) -> Self {
        Self { next: Next::Silence, data: vec![], speed: 1.0, samples }
    }
}

pub(super) struct Steps {
    /// When each is to be heard, and what it is. Nothing in one means that silence begins with it.
    wait: BTreeMap<u32, (f64, Vec<u8>)>,
    next: u32,
    /// When the last one was to be heard.
    due: f64,
    plays: bool,
    empty: u32,
    /// The loudspeaker may still jump. Then how many turns that has lasted, for how many of them it
    /// was even, and what it should say next.
    unsure: Option<(u32, u32, f64)>,
    /// How much too early it was lately, and how often in a row it was far off.
    off: f64,
    far: u32,
    /// How long before its time the latest one came, since somebody asked for that.
    spare: f64,
    pub came: Option<Instant>,
    played: u32,
    missing: u32,
    begun: u32,
}

const NONE: f64 = f64::INFINITY;

impl Steps {
    pub fn new() -> Self {
        Self { wait: BTreeMap::new(), next: 0, due: 0.0, plays: false, empty: 0, unsure: Some((0, 0, 0.0)), off: 0.0, far: 0, spare: NONE, came: None, played: 0, missing: 0, begun: 0 }
    }

    /// `now`: when it would be heard if it was played at once, if that is known by now.
    pub fn heard(&mut self, n: u32, at: f64, data: Vec<u8>, before: Vec<u8>, now: Option<f64>) {
        if n.saturating_add(NEW) < self.next {
            self.wait.clear();
            (self.next, self.plays) = (0, false);
        }
        let mut first = at;
        if n > 0 && !before.is_empty() && self.add(n - 1, at - PART, before) {
            first -= PART;
        }
        self.add(n, at, data);
        if let Some(now) = now {
            self.spare = self.spare.min(first - now);
        }
        self.came = Some(Instant::now());
    }

    fn add(&mut self, n: u32, at: f64, data: Vec<u8>) -> bool {
        if n < self.next || self.wait.contains_key(&n) {
            return false;
        }
        self.wait.insert(n, (at, data));
        while self.wait.len() > MOST {
            self.wait.pop_first();
        }
        true
    }

    /// `now`: when what is handed out now will be heard. `None` if nobody knows that yet.
    pub fn next(&mut self, now: Option<f64>) -> Turn {
        let Some(now) = now else { return Turn::silence(SAMPLES) };
        if !self.plays && let Some(wait) = self.begin(now) {
            if let Some((_, _, then)) = &mut self.unsure {
                *then = now + wait.samples as f64 * SAMPLE;
            }
            return wait;
        }
        let it = self.wait.remove(&self.next);
        self.due = it.as_ref().map_or(self.due + PART, |i| i.0);
        let early = self.due - now;
        self.off += (early - self.off) / EVEN;
        self.far = if early.abs() > FAR { self.far + 1 } else { 0 };
        if self.far > STAYS {
            // With what was heard until then.
            self.unsure = Some((0, 0, now + PART));
            return self.ends();
        }
        // Once it is off it goes all the way back.
        let speed = if self.off.abs() < CLOSE { 1.0 } else { 1.0 - (self.off * BENDS).clamp(-MOST_BENT, MOST_BENT) };
        let turn = |next, data| Turn { next, data, speed, samples: SAMPLES };
        self.next += 1;
        match it {
            Some((_, data)) if data.is_empty() => {
                self.plays = false;
                Turn::silence(SAMPLES)
            }
            Some((_, data)) => {
                self.empty = 0;
                self.played += 1;
                turn(Next::Sound, data)
            }
            None => {
                self.missing += 1;
                self.empty += 1;
                if self.empty >= LOST { self.ends() } else { turn(Next::Missing, vec![]) }
            }
        }
    }

    fn ends(&mut self) -> Turn {
        self.plays = false;
        Turn { next: Next::Ending, data: vec![], speed: 1.0, samples: SAMPLES }
    }

    /// Begins with the next one that is not too late. Until then, there is so much silence.
    fn begin(&mut self, now: f64) -> Option<Turn> {
        if let Some((turns, even, then)) = &mut self.unsure {
            *turns += 1;
            *even = if (now - *then).abs() < JUMPS { *even + 1 } else { 0 };
            if *even < SETTLED && *turns < PATIENCE {
                return Some(Turn::silence(SAMPLES));
            }
            self.unsure = None;
        }
        while let Some((&n, (at, data))) = self.wait.first_key_value() {
            let early = at - now;
            if data.is_empty() || early < -SHARP {
                self.wait.pop_first();
                self.next = n + 1;
                continue;
            }
            let samples = (early / SAMPLE).round();
            if samples >= 1.0 {
                return Some(Turn::silence(samples.min(SAMPLES as f64) as usize));
            }
            (self.next, self.plays, self.empty, self.off, self.far) = (n, true, 0, early, 0);
            self.begun += 1;
            return None;
        }
        Some(Turn::silence(SAMPLES))
    }

    /// How many milliseconds the latest one had left since this was asked last. Less than 0 if it
    /// came too late to be heard.
    pub fn spare(&mut self) -> Option<i32> {
        let s = std::mem::replace(&mut self.spare, NONE);
        (s != NONE).then_some((s / 1000.0) as i32)
    }

    pub fn about(&self) -> String {
        let off = if self.plays { format!("{:.1} ms off", self.off / 1000.0) } else { "silent".into() };
        format!("{off}; {} of {} missing, began {} times", self.missing, self.played + self.missing, self.begun)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::queue::dice;

    /// One loudspeaker, `ppm` faster than it should be, that says how long it takes, more or less.
    /// How far off each part was when it was heard, and when that was.
    fn run(seconds: f64, ppm: f64, takes: f64, mut arrives: impl FnMut(u32) -> Option<f64>, mut uneven: impl FnMut() -> f64) -> (Vec<(f64, f64)>, Steps) {
        const WAIT: f64 = 250_000.0;
        let at = |n: u32| f64::from(n) * PART + WAIT;
        let mut come: Vec<(f64, u32)> = (0..(seconds * 50.0) as u32).filter_map(|n| arrives(n).map(|d| (f64::from(n) * PART + d, n))).collect();
        come.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut come = come.into_iter().peekable();
        // `now`: the time at which the loudspeaker wants more, which is heard `takes` later.
        let (mut s, mut now, mut off) = (Steps::new(), 0.0, vec![]);
        while now < seconds * 1e6 {
            while let Some((t, n)) = come.next_if(|c| c.0 <= now) {
                s.heard(n, at(n), vec![1], vec![], Some(t + takes));
            }
            let t = s.next(Some(now + takes + uneven()));
            if t.next == Next::Sound {
                off.push((now, now + takes - at(s.next - 1)));
            }
            now += t.samples as f64 * SAMPLE / t.speed / (1.0 + ppm / 1e6);
        }
        (off, s)
    }

    fn most(off: &[(f64, f64)], from: f64) -> f64 {
        off.iter().filter(|o| o.0 > from).map(|o| o.1.abs()).fold(0.0, f64::max)
    }

    #[test]
    fn begins_on_the_sample_and_stays_there() {
        for (ppm, takes) in [(0.0, 20_000.0), (80.0, 60_000.0), (-80.0, 180_000.0)] {
            let (off, s) = run(60.0, ppm, takes, |_| Some(5000.0), || 0.0);
            assert!(off[0].1.abs() <= SAMPLE, "{}", off[0].1);
            assert!(most(&off, 0.0) < 600.0, "{ppm}: {}", most(&off, 0.0));
            assert_eq!((s.missing, s.begun), (0, 1));
        }
    }

    #[test]
    fn an_uneven_link_and_loudspeaker_do_not_matter() {
        let (mut a, mut b) = (dice(), dice());
        let (off, s) = run(60.0, 50.0, 40_000.0, |n| (n % 97 != 5).then(|| 3000.0 + 60_000.0 * a()), || 6000.0 * (b() - 0.5));
        assert!(most(&off, 5e6) < 1500.0, "{}", most(&off, 5e6));
        assert!(s.begun == 1 && (25..40).contains(&s.missing), "{}", s.about());
    }

    #[test]
    fn a_loudspeaker_that_takes_longer_from_now_on_is_made_up_for() {
        // Somebody has put on headphones after ten seconds.
        let (mut s, mut now, mut takes, mut off) = (Steps::new(), 0.0, 30_000.0, vec![]);
        let at = |n: u32| f64::from(n) * PART + 300_000.0;
        let mut n = 0;
        while now < 20e6 {
            while f64::from(n) * PART <= now {
                s.heard(n, at(n), vec![1], vec![], None);
                n += 1;
            }
            if now > 10e6 {
                takes = 190_000.0;
            }
            let t = s.next(Some(now + takes));
            if t.next == Next::Sound {
                off.push((now, now + takes - at(s.next - 1)));
            }
            now += t.samples as f64 * SAMPLE / t.speed;
        }
        assert_eq!(s.begun, 2);
        assert!(most(&off, 11e6) < 600.0);
        assert!(most(&off[..400], 0.0) < 600.0);
    }

    #[test]
    fn waits_until_the_loudspeaker_knows_itself() {
        // It says 60 ms before it knows, then what waits in it grows, and from then on it is 140.
        let says = |turn: u32| match turn { 0..=6 => 60_000.0, 7..=16 => f64::from(turn) * 8_000.0 + 12_000.0, _ => 140_000.0 };
        let (mut s, mut now, mut turn, mut off) = (Steps::new(), 0.0, 0, vec![]);
        for n in 0..200 {
            s.heard(n, f64::from(n) * PART + 200_000.0, vec![1], vec![], None);
        }
        while now < 3e6 {
            let takes = says(turn);
            let t = s.next(Some(now + takes));
            if t.next == Next::Sound {
                off.push((now, now + takes - s.due));
            }
            now += t.samples as f64 * SAMPLE / t.speed;
            turn += 1;
        }
        assert_eq!(s.begun, 1, "{}", s.about());
        assert!(off[0].0 < 600_000.0 && most(&off, 0.0) < 600.0, "{:?}", off[0]);
    }

    #[test]
    fn says_how_early_they_come() {
        let mut s = Steps::new();
        s.heard(5, 500_000.0, vec![1], vec![1], Some(420_000.0));
        s.heard(6, 520_000.0, vec![1], vec![1], Some(425_000.0));
        assert_eq!((s.spare(), s.spare()), (Some(60), None));
        s.heard(7, 540_000.0, vec![1], vec![], Some(560_000.0));
        assert_eq!(s.spare(), Some(-20));
    }

    #[test]
    fn after_a_silence_it_begins_on_time_again() {
        let mut s = Steps::new();
        s.heard(0, 100_000.0, vec![1], vec![], None);
        s.heard(1, 120_000.0, vec![], vec![], None);
        s.heard(90, 1_905_000.0, vec![1], vec![], None);
        assert_eq!(s.next(None).next, Next::Silence);
        // Until then it was even.
        s.unsure = None;
        assert_eq!(s.next(Some(100_000.0)).next, Next::Sound);
        assert_eq!(s.next(Some(120_000.0)).next, Next::Silence);
        let t = s.next(Some(1_900_000.0));
        assert_eq!((t.next, t.samples), (Next::Silence, 240));
        assert_eq!(s.next(Some(1_905_000.0)).next, Next::Sound);
    }
}
