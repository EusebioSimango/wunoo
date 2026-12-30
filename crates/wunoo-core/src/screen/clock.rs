//! What time it is on another device, to about a thousandth of a second.
//!
//! No two clocks agree, and none runs quite as fast as another. So this device asks for the time
//! there again and again. An answer that came quickly says it well. One that took long may have
//! been held up on the way there or on the way back, and nobody knows which, so it counts little.

use std::{
    collections::VecDeque,
    sync::LazyLock,
    time::{Duration, Instant},
};

/// Of the time here. What was before it does not matter to anybody.
static BEGUN: LazyLock<Instant> = LazyLock::new(Instant::now);
/// So that no time is 0.
const FIRST: f64 = 1e6;

/// Not less than this is unknown about any answer, in microseconds.
const ROUGH: f64 = 300.0;
/// Clocks are rarely faster or slower than each other by more than this.
const DRIFT: f64 = 1e-4;
/// Older answers say nothing about now.
const OLD: f64 = 60e6;
const MOST: usize = 120;
/// Before so many answers nobody knows whether they came quickly.
const LEAST: usize = 4;
/// If it is so much further off than the answer took, that device has begun anew.
const ANEW: f64 = 2e5;

/// How often to ask: quickly at first, so that something is to be heard soon.
pub(super) fn asks_after(asked: u32) -> Duration {
    Duration::from_millis(if asked < 12 { 40 } else { 500 })
}

/// In microseconds, as this device counts them.
pub(crate) fn here(t: Instant) -> f64 {
    FIRST + t.saturating_duration_since(*BEGUN).as_secs_f64() * 1e6
}

struct Answer {
    at: f64,
    /// So much later it was there than here.
    ahead: f64,
    took: f64,
}

#[derive(Default)]
pub(super) struct Clock {
    all: VecDeque<Answer>,
    /// When, how much later it was there then, and by how much that grows.
    line: Option<(f64, f64, f64)>,
}

impl Clock {
    /// The one of this device.
    pub fn own() -> Self {
        Self { all: VecDeque::new(), line: Some((0.0, 0.0, 0.0)) }
    }

    /// It was `there` over there, sometime between those two times here.
    pub fn answered(&mut self, asked: f64, there: f64, now: f64) {
        let took = now - asked;
        if !(0.0..5e6).contains(&took) {
            return;
        }
        let (at, ahead) = (asked + took / 2.0, there - asked - took / 2.0);
        if self.there(at).is_some_and(|t| (t - there).abs() > took + ANEW) {
            self.all.clear();
        }
        self.all.push_back(Answer { at, ahead, took });
        while self.all.len() > MOST || self.all.front().is_some_and(|a| a.at < now - OLD) {
            self.all.pop_front();
        }
        self.line = (self.all.len() >= LEAST).then(|| self.fit());
    }

    fn fit(&self) -> (f64, f64, f64) {
        let quick = self.all.iter().map(|a| a.took).fold(f64::INFINITY, f64::min);
        let counts = |a: &Answer| (a.took - quick + ROUGH).powi(-2);
        let all: f64 = self.all.iter().map(counts).sum();
        let mean = |of: fn(&Answer) -> f64| {
            // Large numbers of which only the differences matter.
            let from = of(&self.all[0]);
            from + self.all.iter().map(|a| counts(a) * (of(a) - from)).sum::<f64>() / all
        };
        let (at, ahead) = (mean(|a| a.at), mean(|a| a.ahead));
        let (mut up, mut along) = (0.0, DRIFT.powi(-2));
        for a in &self.all {
            up += counts(a) * (a.at - at) * (a.ahead - ahead);
            along += counts(a) * (a.at - at).powi(2);
        }
        (at, ahead, up / along)
    }

    /// The time there when it is `at` here. `None` as long as that is not known.
    pub fn there(&self, at: f64) -> Option<f64> {
        self.line.map(|(t, ahead, grows)| at + ahead + (at - t) * grows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::queue::dice;

    /// The largest mistake after ten seconds, in microseconds.
    fn mistake(ppm: f64, mut way: impl FnMut() -> (f64, f64)) -> f64 {
        let there = |t: f64| 7e9 + t * (1.0 + ppm / 1e6);
        let (mut c, mut now, mut most) = (Clock::default(), 1e6, 0.0f64);
        for i in 0..200 {
            let (to, back) = way();
            c.answered(now, there(now + to), now + to + back);
            now += asks_after(i).as_secs_f64() * 1e6;
            if now > 11e6 {
                most = most.max((c.there(now).unwrap() - there(now)).abs());
            }
        }
        most
    }

    #[test]
    fn knows_the_time_there() {
        let mut d = dice();
        assert!(mistake(0.0, || (1500.0, 1500.0)) < 1.0);
        let good = mistake(40.0, || (1000.0 + 2000.0 * d(), 1000.0 + 2000.0 * d()));
        assert!(good < 700.0, "{good}");
    }

    #[test]
    fn an_answer_that_was_held_up_counts_little() {
        let mut d = dice();
        // The way back is busy: every other answer waits for up to 80 ms.
        let m = mistake(-60.0, || (2000.0 + 3000.0 * d(), if d() < 0.5 { 80_000.0 * d() } else { 2000.0 + 3000.0 * d() }));
        assert!(m < 2500.0, "{m}");
    }

    #[test]
    fn a_device_that_began_anew_has_another_time() {
        let mut c = Clock::default();
        for i in 0..20 {
            let now = 1e6 + f64::from(i) * 5e5;
            c.answered(now, now + 9e9, now + 2000.0);
        }
        for i in 20..24 {
            let now = 1e6 + f64::from(i) * 5e5;
            c.answered(now, now - 3e6 + 1000.0, now + 2000.0);
        }
        let now = 13e6;
        assert!((c.there(now).unwrap() - (now - 3e6)).abs() < 100.0);
    }
}
