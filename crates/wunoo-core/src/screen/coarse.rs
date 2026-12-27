//! How coarse pictures have to be, and how large, for encoders that only say later how much each
//! one took.
//!
//! Those of phones are like that. They know things again that have moved since the picture
//! before, but only if it was by some forty lines, or half of that if nothing had moved until
//! then. Up to there, a page that is scrolled takes next to nothing, and beyond it as much as a
//! new one. So speed comes first: what is new is as coarse as it takes to be there before the
//! next one. If each picture took the time to look better, things would move too far in the
//! meantime, all of them would be new, and none would ever get small.
//!
//! On a slow link not even the coarsest ones are there in time. Then they are half as wide and
//! half as high for as long as things move fast: each of them takes a third, and things move only
//! half as far on it, so that most of them are known again. [`super::sight`] tells how fast it is.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use super::{pace::{AHEAD as AHEAD_OF_RATE, Pace}, sight::Moved};

/// From 0 to 51. Below this no difference is seen.
const FINE: i32 = 20;
/// The same while something moves, and for what is new each time: it is gone before anybody could
/// look at it any closer. It would only be work for all that it has to go through.
const MOVING: i32 = 24;
const PASSING: i32 = 27;
const COARSEST: i32 = 51;
/// What a camera sees has grain in it that takes more than all the rest, and nobody misses it.
const GRAIN: i32 = 28;
/// Coarser than this, a picture shows less than one of half the size that takes as much.
const WHOLE: i32 = 46;
/// But only on a thin link: if a whole one on which all is new takes longer than this however
/// coarse it is, one of half the size shows as much and is there sooner. If not, whole ones are
/// sharper as soon as things are a little slower and known again.
const THIN: Duration = ms(26);
/// With this one can read again what is whole again, and does not wait longer for more.
const READABLE: i32 = 44;

/// How large a picture gets on which all is new, compared to a whole one at 28: how often it
/// doubles, for whole ones and for those of half the size. As measured.
const SIZES: [(f64, [f64; 2]); 10] = [
    (18.0, [1.25, -0.15]), (22.0, [0.7, -0.69]), (24.0, [0.465, -0.92]), (28.0, [0.0, -1.37]), (32.0, [-0.49, -1.91]),
    (36.0, [-0.99, -2.48]), (40.0, [-1.55, -3.11]), (44.0, [-2.08, -3.91]), (48.0, [-2.8, -4.96]), (51.0, [-3.25, -5.51]),
];
/// What share of that is left for what has only moved. It never lies exactly between the dots
/// where it did before.
const RESTS: [(f64, [f64; 2]); 5] =
    [(28.0, [0.13, 0.4]), (36.0, [0.07, 0.26]), (40.0, [0.05, 0.18]), (44.0, [0.035, 0.15]), (51.0, [0.03, 0.12])];
/// Bytes for each pixel of such a picture at 28, if it shows text and photos.
const USUAL: f64 = 0.105;
/// What one takes on which nothing is new.
const EMPTY: f64 = 300.0;
/// To make something better takes so much more than to make it as good from the beginning, for
/// all that is known at first.
const TWICE: f64 = 1.2;

/// So many lines further away things are known again, and so many if they moved about as far
/// before.
const NEAR: i32 = 18;
const FAR: i32 = 44;
const FARTHEST: i32 = 120;

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// While something moves, each picture may take as long on the link as is left of this by those
/// before it. So there is always something on its way, but never much.
const AHEAD: Duration = ms(46);
const LEAST: Duration = ms(8);
const EACH: Duration = ms(18);
const MEANWHILE: Duration = ms(32);
/// The first one of another size, on which all is new, may take this long if it would be very
/// coarse otherwise. For a whole one it depends on how fast things move, as nothing else is seen
/// until it is there: this is for half of what is known again.
const FIRST: Duration = ms(36);
const BACK: Duration = ms(50);
/// Slower than so many lines from one to the next, it is not worth waiting any longer for it.
const SLOW: f64 = 4.0;
/// What is new waits here, and not on its way, until what is before it takes no longer than this:
/// as long as it takes to make it, and a little more, so that the link is never idle.
const NEW: Duration = ms(32);
/// What only moves waits on its way: here it would move too far.
const MOVED: Duration = ms(80);
/// What stands still, and has to be out of the way when something moves again.
const STILL: Duration = ms(15);
/// They are as evenly apart as they can be, so that things move evenly from one to the next. In
/// fact they are a little further apart.
const EVENLY: Duration = ms(12);
const APART_IN_FACT: f64 = 0.016;
/// How long it may take to get better, and until one can read what is whole again.
const BETTER: Duration = ms(60);
const READ: Duration = ms(150);
/// Nothing gets better before that. In between the pictures of a film it would be gone at once,
/// and those may be further apart.
const QUIET: Duration = ms(60);
const FILM: Duration = ms(250);
/// Those are pictures on which nearly all is new, several of them in a row.
const FILMS: u32 = 3;
/// More than this share of a page is most of it. Less than that is small, and less than the last
/// one is a letter or a pointer.
const MOST: f64 = 0.5;
const SMALL: f64 = 0.25;
const TINY: f64 = 0.005;
/// They may get better by so much each time.
const STEP: i32 = 4;
/// To be told something else takes some encoders a third as long as a picture. So while something
/// moves, less than that is not worth it if it was told something this long ago.
const TOLD: Duration = ms(100);
/// Ask again after this time, if it depends on something that is not known yet.
const SOON: Duration = ms(3);
/// Some encoders leave one out. So if it takes this many times as long as usual, it never comes.
const LATE: u32 = 3;
const LOST: Duration = ms(250);

