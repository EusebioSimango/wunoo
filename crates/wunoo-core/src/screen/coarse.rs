//! How coarse pictures have to be, for encoders that only say later how large each one got.
//!
//! Those of phones are like that. They know things again that have moved since the picture
//! before, but only if it was by some forty lines, or half of that if nothing had moved until
//! then. Up to there, a page that is scrolled takes next to nothing, and beyond it as much as a
//! new one. So speed comes first: what is new is as coarse as it takes to be there before the
//! next one. Then things soon move by so little that they get small, and there is room to make
//! them sharp. If each picture took the time to look better, things would move too far in the
//! meantime, all of them would be new, and none would ever get small.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use super::pace::Pace;

/// From 0 to 51. Below this no difference is seen.
const FINE: i32 = 20;
/// The same for what is new each time: it is gone before anybody could look at it any closer. It
/// would only be work for all that it has to go through.
const PASSING: i32 = 27;
const COARSEST: i32 = 51;

/// How large a picture gets on which all is new, compared to 28: how often it doubles. As
/// measured.
const SIZES: [(f64, f64); 10] = [
    (18.0, 1.25), (22.0, 0.7), (24.0, 0.465), (28.0, 0.0), (32.0, -0.49),
    (36.0, -0.99), (40.0, -1.55), (44.0, -2.08), (48.0, -2.8), (51.0, -3.25),
];
/// Bytes for each pixel of such a picture at 28, if it shows text and photos.
const USUAL: f64 = 0.105;
/// What one takes on which nothing is new.
const EMPTY: f64 = 300.0;
/// To make something better takes so much more than to make it as good from the beginning.
const TWICE: f64 = 1.3;

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// While something moves, each picture may take this long on the link.
const EACH: Duration = ms(18);
/// What is new waits here, and not on its way, until what is before it takes no longer than this:
/// as long as it takes to make it, and a little more, so that the link is never idle.
const NEW: Duration = ms(32);
/// What only moves waits on its way: here it would move too far.
const MOVED: Duration = ms(80);
/// What stands still, and has to be out of the way when something moves again.
const STILL: Duration = ms(15);
/// They are as evenly apart as they can be, so that things move evenly from one to the next.
const EVENLY: Duration = ms(12);
/// How long it may take to get better.
const BETTER: Duration = ms(60);
/// Nothing has moved for so long: whatever does then may be anything.
const PAUSE: Duration = ms(120);
/// Nothing gets better before that. In between the pictures of a film it would be gone at once.
const QUIET: Duration = ms(60);
/// Less than this share of a page is small, and less than that is a letter or a pointer.
const SMALL: f64 = 0.25;
const TINY: f64 = 0.005;
/// So many small ones in a row are no accident, and may get better by so much each time. If
/// nothing else is on its way, it may take a little longer.
const SURE: u32 = 2;
const STEP: i32 = 3;
const MEANWHILE: Duration = ms(32);
/// Ask again after this time, if it depends on something that is not known yet.
const SOON: Duration = ms(3);
/// One that has not been made by then never will be. Some encoders leave one out.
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

/// What an encoder is told next.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Turn {
    /// Milliseconds until there is room for it. Unless it is 0, all else may be different then.
    pub wait: u32,
    /// To say later how large it got.
    pub number: u32,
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
    moves: bool,
    /// Bytes.
    expected: f64,
}

pub struct Coarse {
    /// It can be told how coarse each picture has to be.
    exact: bool,
    /// Bytes that a picture takes at 28 if all of it is new.
    page: f64,
    /// What share of that the last one took on which something had moved.
    share: f64,
    /// How many in a row were small.
    small: u32,
    /// How coarse it is over there, and how much of it. The rest is fine.
    there: i32,
    part: f64,
    inside: VecDeque<Inside>,
    number: u32,
    last: Option<Instant>,
    /// Between the last two.
    apart: Duration,
    moved: Option<Instant>,
    /// For those that cannot be told: how often the same was made again, and changed nothing.
    again: u32,
    calm: u32,
}

impl Coarse {
    pub fn new(width: u32, height: u32, exact: bool) -> Self {
        Self {
            exact,
            page: f64::from(width * height) * USUAL,
            share: 1.0,
            small: 0,
            there: COARSEST,
            part: 1.0,
            inside: VecDeque::new(),
            number: 0,
            last: None,
            apart: Duration::MAX,
            moved: None,
            again: 0,
            calm: 0,
        }
    }