/// For encoders that share out themselves what they may use: pictures a second that do so. On a
/// thin link they are fewer, so that there is still something to be seen in them.
const OFTEN: f64 = 60.0;
const FEW: f64 = 12.0;
/// Bits per second with which they need not be fewer.
const PLENTY: f64 = 8e6;
/// What stands still is given to them so often at most, this far apart, and until they had
/// nothing to add for so many times.
const AGAIN: u32 = 40;
const APART: Duration = ms(30);
const CALM: u32 = 3;

/// What an encoder is told about the picture that it gets.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Turn {
    /// To say later how large it got.
    pub number: u32,
    /// It fills only the upper left quarter, half as wide and half as high as usual.
    pub half: bool,
    /// From 0 to 51, if it can be told that.
    pub coarse: i32,
    /// If it cannot: bits per second, and how many pictures share them.
    pub rate: u32,
    pub often: f32,
}

struct Inside {
    since: Instant,
    number: u32,
    coarse: i32,
    half: bool,
    /// Something is not as it was on the one before: by how many lines it moved, and what share
    /// of it is new to the encoder.
    moves: Option<(i32, f64)>,
    /// Bytes, and how many of them are only there to make it better.
    expected: f64,
    better: f64,
}

pub struct Coarse {
    /// It can be told how coarse each picture has to be.
    exact: bool,
    /// Whoever looks can do with halves.
    halves: bool,
    /// Nothing has to be finer than this.
    fine: i32,
    /// Bytes that a whole picture takes at 28 if all of it is new.
    page: f64,
    /// What share they take more than was expected of them, or less.
    extra: f64,
    /// To make something better takes so much more than to make it as good from the beginning.
    twice: f64,
    /// So far away this encoder knows things again.
    far: i32,
    /// Lines per second, and how far ahead of what is seen the next one may be.
    speed: f64,
    ahead: Duration,
    /// The last one had half the size.
    half: bool,
    /// By how many lines things had moved on it, and what share of it was new to the encoder.
    by: i32,
    new: f64,
    /// How many in a row were new.
    films: u32,
    /// How long it takes to make one.
    takes: Duration,
    /// What it was told last, and when.
    told: i32,
    changed: Option<Instant>,
    /// The same when something began to move the last time.
    began: i32,
    /// How coarse it is over there, and how much of it. The rest is fine.
    there: i32,
    part: f64,
    inside: VecDeque<Inside>,
    number: u32,
    last: Option<Instant>,
    moved: Option<Instant>,
    /// Between the last two on which something moved.
    apart: Duration,
    /// For those that cannot be told: how often the same was made again, and changed nothing.
    again: u32,
    calm: u32,
}

impl Coarse {
    /// `film`: a camera makes the pictures.
    pub fn new(width: u32, height: u32, exact: bool, halves: bool, film: bool) -> Self {
        Self {
            exact,
            halves,
            fine: if film { GRAIN } else { FINE },
            page: f64::from(width * height) * USUAL,
            extra: 0.0,
            twice: TWICE,
            far: FAR,
            speed: 0.0,
            ahead: NEW,
            half: false,
            by: 0,
            new: 1.0,
            films: 0,
            takes: LOST / LATE,
            told: COARSEST,
            changed: None,
            began: MOVING.max(if film { GRAIN } else { FINE }),
            there: COARSEST,
            part: 1.0,
            inside: VecDeque::new(),
            number: 0,
            last: None,
            moved: None,
            apart: Duration::MAX,
            again: 0,
            calm: 0,
        }
    }

    /// The next one stands alone: nothing that is over there helps.
    pub fn whole(&mut self) {
        (self.there, self.part) = (COARSEST, 1.0);
        (self.by, self.new) = (0, 1.0);
        self.moved = None;
    }

    /// Bytes for a picture on which all is new.
    fn page(&self, coarse: i32, half: bool) -> f64 {
        self.page * at(&SIZES, coarse, half).exp2()
    }

    /// How coarse it is over there when those have arrived that are being made.
    fn soon(&self) -> i32 {
        self.inside.iter().filter(|i| i.half == self.half).map(|i| i.coarse).fold(self.there, i32::min)
    }

    /// Bytes to make all of that so good.
    fn better(&self, coarse: i32) -> f64 {
        let there = self.soon();
        if coarse >= there { 0.0 } else { self.twice * self.part * (self.page(coarse, self.half) - self.page(there, self.half)) }
    }

    /// What share of the next one is new to the encoder.
    fn new_on(&self, m: &Moved, half: bool) -> f64 {
        let unit = if half { 2 } else { 1 };
        let before = if half == self.half { self.by } else { 0 };
        let known = m.by.abs() <= NEAR * unit || m.by.abs() <= self.far * unit && (m.by - before).abs() <= NEAR * unit;
        if known { m.new } else { 1.0 - m.still }
    }

    /// The share of a page that such a picture takes.
    fn share(&self, m: &Moved, coarse: i32) -> f64 {
        let new = self.new_on(m, self.half);
        let rest = if m.by == 0 { 0.0 } else { (1.0 - new) * at(&RESTS, coarse, self.half) };
        (new + rest + self.extra).clamp(new.max(0.002), 1.0)
    }

    /// How long to wait for the next picture. `moves` if something is not as it was on the last
    /// one. `None` if there is no need for one until then.
    pub fn wait(&mut self, now: Instant, moves: bool, pace: &Pace) -> Option<Duration> {
        let since = |t: Option<Instant>| t.map_or(Duration::MAX, |t| now.saturating_duration_since(t));
        while self.inside.front().is_some_and(|i| since(Some(i.since)) > self.takes * LATE) {
            self.inside.pop_front();
        }
        let coming: Vec<f64> = self.inside.iter().map(|i| i.expected).collect();
        let quiet = match self.new {
            n if n < TINY => Duration::ZERO,
            _ if self.films >= FILMS => QUIET.max(self.apart * 5 / 2),
            _ => QUIET,
        }
        .saturating_sub(since(self.moved));
        Some(match (moves, self.exact) {
            (true, true) => pace.wait_behind(now, self.last, &coming, self.ahead).max(EVENLY.saturating_sub(since(self.last))),
            (true, false) => pace.wait_behind(now, self.last, &coming, AHEAD_OF_RATE).max(EVENLY.saturating_sub(since(self.last))),
            (false, true) if !self.inside.is_empty() => SOON,
            (false, true) if self.there <= self.fine && !self.half => return None,
            (false, true) => pace.wait_behind(now, self.last, &coming, STILL).max(quiet),
            (false, false) if !self.half && (self.again >= AGAIN || self.calm >= CALM) => return None,
            (false, false) => pace.wait_behind(now, self.last, &coming, AHEAD_OF_RATE).max(quiet).max(APART.saturating_sub(since(self.last))),
        })
    }

    /// The next picture. `moved`: what is not as it was on the last one.
    pub fn turn(&mut self, now: Instant, moved: Option<Moved>, pace: &Pace) -> Turn {
        let since = |t: Option<Instant>| t.map_or(Duration::MAX, |t| now.saturating_duration_since(t));
        let coming: Vec<f64> = self.inside.iter().map(|i| i.expected).collect();
        let rate = pace.rate(now);
        let often = if self.exact { OFTEN } else { (OFTEN * (rate / PLENTY).sqrt()).clamp(FEW, OFTEN) };
        let (room, behind) = (pace.room(now), pace.behind(now, &coming));
        let each = AHEAD.saturating_sub(behind).clamp(LEAST, MEANWHILE);
        // With too little such an encoder has nothing to add, and what stands still would never get
        // any better.
        let rate = if self.exact || moved.is_some() { rate } else { pace.rate_at_rest(now, often) };
        let fits = if self.exact { room.of(each) } else { (rate / 8.0 / often) as usize };

        if let Some(m) = &moved {
            // Further than it can be told is fast in any case.
            let by = if m.new >= MOST { FARTHEST } else { m.by.abs() };
            let speed = f64::from(by) / since(self.last).as_secs_f64().max(EVENLY.as_secs_f64() / 2.0);
            self.speed = if since(self.moved) > FILM { speed } else { (self.speed + speed) / 2.0 };
        }
        // How far things move from this one to the next, and how long a whole one may take then.
        let by = self.speed * APART_IN_FACT;
        let back = BACK.mul_f64(f64::from(NEAR) / 2.0 / by.max(SLOW));
        let whole = |bytes: usize, new: f64| self.first(bytes, |c| new * self.page(c, false)) > WHOLE;
        // Those that share it out themselves need more room for that.
        let thin = |new| if self.exact { new * self.page(COARSEST, false) > room.of(THIN) as f64 } else { whole(fits, new) };
        let half = match &moved {
            None => false,
            Some(_) if !self.halves => false,
            // What follows a whole one has to be known again, or it was for nothing.
            Some(_) if self.half => thin(1.0) && (by > f64::from(NEAR) * 0.9 || whole(room.of(back), 1.0)),
            Some(m) => {
                let new = self.new_on(m, false);
                new >= MOST && thin(new)
            }
        };
        let other = half != self.half;
        if other {
            // All of it is new.
            (self.half, self.there, self.part, self.by) = (half, COARSEST, 1.0, 0);
        }
        let coarse = match &moved {
            _ if other => {
                let within = |time| self.first(room.of(time), |c| self.page(c, half));
                let (time, enough, more) = match &moved {
                    Some(_) if half => (EACH, READABLE, FIRST),
                    Some(_) => (EACH, READABLE, back),
                    None => (BETTER, READABLE, READ),
                };
                match within(time) {
                    c if c > enough => within(more).max(enough),
                    c => c.max(PASSING),
                }
            }
            // At least a little better, or it would never end.
            None => self.first(room.of(BETTER), |c| self.better(c)).min(self.there - 1).max(self.fine),
            Some(m) if self.new_on(m, half) >= MOST => self.first(fits, |c| self.share(m, c) * self.page(c, half)).max(PASSING),
            Some(m) => {
                let takes = |c| 1.25 * (self.share(m, c) * self.page(c, half) + self.better(c));
                self.first(fits, takes).max(self.soon() - STEP).max(MOVING)
            }
        };
        let better = if since(self.changed) < TOLD { STEP } else { 2 };
        let coarse = match moved {
            Some(_) if !other && coarse > self.told - better && coarse <= self.told + 1 => self.told,
            _ => coarse,
        };
        self.tell(now, coarse);
        if moved.is_some() && self.again > 0 {
            self.began = coarse;
        }
        let moves = moved.map(|m| if other { (0, 1.0) } else { (m.by, self.new_on(&m, half)) });
        let better = if other { 0.0 } else { self.better(coarse) };
        let share = match &moved {
            _ if other => 1.0,
            None => 0.0,
            Some(m) => self.share(m, coarse),
        };
        let expected = EMPTY + share * self.page(coarse, half) + better;
        self.number = self.number.wrapping_add(1);
        self.inside.push_back(Inside { since: now, number: self.number, coarse, half, moves: if other { Some((0, 1.0)) } else { moves }, expected, better });
        if other {
            self.there = coarse;
        }
        if let Some(m) = moved {
            self.apart = since(self.moved);
            self.new = moves.map_or(0.0, |m| m.1);
            // What is new waits here if there is much before it, but not what is only moved, nor
            // what follows a whole one that has just begun.
            self.ahead = if self.new < SMALL || other && !half { MOVED } else { NEW };
            self.films = if self.new >= MOST && self.apart <= FILM { self.films + 1 } else { 0 };
            self.by = if other { 0 } else { m.by };
            self.moved = Some(now);
            (self.again, self.calm) = (0, 0);
        } else {
            self.again += 1;
        }
        let time = |d: Duration| d.as_secs_f64().min(9.0) * 1e3;
        let (by, new) = moved.map_or((0, 0.0), |m| (m.by, m.new));
        tracing::debug!(
            "turn {} half={half} coarse={coarse} moves={} by={by} new={new:.2} fits={fits} expected={expected:.0} behind={:.1} since={:.1} rate={:.0} page={:.0} extra={:.2} twice={:.2} far={}",
            self.number, moved.is_some(), time(behind), time(since(self.last)), rate / 1e3, self.page, self.extra, self.twice, self.far,
        );
        self.last = Some(now);
        Turn { number: self.number, half, coarse, rate: rate as u32, often: often as f32 }
    }