    /// The next one stands alone: nothing that is over there helps.
    pub fn whole(&mut self) {
        (self.there, self.part) = (COARSEST, 1.0);
        self.moved = None;
    }

    /// Bytes for a picture on which all is new.
    fn page(&self, coarse: i32) -> f64 {
        self.page * size(coarse).exp2()
    }

    /// How coarse it is over there when those have arrived that are being made.
    fn soon(&self) -> i32 {
        let made = self.inside.iter().map(|i| i.coarse).min().unwrap_or(COARSEST);
        if self.small > 0 { self.there.min(made) } else { self.there }
    }

    /// Bytes to make all of that so good.
    fn better(&self, coarse: i32) -> f64 {
        let there = self.soon();
        if coarse >= there { 0.0 } else { TWICE * self.part * (self.page(coarse) - self.page(there)) }
    }

    /// The next picture. `moves` if something on it is not as it was on the last one. `None` if
    /// there is no need for one.
    pub fn turn(&mut self, now: Instant, moves: bool, pace: &Pace) -> Option<Turn> {
        let since = |t: Option<Instant>| t.map_or(Duration::MAX, |t| now.saturating_duration_since(t));
        while self.inside.front().is_some_and(|i| now.saturating_duration_since(i.since) > LOST) {
            self.inside.pop_front();
        }
        let coming: Vec<f64> = self.inside.iter().map(|i| i.expected).collect();
        if moves && since(self.moved) > PAUSE {
            (self.share, self.small) = (1.0, 0);
        }
        let done = if self.exact { self.there <= FINE } else { self.again >= AGAIN || self.calm >= CALM };
        let wait = if !self.exact {
            match moves {
                false if done => return None,
                false => pace.wait(now).max(QUIET.saturating_sub(since(self.moved))).max(APART.saturating_sub(since(self.last))),
                true => pace.wait(now),
            }
        } else if moves {
            pace.wait_behind(now, &coming, if self.small > 0 { MOVED } else { NEW }).max(EVENLY.saturating_sub(since(self.last)))
        } else if !self.inside.is_empty() {
            SOON
        } else if done {
            return None;
        } else {
            let quiet = if self.share < TINY { Duration::ZERO } else { QUIET.saturating_sub(since(self.moved)) };
            pace.wait_behind(now, &coming, STILL).max(quiet)
        };
        let rate = pace.rate(now);
        let often = if self.exact { OFTEN } else { (OFTEN * (rate / PLENTY).sqrt()).clamp(FEW, OFTEN) };
        let mut turn = Turn { wait: 0, number: self.number, coarse: COARSEST, rate: rate as u32, often: often as f32 };
        if !wait.is_zero() {
            return Some(Turn { wait: wait.as_micros().div_ceil(1000) as u32, ..turn });
        }
        let room = pace.room(now);
        let apart = since(self.last);
        turn.coarse = if !moves {
            // At least a little better, or it would never end.
            self.first(room.of(BETTER), |c| self.better(c)).min(self.there - 1).max(FINE)
        } else if self.small >= SURE && apart <= (self.apart.saturating_mul(3) / 2).max(EVENLY * 2) {
            // It is known how much the next one takes, if it comes as soon as those before.
            let time = EACH.max(MEANWHILE.saturating_sub(pace.behind(now, &coming)));
            self.first(room.of(time), |c| 1.25 * (self.share * self.page(c) + self.better(c))).max(self.soon() - STEP)
        } else {
            // It may be that all is new. If not, it does no harm: what is there already stays as
            // good as it is.
            self.first(room.of(EACH), |c| self.page(c)).max(PASSING)
        };
        self.apart = apart;
        self.number = self.number.wrapping_add(1);
        let new = if moves { self.share * self.page(turn.coarse) } else { 0.0 };
        self.inside.push_back(Inside { since: now, number: turn.number, coarse: turn.coarse, moves, expected: EMPTY + new + self.better(turn.coarse) });
        self.last = Some(now);
        if moves {
            self.moved = Some(now);
            (self.again, self.calm) = (0, 0);
        } else {
            self.again += 1;
        }
        Some(turn)
    }

    /// The finest with which it takes no more than so many bytes.
    fn first(&self, bytes: usize, takes: impl Fn(i32) -> f64) -> i32 {
        (FINE..COARSEST).find(|c| EMPTY + takes(*c) <= bytes as f64).unwrap_or(COARSEST)
    }