    fn tell(&mut self, now: Instant, coarse: i32) {
        if coarse != self.told {
            (self.told, self.changed) = (coarse, Some(now));
        }
    }

    /// Nothing is left to be done until something moves. How coarse that will be, most likely:
    /// to be told it takes an encoder a while, and now nobody waits for it.
    pub fn ready(&mut self, now: Instant) -> i32 {
        self.tell(now, self.began);
        self.told
    }

    /// The finest with which it takes no more than so many bytes.
    fn first(&self, bytes: usize, takes: impl Fn(i32) -> f64) -> i32 {
        (self.fine..COARSEST).find(|c| EMPTY + takes(*c) <= bytes as f64).unwrap_or(COARSEST)
    }

    /// The picture with this number takes so many bytes. Those before it that are not known by
    /// now were left out.
    pub fn made(&mut self, now: Instant, number: u32, bytes: usize) {
        let Some(at) = self.inside.iter().position(|i| i.number == number) else { return };
        let i = self.inside.drain(..=at).next_back().unwrap();
        self.takes = (self.takes * 7 + now.saturating_duration_since(i.since).min(LOST)) / 8;
        let took = (bytes as f64 - EMPTY).max(0.0);
        tracing::debug!("made {number} bytes={bytes} in={:.1}", now.saturating_duration_since(i.since).as_secs_f64() * 1e3);
        let Some((by, new)) = i.moves else {
            self.calm = if took < self.page / 100.0 { self.calm + 1 } else { 0 };
            self.learn_twice(&i, took);
            if i.half == self.half {
                self.there = self.there.min(i.coarse);
            }
            return;
        };
        let page = self.page(i.coarse, i.half);
        if self.exact {
            if new >= 1.0 {
                // Now it is known what this page takes.
                self.page *= (took / page).clamp(0.25, 4.0).sqrt();
            } else if i.better > self.page / 50.0 {
                self.learn_twice(&i, took - (i.expected - EMPTY - i.better));
            } else if at == 0 {
                self.learn(i.half, by, new, (took - i.better) / page, i.coarse);
            }
        }
        if i.half != self.half {
            return;
        }
        // So much of it is new, and as coarse as that. The rest is as it was, or better.
        let lacks = |c: i32| (self.page(self.fine, i.half) - self.page(c, i.half)).max(0.0);
        let share = (took / page).min(1.0);
        let old = self.part * (1.0 - share) * lacks(self.there.min(i.coarse));
        self.part = ((old + share * lacks(i.coarse)) / lacks(i.coarse).max(1.0)).min(1.0);
        self.there = i.coarse;
    }

    /// So many bytes made one better, while some were expected to.
    fn learn_twice(&mut self, i: &Inside, took: f64) {
        if self.exact && i.better > self.page / 50.0 {
            let twice = (took / i.better * self.twice).clamp(0.3, 2.0);
            self.twice += (twice - self.twice) * if twice > self.twice { 0.6 } else { 0.3 };
        }
    }

    /// One took this share of a page. What of that nobody could know?
    fn learn(&mut self, half: bool, by: i32, new: f64, share: f64, coarse: i32) {
        let lines = by.abs() / if half { 2 } else { 1 };
        if by != 0 && new < MOST && share > new + 0.6 {
            // It was not known again.
            self.far = self.far.min(lines - 1).max(NEAR);
            return;
        }
        let rest = if by == 0 { 0.0 } else { (1.0 - new) * at(&RESTS, coarse, half) };
        let extra = (share - new - rest).clamp(-0.4, 1.0);
        // What takes more is believed at once.
        self.extra += (extra - self.extra) * if extra > self.extra { 0.6 } else { 0.2 };
        if new >= MOST && lines > self.far && share < 0.4 {
            self.far = lines.min(FARTHEST);
            self.extra = 0.0;
        }
    }
}

/// What lies between the lines of a table, for whole ones or for halves.
fn at(table: &[(f64, [f64; 2])], coarse: i32, half: bool) -> f64 {
    let (first, last) = (table[0], table[table.len() - 1]);
    let c = f64::from(coarse).clamp(first.0, last.0);
    let i = table.iter().skip(1).position(|s| c <= s.0).unwrap_or(table.len() - 2);
    let ((a, x), (b, y)) = (table[i], table[i + 1]);
    let (x, y) = (x[usize::from(half)], y[usize::from(half)]);
    x + (y - x) * (c - a) / (b - a)
}

#[cfg(test)]
mod tests {
    use super::super::pace::tests::World;
    use super::*;

    const LINES: i32 = 1600;
    const PAGE: f64 = 120_000.0;

    /// What is on the screen: which line is at the top, and how many letters somebody has typed.
    type Now = (i32, u32);

    /// What of it can be seen from far away.
    fn moved(before: Now, now: Now) -> Moved {
        let by = now.0 - before.0;
        let new = (f64::from(by.abs()) / f64::from(LINES) + if by == 0 { 0.0 } else { 0.03 }).min(1.0);
        Moved { by: if new < 1.0 { by } else { 0 }, new, still: if by == 0 { 1.0 } else { 0.04 } }
    }

    /// An encoder like the one that was measured: it knows what has moved by up to 18 lines, or
    /// up to 44 if it did more or less the same before.
    struct Chip {
        shows: Now,
        half: bool,
        by: i32,
        there: i32,
        letter: i32,
    }

    impl Chip {
        fn make(&mut self, now: Now, coarse: i32, half: bool) -> f64 {
            let page = |c: i32| PAGE * at(&SIZES, c, half).exp2();
            let lines = if half { 2 } else { 1 };
            let (by, before, same) = ((now.0 - self.shows.0) / lines, self.by, half == self.half);
            let (moved, typed) = (now.0 != self.shows.0, now.1 != self.shows.1);
            (self.shows, self.by, self.half) = (now, by, half);
            if !same || by.abs() > 18 && (by.abs() > 44 || (by - before).abs() > 18) {
                (self.there, self.letter) = (coarse, coarse);
                return page(coarse);
            }
            let better = if coarse < self.there { TWICE * (page(coarse) - page(self.there)) } else { 0.0 };
            let edge = f64::from(by.abs() * lines) / f64::from(LINES) * page(coarse);
            let rest = if moved { at(&RESTS, coarse, half) * page(coarse) } else { 0.0 };
            self.there = self.there.min(coarse);
            self.letter = if typed { coarse } else { self.letter.min(coarse) };
            100.0 + better + edge + rest + if typed { page(coarse) * 0.0008 } else { 0.0 }
        }

        fn worst(&self) -> i32 {
            // At its best, a half one is about as good as a whole one at this.
            self.there.max(self.letter).max(if self.half { WHOLE } else { 0 })
        }
    }

    #[derive(Debug, Clone, Copy)]
    struct Seen {
        taken: Duration,
        at: Duration,
        bytes: usize,
        /// How coarse the worst part of it is, and whether something was new on it.
        worst: i32,
        moves: bool,
        half: bool,
        shows: Now,
    }

    fn secs(t: Duration) -> f64 {
        t.as_secs_f64()
    }

    /// Somebody scrolls: each time 1900 lines in 1.3 seconds, and then nothing for 0.7.
    fn flings(t: Duration) -> Now {
        let (n, x) = ((secs(t) / 2.0) as i32, (secs(t) % 2.0 / 1.3).min(1.0));
        let y = 1900.0 * (1.0 - (1.0 - x).powi(3));
        (if n % 2 == 0 { y as i32 } else { 1900 - y as i32 }, 0)
    }

    /// A chip for video, and a processor that has much else to do. As measured.
    fn quick(_: usize) -> Duration {
        ms(5)
    }