    /// The picture with this number takes so many bytes. Those before it that are not known by
    /// now were left out.
    pub fn made(&mut self, number: u32, bytes: usize) {
        let Some(at) = self.inside.iter().position(|i| i.number == number) else { return };
        let i = self.inside.drain(..=at).next_back().unwrap();
        let bytes = bytes as f64;
        if !i.moves {
            self.calm = if bytes < self.page / 100.0 { self.calm + 1 } else { 0 };
            self.there = self.there.min(i.coarse);
            return;
        }
        let whole = self.page(i.coarse);
        if self.exact && bytes > whole {
            // There is more to be seen than usual.
            self.page *= (bytes / whole).sqrt();
        }
        self.share = ((bytes - EMPTY).max(0.0) / whole).min(1.0);
        self.small = if self.share < SMALL { self.small + 1 } else { 0 };
        // So much of it is new, and as coarse as that. The rest is as it was, or better.
        let lacks = |c: i32| (self.page(FINE) - self.page(c)).max(0.0);
        let old = self.part * (1.0 - self.share) * lacks(self.there.min(i.coarse));
        self.part = ((old + self.share * lacks(i.coarse)) / lacks(i.coarse).max(1.0)).min(1.0);
        self.there = i.coarse;
    }
}

/// See [`SIZES`].
fn size(coarse: i32) -> f64 {
    let c = f64::from(coarse).clamp(SIZES[0].0, SIZES[SIZES.len() - 1].0);
    let i = SIZES.iter().skip(1).position(|s| c <= s.0).unwrap_or(SIZES.len() - 2);
    let ((a, x), (b, y)) = (SIZES[i], SIZES[i + 1]);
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

    /// An encoder like the one that was measured: it knows what has moved by up to 18 lines, or
    /// up to 44 if it did more or less the same before.
    struct Chip {
        shows: Now,
        by: i32,
        there: i32,
        letter: i32,
    }

    impl Chip {
        fn make(&mut self, now: Now, coarse: i32) -> f64 {
            let page = |c: i32| PAGE * size(c).exp2();
            let (by, before) = (now.0 - self.shows.0, self.by);
            let typed = now.1 != self.shows.1;
            (self.shows, self.by) = (now, by);
            if by.abs() > 18 && (by.abs() > 44 || (by - before).abs() > 18) {
                (self.there, self.letter) = (coarse, coarse);
                return page(coarse);
            }
            let better = if coarse < self.there { TWICE * (page(coarse) - page(self.there)) } else { 0.0 };
            let edge = f64::from(by.abs()) / f64::from(LINES) * page(coarse);
            self.there = self.there.min(coarse);
            self.letter = if typed { coarse } else { self.letter.min(coarse) };
            100.0 + better + edge + if by != 0 { page(coarse) * 0.015 } else { 0.0 } + if typed { page(coarse) * 0.0008 } else { 0.0 }
        }

        fn worst(&self) -> i32 {
            self.there.max(self.letter)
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
        const TICK: Duration = Duration::from_micros(250);
        let start = Instant::now();
        let mut pace = Pace::new(start);
        let mut world = World::new(mbit, ms(3));
        let mut coarse = Coarse::new(720, 1600, true);
        let mut chip = Chip { shows: (-9999, 0), by: 0, there: COARSEST, letter: COARSEST };
        // What is being made: until when, its number, and what will be seen.
        let mut inside: VecDeque<(Duration, u32, Seen)> = VecDeque::new();
        let (mut seen, mut last, mut ask, mut n) = (vec![], None, Duration::ZERO, 0u32);
        // When each has been looked at.
        let mut looked: VecDeque<(Duration, Duration)> = VecDeque::new();
        let mut free = Duration::ZERO;
        for t in 0..to * 4000 {
            let now = TICK * t as u32;
            while world.coming.front().is_some_and(|c| c.0 <= now) {
                let (at, _, a) = world.coming.pop_front().unwrap();
                pace.got(start + at, Some(a));
            }
            while looked.front().is_some_and(|l| l.0 + world.far <= now) {
                let (at, took) = looked.pop_front().unwrap();
                pace.seen(start + at + world.far, Some(took));
            }
            while inside.front().is_some_and(|i| i.0 <= now) {
                let (_, number, mut s) = inside.pop_front().unwrap();
                n += 1;
                if n.is_multiple_of(leaves) {
                    continue;
                }
                coarse.made(number, s.bytes);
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
            if inside.len() >= 2 || now < ask {
                continue;
            }
            let Some(turn) = coarse.turn(start + now, moves, &pace) else { continue };
            if turn.wait > 0 {
                ask = now + ms(turn.wait.min(3).into());
                continue;
            }
            last = Some(shows);
            let bytes = chip.make(shows, turn.coarse) as usize;
            // Two at a time, one after the other.
            let done = (now + ms(22)).max(inside.back().map_or(Duration::ZERO, |i| i.0) + ms(11));
            inside.push_back((done, turn.number, Seen { taken: now, at: done, bytes, worst: chip.worst(), moves, shows }));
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
        for (mbit, often, longest, old) in [(1.0, 12.0, 120, 150), (2.0, 28.0, 90, 110), (5.0, 48.0, 90, 70), (10.0, 50.0, 90, 60), (40.0, 55.0, 70, 60)] {
            let seen = play(mbit, 8, u32::MAX, quick, flings);
            let (n, stop, age) = motion(&seen, 2.0);
            println!("{mbit} Mbit/s: {n:.0} a second, stops of {stop:?}, {age:?} old");
            assert!(n >= often, "{mbit} Mbit/s: {n:.0} a second");
            assert!(stop <= ms(longest), "{mbit} Mbit/s: nothing new for {stop:?}");
            assert!(age <= ms(old), "{mbit} Mbit/s: {age:?} old");
        }
    }

    #[test]
    fn what_stands_still_gets_fine_and_then_takes_nothing() {
        for (mbit, good, within) in [(1.0, 1100, 2800), (2.0, 500, 1400), (5.0, 150, 700), (40.0, 100, 200)] {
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

    /// Without a chip for video, large pictures take it longer than any link.
    #[test]
    fn slow_eyes_get_smaller_pictures_not_fewer() {
        for mbit in [5.0, 100.0] {
            let seen = play(mbit, 8, u32::MAX, slow, flings);
            let (n, stop, age) = motion(&seen, 2.0);
            println!("slow eyes, {mbit} Mbit/s: {n:.0} a second, stops of {stop:?}, {age:?} old");
            assert!(n > 40.0 && stop < ms(100) && age < ms(110), "{n:.0} a second, {stop:?}, {age:?}");
            let fine = seen.iter().find(|s| s.taken > ms(3200) && s.worst <= FINE).expect("it gets fine");
            assert!(fine.at < ms(4000), "{:?}", fine.at);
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
                assert!(of[0].at - typed <= ms(50), "{mbit} Mbit/s: {:?}", of[0].at - typed);
                let fine = of.iter().find(|s| s.worst <= FINE).expect("it gets fine");
                assert!(fine.at - typed <= ms(110), "{mbit} Mbit/s: {:?}", fine.at - typed);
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
    fn one_that_is_never_made_confuses_nothing() {
        let (n, stop, age) = motion(&play(5.0, 8, 9, quick, flings), 2.0);
        println!("one of nine left out: {n:.0} a second, stops of {stop:?}, {age:?} old");
        assert!(n > 40.0 && stop < ms(120), "{n:.0} a second, {stop:?}");
    }

    #[test]
    fn an_encoder_that_cannot_be_told_shares_out_what_fits() {
        let start = Instant::now();
        let pace = Pace::new(start);
        let mut c = Coarse::new(720, 1600, false);
        let t = c.turn(start, true, &pace).unwrap();
        assert!(t.wait == 0 && t.rate > 1_000_000 && t.often < 60.0, "{t:?}");
        c.made(t.number, 30_000);
        // It stands still: better a few times, until there is nothing to add.
        let (mut now, mut n) = (start, 0);
        while let Some(t) = c.turn(now, false, &pace) {
            now += ms(t.wait.max(1).into());
            if t.wait == 0 {
                n += 1;
                c.made(t.number, if n < 5 { 9000 } else { 80 });
            }
            assert!(n < 50);
        }
        assert_eq!(n, 4 + CALM);
        assert!(now - start >= QUIET);
    }

    #[test]
    fn sizes_and_how_coarse_belong_together() {
        assert!((10..52).all(|c| size(c) >= size(c + 1)));
        assert_eq!((size(28), size(51), size(60)), (0.0, -3.25, -3.25));
    }
}