    fn slow(bytes: usize) -> Duration {
        ms(9) + Duration::from_micros(bytes as u64 * 7 / 10)
    }

    /// Shows it for so many seconds on a link with so many Mbit/s to `eyes` that take so long for
    /// a picture. One in `leaves` is never made.
    fn play(mbit: f64, to: u64, leaves: u32, eyes: fn(usize) -> Duration, what: impl Fn(Duration) -> Now) -> Vec<Seen> {
        play_in(World::new(mbit, ms(3)), to, leaves, eyes, what)
    }

    fn play_in(world: World, to: u64, leaves: u32, eyes: fn(usize) -> Duration, what: impl Fn(Duration) -> Now) -> Vec<Seen> {
        play_with(Coarse::new(720, 1600, true, true, false), world, to, leaves, eyes, what)
    }

    fn play_with(mut coarse: Coarse, mut world: World, to: u64, leaves: u32, eyes: fn(usize) -> Duration, what: impl Fn(Duration) -> Now) -> Vec<Seen> {
        const TICK: Duration = Duration::from_micros(250);
        let start = Instant::now();
        let mut pace = Pace::new(start);
        let mut chip = Chip { shows: (-9999, 0), half: false, by: 0, there: COARSEST, letter: COARSEST };
        // What is being made: until when, its number, and what will be seen.
        let mut inside: VecDeque<(Duration, u32, Seen)> = VecDeque::new();
        let (mut seen, mut last, mut ask, mut n) = (vec![], None, Duration::ZERO, 0u32);
        // To be told how coarse the next one is takes long, and nothing else goes on until then.
        let (mut told, mut busy) = (0, Duration::ZERO);
        // When each has been looked at.
        let mut looked: VecDeque<(Duration, Duration)> = VecDeque::new();
        let mut free = Duration::ZERO;
        for t in 0..to * 4000 {
            let now = TICK * t as u32;
            pace.signs(start + now, world.heard(now));
            while world.coming.front().is_some_and(|c| c.0 <= now) {
                let (at, _, a) = world.coming.pop_front().unwrap();
                pace.got(start + at, Some(a));
            }
            while looked.front().is_some_and(|l| l.0 + world.far <= now) {
                let (at, took) = looked.pop_front().unwrap();
                pace.seen(start + at + world.far, Some(took));
            }
            while now >= busy && inside.front().is_some_and(|i| i.0 <= now) {
                let (_, number, mut s) = inside.pop_front().unwrap();
                n += 1;
                if n.is_multiple_of(leaves) {
                    continue;
                }
                coarse.made(start + now, number, s.bytes);
                pace.sent(start + now, s.bytes);
                let (last, arrival) = world.carry(now, s.bytes);
                world.coming.push_back((last + world.far, now, arrival));
                free = free.max(last) + eyes(s.bytes);
                looked.push_back((free, eyes(s.bytes)));
                s.at = free;
                seen.push(s);
            }
            // The display draws 120 times a second.
            let shows = what(Duration::from_secs_f64((secs(now) * 120.0).floor() / 120.0));
            let moves = last != Some(shows);
            if inside.len() >= 2 || now < ask.max(busy) {
                continue;
            }
            let Some(wait) = coarse.wait(start + now, moves, &pace) else {
                let ready = coarse.ready(start + now);
                if ready != told {
                    (told, busy) = (ready, now + ms(8));
                }
                continue;
            };
            if !wait.is_zero() {
                ask = now + wait.min(ms(3));
                continue;
            }
            let turn = coarse.turn(start + now, moves.then(|| last.map_or(Moved::ALL, |l| moved(l, shows))), &pace);
            last = Some(shows);
            let bytes = chip.make(shows, turn.coarse, turn.half) as usize;
            if turn.coarse != told {
                (told, busy) = (turn.coarse, now + ms(8));
            }
            // Two at a time, one after the other.
            let done = (now.max(busy) + ms(24)).max(inside.back().map_or(Duration::ZERO, |i| i.0) + ms(13));
            inside.push_back((done, turn.number, Seen { taken: now, at: done, bytes, worst: chip.worst(), moves, half: turn.half, shows }));
        }
        seen
    }

    /// Pictures a second while it moves, the longest time without a new one, and how old they are
    /// when they get there, but for one of ten.
    fn motion(seen: &[Seen], from: f64) -> (f64, Duration, Duration) {
        let v: Vec<_> = seen.iter().filter(|s| s.moves && secs(s.taken) > from).collect();
        let time = v.windows(2).map(|w| w[1].at - w[0].at).filter(|d| *d < ms(500));
        // At the end of it nothing may have moved for a while.
        let stops = v.windows(2).filter(|w| (w[1].shows.0 - w[0].shows.0).abs() > 5).map(|w| w[1].at - w[0].at);
        let longest = stops.filter(|d| *d < ms(500)).max().unwrap();
        let mut ages: Vec<_> = v.iter().map(|s| s.at - s.taken).collect();
        ages.sort();
        (v.len() as f64 / time.map(secs).sum::<f64>(), longest, ages[ages.len() * 9 / 10])
    }

    #[test]
    fn what_is_scrolled_does_not_stop() {
        for (mbit, often, longest, old) in [(1.0, 38.0, 90, 80), (2.0, 50.0, 90, 75), (5.0, 55.0, 90, 70), (10.0, 60.0, 90, 65), (40.0, 60.0, 70, 65)] {
            let seen = play(mbit, 8, u32::MAX, quick, flings);
            let (n, stop, age) = motion(&seen, 2.0);
            let halves = seen.iter().filter(|s| s.half).count() as f64 / seen.len() as f64;
            println!("{mbit} Mbit/s: {n:.0} a second, stops of {stop:?}, {age:?} old, {halves:.2} of them halves");
            assert!(if mbit < 5.0 { halves > 0.2 } else { halves < 0.1 }, "{mbit} Mbit/s: {halves:.2} of them halves");
            assert!(n >= often, "{mbit} Mbit/s: {n:.0} a second");
            assert!(stop <= ms(longest), "{mbit} Mbit/s: nothing new for {stop:?}");
            assert!(age <= ms(old), "{mbit} Mbit/s: {age:?} old");
        }
    }

    #[test]
    fn what_stands_still_gets_fine_and_then_takes_nothing() {
        for (mbit, good, within) in [(1.0, 1100, 3000), (2.0, 500, 1600), (5.0, 150, 700), (40.0, 100, 200)] {
            let seen = play(mbit, 6, u32::MAX, quick, |t| flings(t.min(ms(1300))));
            let end = seen.iter().rposition(|s| s.moves).unwrap();
            let first = |c: i32| *seen[end..].iter().find(|s| s.worst <= c).expect("it gets better");
            let (read, fine) = (first(36), first(FINE));
            println!("{mbit} Mbit/s: can be read {:.2} s after, fine {:.2} s after", secs(read.at) - 1.3, secs(fine.at) - 1.3);
            assert!(read.at <= ms(1300 + good), "{mbit} Mbit/s: {:?}", read.at);
            assert!(fine.at <= ms(1300 + within), "{mbit} Mbit/s: {:?}", fine.at);
            // One more to be sure, if the last one that moved could have been anything.
            let more = seen.iter().filter(|s| s.taken > fine.taken && !s.moves).count();
            assert!(more <= 1, "{mbit} Mbit/s: it goes on for nothing");
            // Something new never has to wait long for it.
            assert!(seen.iter().all(|s| s.moves || s.bytes as f64 <= (mbit * 1e6 / 8.0 * 0.11).max(30_000.0)), "{mbit} Mbit/s");
        }
    }

    /// How old what one sees is, on average, while it moves. That is more than when it came, as it
    /// gets older until the next one comes.
    fn age(seen: &[Seen], from: f64, moves: impl Fn(f64) -> bool) -> f64 {
        let times = (0..).map(|n| from + f64::from(n) * 1e-3).take_while(|t| *t < secs(seen[seen.len() - 1].at));
        let ages = times.filter(|t| moves(*t)).filter_map(|t| {
            let last = seen.partition_point(|s| secs(s.at) <= t);
            (last > 0).then(|| (t - secs(seen[last - 1].taken)) * 1e3)
        });
        let ages: Vec<_> = ages.collect();
        ages.iter().sum::<f64>() / ages.len() as f64
    }

    /// While a computer searches for other networks: there for 35 ms, and then away for 165.
    #[test]
    fn what_comes_after_a_nap_is_new() {
        for (mbit, old) in [(150.0, 175.0), (20.0, 270.0), (5.0, 260.0)] {
            let mut world = World::new(mbit, ms(3));
            world.sleeps = Box::new(|t| {
                let into = t.as_micros() as u64 % 200_000;
                (into < 165_000 && t > ms(2000)).then(|| t + Duration::from_micros(165_000 - into))
            });
            let seen = play_in(world, 10, u32::MAX, quick, flings);
            let age = age(&seen, 2.2, |t| (0.2..1.0).contains(&(t % 2.0)));
            println!("naps, {mbit} Mbit/s: what one sees is {age:.0} ms old");
            assert!(age < old, "{mbit} Mbit/s: {age:.0} ms old");
        }
    }

    /// Without a chip for video, large pictures take it longer than any link.
    #[test]
    fn slow_eyes_get_smaller_pictures_not_fewer() {
        for mbit in [5.0, 100.0] {
            let seen = play(mbit, 8, u32::MAX, slow, flings);
            let (n, stop, age) = motion(&seen, 2.0);
            println!("slow eyes, {mbit} Mbit/s: {n:.0} a second, stops of {stop:?}, {age:?} old");
            assert!(n > 40.0 && stop < ms(100) && age < ms(110), "{n:.0} a second, {stop:?}, {age:?}");
            let fine = seen.iter().find(|s| s.taken > ms(3200) && s.worst <= FINE).expect("it gets fine");
            assert!(fine.at < ms(4100), "{:?}", fine.at);
        }
    }

    #[test]
    fn a_letter_is_there_at_once_and_soon_fine() {
        for mbit in [1.0, 2.0, 10.0] {
            // One each 300 ms, on a page that has been there for a while.
            let seen = play(mbit, 8, u32::MAX, quick, |t| (0, (secs(t) - 5.0).max(0.0).div_euclid(0.3) as u32));
            for n in 1..8 {
                let typed = ms(5000 + 300 * u64::from(n));
                let of: Vec<_> = seen.iter().filter(|s| s.shows.1 == n).collect();
                assert!(of[0].at - typed <= ms(45), "{mbit} Mbit/s: {:?}", of[0].at - typed);
                let fine = of.iter().find(|s| s.worst <= FINE).expect("it gets fine");
                assert!(fine.at - typed <= ms(120), "{mbit} Mbit/s: {:?}", fine.at - typed);
                assert!(of.len() <= 2 && of.iter().map(|s| s.bytes).sum::<usize>() < 2500, "{mbit} Mbit/s: {of:?}");
            }
        }
    }

    #[test]
    fn nothing_is_made_better_between_the_pictures_of_a_film() {
        // Each is a new one, 30 a second.
        let seen = play(20.0, 4, u32::MAX, quick, |t| ((secs(t) * 30.0) as i32 * 700, 0));
        assert!(seen.iter().filter(|s| secs(s.taken) > 1.0).all(|s| s.moves));
        assert!(motion(&seen, 1.0).0 > 28.0);
    }

    #[test]
    fn a_camera_does_not_send_its_grain() {
        // Nothing moves, but a little of it is different each time.
        let last = |film| {
            let coarse = Coarse::new(720, 1600, true, true, film);
            let seen = play_with(coarse, World::new(60.0, ms(3)), 3, u32::MAX, quick, |t| (0, (secs(t) * 30.0) as u32));
            (seen.last().unwrap().worst, seen.iter().map(|s| s.bytes).sum::<usize>())
        };
        let ((screen, much), (camera, less)) = (last(false), last(true));
        println!("a screen: {screen}, {much} bytes; a camera: {camera}, {less}");
        assert!(screen <= MOVING && camera == GRAIN, "{screen}, {camera}");
        assert!(less * 3 < much * 2, "{less} of {much}");
    }

    #[test]
    fn one_that_is_never_made_confuses_nothing() {
        let seen = play(5.0, 8, 9, quick, flings);
        let (n, stop, age) = motion(&seen, 2.0);
        println!("one of nine left out: {n:.0} a second, stops of {stop:?}, {age:?} old");
        assert!(n > 48.0 && stop < ms(110), "{n:.0} a second, {stop:?}");
    }

    #[test]
    fn an_encoder_that_cannot_be_told_shares_out_what_fits() {
        let start = Instant::now();
        let pace = Pace::new(start);
        let mut c = Coarse::new(720, 1600, false, true, false);
        assert_eq!(c.wait(start, true, &pace), Some(Duration::ZERO));
        let t = c.turn(start, Some(Moved::ALL), &pace);
        assert!(t.half && t.rate > 1_000_000 && t.often < 60.0, "{t:?}");
        c.made(start, t.number, 9_000);
        // It stands still: better a few times, until there is nothing to add.
        let (mut now, mut n) = (start, 0);
        while let Some(wait) = c.wait(now, false, &pace) {
            now += wait.max(ms(1));
            if wait.is_zero() {
                n += 1;
                let t = c.turn(now, None, &pace);
                assert!(!t.half);
                c.made(now, t.number, if n < 5 { 9000 } else { 80 });
            }
            assert!(n < 50);
        }
        assert_eq!(n, 4 + CALM);
        assert!(now - start >= QUIET);
    }

    #[test]
    fn what_stands_still_gets_enough_for_slow_eyes_too() {
        // As measured on a phone without a chip for video that has much else to do.
        let slow = |bytes: usize| ms(70) + Duration::from_micros(bytes as u64 * 16);
        let (start, mut now) = (Instant::now(), Duration::ZERO);
        let (mut pace, mut world) = (Pace::new(start), World::new(60.0, ms(3)));
        for n in 0..24 {
            let bytes = 1000 + n * 1000;
            pace.sent(start + now, bytes);
            let (there, arrival) = world.carry(now, bytes);
            pace.got(start + there + world.far, Some(arrival));
            now = there + slow(bytes) + world.far;
            pace.seen(start + now, Some(slow(bytes)));
        }
        let mut c = Coarse::new(720, 1600, false, false, false);
        let few = Moved { by: 0, new: 0.02, still: 0.98 };
        let bytes = |t: Turn| t.rate as f32 / 8.0 / t.often;
        let moves = bytes(c.turn(start + now, Some(few), &pace));
        let rests = bytes(c.turn(start + now + ms(100), None, &pace));
        println!("bytes for each: {moves:.0} while something moves, {rests:.0} at rest");
        assert!(moves < 2000.0 && rests > 9000.0, "{moves}, {rests}");
    }

    #[test]
    fn sizes_and_how_coarse_belong_together() {
        for half in [false, true] {
            assert!((10..52).all(|c| at(&SIZES, c, half) >= at(&SIZES, c + 1, half) && at(&RESTS, c, half) >= at(&RESTS, c + 1, half)));
        }
        assert_eq!([28, 51, 60].map(|c| at(&SIZES, c, false)), [0.0, -3.25, -3.25]);
        assert!((at(&SIZES, 30, true) + 1.64).abs() < 1e-9);
    }
}
