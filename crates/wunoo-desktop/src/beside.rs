//! What counts at the edge of the screen, on every kind of computer: when a push is meant, where the
//! pointer is on the device that lies there, and when it wants to come home. How the computer is asked
//! about its mouse is in `linux/reach.rs`, `linux/edges.rs`, `windows/reach.rs` and `mac/reach.rs`.

use std::{sync::Arc, time::Duration};

use serde::Serialize;
use wunoo_core::{Hand, MouseButton, screen::hand::{BACK, HOME}};

use crate::side::Side;

/// What it takes until a push is meant: so many milliseconds, for so many of them it has to be known
/// how fast it is, and so many millimetres of the screen.
const LONG: u32 = 160;
const SEEN: u32 = 130;
const FAR: f32 = 16.0;
/// Whoever goes so far beyond the edge wants nothing that is at it, even if it took no time at all.
const BEYOND: f32 = 200.0;
/// After so many milliseconds it is another push.
pub const RESTS: u32 = 150;
/// How fast it has to be all the while, as a part of the fastest it was. Below the other one, the
/// hand has slowed down.
const KEEPS: f32 = 0.6;
const SLOWS: f32 = 0.35;
/// Once it has been slow for so many milliseconds, a throw is over but for a few millimetres, and
/// what follows counts anew.
const ENDS: u32 = 100;
/// A mouse tells only whole dots. So it is evened out over about as many milliseconds, and counts
/// once about as many are known.
const EVEN: f32 = 24.0;
const ENOUGH: f32 = 0.6;
/// A desktop that has a lot to do tells several movements at once: all within so many milliseconds
/// are one.
const AT_ONCE: u32 = 4;
/// How far it has to be pushed over there before it comes back, in millimetres.
const HOMESICK: f32 = 3.0;
/// So far inside it arrives there: at the very edge one would not see it.
const INSIDE: f32 = 4.0;
/// The device is asked again after this, if it has not answered.
pub const PATIENCE: Duration = Duration::from_secs(2);
/// It has just come back, and whoever moves it is not done with that.
pub const ARRIVES: Duration = Duration::from_millis(350);
/// Dots per millimetre where a monitor does not know its size: 96 to an inch.
pub const USUAL: f32 = 3.78;

/// What the pointer does over there.
pub struct Visit {
    pub id: String,
    pub hand: Arc<Hand>,
    /// How wide and high that display is, in millimetres.
    pub size: (f32, f32),
    /// It is made for fingers.
    pub fingers: bool,
}

pub enum News {
    /// Somebody pushes the pointer over that side.
    Pushed(Side),
    /// It is here again.
    Back(String),
    /// The desktop has not seen that this key was let go, and takes it for held.
    Stuck(Option<&'static str>),
    /// Whether it may leave this screen.
    May(May),
}

/// With Wayland the desktop lets no program have mouse and keyboard, unless somebody allows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum May {
    Yes,
    /// The desktop wants to ask first, which it does with [`Reach::ask`].
    Asks,
    /// The question is on the screen.
    Asking,
    /// Somebody said no, or has ended it.
    No,
    /// This desktop has no way for it.
    Never,
}

pub enum Do {
    /// Where devices lie, and those of them that lead somewhere now.
    Sides(Vec<Side>, Vec<Side>),
    Ask,
    Go(Visit),
    Size(String, (f32, f32)),
    Back(String),
}

/// What a key does, as `Hand` wants it.
#[derive(Debug, Clone, PartialEq)]
pub enum Stroke {
    Text(String),
    /// By its number, and what is held down with it, see `Msg::ScreenKey`.
    Key(u32, u8),
    /// The key with the logo. It belongs to the desktop, wherever the pointer is.
    Logo,
}

/// A monitor, in dots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Room {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// How many of them there are to a millimetre.
    pub dots: f32,
}

/// A side of a monitor, or the part of it beyond which there is no other one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub side: Side,
    pub room: Room,
    pub from: i32,
    pub to: i32,
}

impl Edge {
    pub fn all(rooms: &[Room], side: Side) -> Vec<Self> {
        rooms.iter().flat_map(|r| {
            // Where the first dots beyond it would be.
            let (line, from, to) = match side {
                Side::Left => (r.x - 1, r.y, r.y + r.h),
                Side::Right => (r.x + r.w, r.y, r.y + r.h),
                Side::Above => (r.y - 1, r.x, r.x + r.w),
                Side::Below => (r.y + r.h, r.x, r.x + r.w),
            };
            let mut free = vec![(from, to)];
            for o in rooms {
                let (across, along) = if side.is_upright() { ((o.x, o.w), (o.y, o.h)) } else { ((o.y, o.h), (o.x, o.w)) };
                if !(across.0..across.0 + across.1).contains(&line) {
                    continue;
                }
                let taken = (along.0, along.0 + along.1);
                free = free.iter().flat_map(|f| [(f.0, f.1.min(taken.0)), (f.0.max(taken.1), f.1)]).filter(|f| f.1 > f.0).collect();
            }
            free.into_iter().map(move |(from, to)| Self { side, room: *r, from, to })
        }).collect()
    }

    /// Which part of the side is at that place, from 0 to 1.
    pub fn along(&self, x: i32, y: i32) -> f32 {
        let r = self.room;
        let part = if self.side.is_upright() { (y - r.y) as f32 / r.h as f32 } else { (x - r.x) as f32 / r.w as f32 };
        part.clamp(0.0, 1.0)
    }

    /// How many dots it would be beyond that edge, if it was in front of it.
    #[cfg_attr(target_os = "linux", allow(dead_code, reason = "a desktop there tells it itself"))]
    pub fn beyond(&self, from: (i32, i32), to: (i32, i32)) -> Option<i32> {
        let r = self.room;
        if !(r.x..r.x + r.w).contains(&from.0) || !(r.y..r.y + r.h).contains(&from.1) {
            return None;
        }
        let (by, along) = match self.side {
            Side::Left => (r.x - to.0, from.1),
            Side::Right => (to.0 - (r.x + r.w - 1), from.1),
            Side::Above => (r.y - to.1, from.0),
            Side::Below => (to.1 - (r.y + r.h - 1), from.0),
        };
        (by > 0 && (self.from..self.to).contains(&along)).then_some(by)
    }

    /// The very last dots there.
    pub fn end(&self, along: f32) -> (i32, i32) {
        let (r, (x, y)) = (self.room, self.at(along));
        match self.side {
            Side::Left => (r.x, y),
            Side::Right => (r.x + r.w - 1, y),
            Side::Above => (x, r.y),
            Side::Below => (x, r.y + r.h - 1),
        }
    }

    /// The place at the edge where the pointer comes back.
    pub fn at(&self, along: f32) -> (i32, i32) {
        let r = self.room;
        let on = |from: i32, size: i32| (from + (along * size as f32) as i32).clamp(self.from, self.to - 1);
        match self.side {
            Side::Left => (r.x + 2, on(r.y, r.h)),
            Side::Right => (r.x + r.w - 3, on(r.y, r.h)),
            Side::Above => (on(r.x, r.w), r.y + 2),
            Side::Below => (on(r.x, r.w), r.y + r.h - 3),
        }
    }
}

/// Somebody pushes against an edge.
///
/// Whoever wants something there throws the pointer at it, often much too far, and that can take
/// longer than a push. But then the hand slows down at the edge, where it wanted to go. Whoever wants
/// to go over keeps on, or pushes once more, and then it counts from there. So it does after a throw
/// that never comes to rest.
#[derive(Debug, Default)]
pub struct Push {
    lasts: bool,
    since: u32,
    last: Option<u32>,
    /// Since when it is known how fast it is, and how well: from 0 to 1.
    seen: Option<u32>,
    known: f32,
    few: Few,
    far: f32,
    /// In millimetres in a millisecond: how fast it is, was at most, and at least after that.
    pace: f32,
    best: f32,
    least: f32,
    /// Since when the hand is slow.
    slow: Option<u32>,
    gap: bool,
}

/// Movements that came at once.
#[derive(Debug, Default)]
struct Few {
    /// When the one before them came, and the first of them.
    since: u32,
    at: u32,
    over: f32,
    /// Something among them was not told.
    gap: bool,
}

impl Push {
    /// `time` in milliseconds, and how far it would have gone, in the millimetres of the screen.
    /// Whether it is meant.
    pub fn on(&mut self, time: u32, (over, along): (f32, f32)) -> bool {
        // Along the edge it is on its way to something else.
        let over = if over > along.abs() { over } else { 0.0 };
        let ends = self.slow.is_some_and(|t| time.wrapping_sub(t) >= ENDS);
        match self.last.replace(time) {
            Some(last) if self.lasts && !ends && time.wrapping_sub(last) <= RESTS => {
                if time.wrapping_sub(self.few.at) >= AT_ONCE {
                    if !self.few.gap {
                        self.goes_on(last);
                    }
                    self.few = Few { since: last, at: time, ..Few::default() };
                }
            }
            _ => self.begin(time, 0.0),
        }
        self.few.over += over;
        if std::mem::take(&mut self.gap) {
            self.few.gap = true;
        } else {
            self.far += over;
        }
        self.far >= BEYOND || self.part() >= 1.0 && self.best > 0.0 && self.pace >= KEEPS * self.best
    }

    fn begin(&mut self, time: u32, pace: f32) {
        let knows = pace > 0.0;
        // Nobody knows how long the first one took.
        let few = Few { since: time, at: time, over: 0.0, gap: true };
        let (seen, known) = (knows.then_some(time), if knows { 1.0 } else { 0.0 });
        *self = Self { lasts: true, since: time, last: self.last, seen, known, few, gap: self.gap, far: 0.0, pace, best: pace, least: pace, slow: None };
    }

    /// Those that came at once are complete. `till`: when the last of them came.
    fn goes_on(&mut self, till: u32) {
        self.seen.get_or_insert(self.few.since);
        let ms = till.wrapping_sub(self.few.since).max(1) as f32;
        let stays = (-ms / EVEN).exp();
        self.known = 1.0 - (1.0 - self.known) * stays;
        self.pace += (1.0 - stays) / self.known * (self.few.over / ms - self.pace);
        if self.known < ENOUGH {
            return;
        }
        if self.pace >= self.best {
            (self.best, self.least) = (self.pace, self.pace);
            return;
        }
        self.least = self.least.min(self.pace);
        if self.least < SLOWS * self.best {
            // It had slowed down, and is fast again.
            if self.pace > 1.6 * self.least + 0.015 {
                return self.begin(till, self.pace);
            }
            self.slow.get_or_insert(till);
        }
    }

    /// Something was not told before the next one.
    pub fn gap(&mut self) {
        self.gap = true;
    }

    pub fn lasts(&self) -> bool {
        self.lasts
    }

    /// Nothing has happened for a while.
    pub fn rests(&mut self) {
        self.lasts = false;
    }

    /// The hand has slowed down, a moment ago.
    pub fn slows(&self) -> bool {
        self.slow.is_some()
    }

    /// How much of what it takes is done.
    fn part(&self) -> f32 {
        let part = |since: u32, of: u32| self.last.unwrap_or(since).wrapping_sub(since) as f32 / of as f32;
        self.seen.map_or(0.0, |s| part(s, SEEN).min(part(self.since, LONG)).min(self.far / FAR).min(1.0))
    }

    /// How much of the mark is to be seen, as long as it is not certain that it is meant.
    pub fn shown(&self) -> f32 {
        let keeps = if self.best > 0.0 { self.pace / (KEEPS * self.best) } else { 0.0 };
        0.8 * self.part() * keeps.min(1.0)
    }
}

/// Where the pointer is on the other device, in millimetres from its upper left corner.
#[derive(Debug, Clone, PartialEq)]
struct There {
    /// Where that device lies.
    side: Side,
    size: (f32, f32),
    at: (f32, f32),
    /// How far it was pushed towards home.
    homesick: f32,
}

impl There {
    fn come(side: Side, along: f32, size: (f32, f32)) -> Self {
        let at = match side {
            Side::Left => (size.0 - INSIDE, along * size.1),
            Side::Right => (INSIDE, along * size.1),
            Side::Above => (along * size.0, size.1 - INSIDE),
            Side::Below => (along * size.0, INSIDE),
        };
        Self { side, size, at, homesick: 0.0 }
    }

    /// Moves it, and says whether it wants to go home. `held`: something is pulled there.
    fn go(&mut self, dx: f32, dy: f32, held: bool) -> bool {
        let to = (self.at.0 + dx, self.at.1 + dy);
        self.at = (to.0.clamp(0.0, self.size.0), to.1.clamp(0.0, self.size.1));
        let home = -self.side.over(dx, dy).0;
        let beyond = -self.side.over(to.0 - self.at.0, to.1 - self.at.1).0;
        if beyond > 0.0 && !held {
            self.homesick += beyond;
        } else if home < 0.0 {
            self.homesick = 0.0;
        }
        self.homesick > HOMESICK
    }

    /// In parts of the display, as `Hand` wants it.
    fn place(&self) -> (f32, f32) {
        (self.at.0 / self.size.0, self.at.1 / self.size.1)
    }

    /// Which part of the side it is next to.
    fn along(&self) -> f32 {
        if self.side.is_upright() { self.place().1 } else { self.place().0 }
    }

    /// The display was turned. It stays at the same part of it.
    fn turn(&mut self, size: (f32, f32)) {
        let (x, y) = self.place();
        self.size = size;
        self.at = (x * size.0, y * size.1);
    }
}

/// Mouse and keyboard on another device.
pub struct Trip {
    pub visit: Visit,
    there: There,
    pub edge: Edge,
    held: Vec<MouseButton>,
}

impl Trip {
    /// `along`: the part of the edge at which it goes over.
    pub fn start(visit: Visit, edge: Edge, along: f32) -> Self {
        let there = There::come(edge.side, along, visit.size);
        let (x, y) = there.place();
        visit.hand.go(x, y);
        Self { visit, there, edge, held: vec![] }
    }

    /// By so many dots of this screen. Whether it wants to come home.
    pub fn by(&mut self, dx: f32, dy: f32) -> bool {
        let dots = self.edge.room.dots;
        let home = self.there.go(dx / dots, dy / dots, !self.held.is_empty());
        if !home {
            let (x, y) = self.there.place();
            self.visit.hand.go(x, y);
        }
        home
    }

    /// `with`: the keys that are held, as `Msg::ScreenKey` says it.
    pub fn button(&mut self, b: MouseButton, down: bool, with: u8) {
        self.visit.hand.hold(with);
        self.held.retain(|h| *h != b);
        if down {
            self.held.push(b);
        }
        let (x, y) = self.there.place();
        self.visit.hand.touch(x, y, b, down);
    }

    /// One of those at the side of a mouse, which lead back and home on what is made for fingers.
    pub fn aside(&self, back: bool) {
        if self.visit.fingers {
            self.visit.hand.press(if back { BACK } else { HOME }, 0);
        }
    }

    /// Clicks of the wheel to the right and down.
    pub fn turn(&self, right: f32, down: f32, with: u8) {
        let (x, y) = self.there.place();
        // Ctrl makes something else of a wheel.
        self.visit.hand.hold(with);
        // More than 0 is up there, and down here.
        self.visit.hand.turn(x, y, -right, -down);
    }

    /// Whether it wants to come home.
    pub fn stroke(&self, s: Stroke) -> bool {
        match s {
            // Not every desktop takes it for itself, but it always leads home.
            Stroke::Logo => return true,
            Stroke::Text(t) => self.visit.hand.write(t),
            Stroke::Key(sym, with) => self.visit.hand.press(sym, with),
        }
        false
    }

    pub fn turned(&mut self, size: (f32, f32)) {
        self.there.turn(size);
    }

    /// Nothing is held there any more. Where the pointer comes back here.
    pub fn end(&self) -> (i32, i32) {
        self.visit.hand.let_go();
        self.edge.at(self.there.along())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Room = Room { x: 0, y: 0, w: 1920, h: 1080, dots: 5.0 };

    #[test]
    fn a_push_is_what_would_be_beyond_the_edge() {
        let r = Room { x: 0, y: 0, w: 1920, h: 1080, dots: 5.0 };
        let e = |s| Edge::all(&[r], s)[0];
        assert_eq!(e(Side::Right).beyond((1919, 500), (1930, 505)), Some(11));
        assert_eq!(e(Side::Right).beyond((1800, 500), (1919, 505)), None);
        assert_eq!(e(Side::Left).beyond((3, 500), (-9, 505)), Some(9));
        assert_eq!(e(Side::Above).beyond((3, 5), (3, -1)), Some(1));
        assert_eq!(e(Side::Below).beyond((3, 1079), (3, 1085)), Some(6));
        // It is on another monitor.
        assert_eq!(e(Side::Right).beyond((1925, 500), (1990, 505)), None);
    }

    /// What is left at the edge of a throw that takes so many milliseconds and would go so many
    /// millimetres further: when, and how far, every `each` milliseconds. Hands move so that
    /// nothing jerks.
    fn throw(to: f32, beyond: f32, ms: u32, each: u32) -> Vec<(u32, f32)> {
        let at = |t: u32| {
            let s = t as f32 / ms as f32;
            (to + beyond) * s.powi(3) * (10.0 - 15.0 * s + 6.0 * s * s)
        };
        (1..=ms / each).map(|i| (i * each, at(i * each).max(to) - at((i - 1) * each).max(to))).filter(|m| m.1 > 0.0).collect()
    }

    /// When it is meant, if it is, counted from the first one.
    fn meant(p: &mut Push, all: &[(u32, f32)]) -> Option<u32> {
        all.iter().find(|m| p.on(9000 + m.0, (m.1, 0.0))).map(|m| m.0 - all[0].0)
    }

    #[test]
    fn a_throw_at_the_edge_is_not_a_push() {
        for each in [1, 8, 16] {
            for ms in [250, 350, 450, 600] {
                for (to, beyond) in [(30.0, 3.0), (30.0, 12.0), (100.0, 10.0), (100.0, 40.0), (300.0, 30.0), (300.0, 120.0)] {
                    let all = throw(to, beyond, ms, each);
                    assert_eq!(meant(&mut Push::default(), &all), None, "{to} and {beyond} mm in {ms} ms, every {each}");
                }
                // Whoever aims much further wants to go over.
                assert!(meant(&mut Push::default(), &throw(100.0, 250.0, ms, each)).is_some(), "{ms} ms, every {each}");
            }
        }
        // It is on its way down along the edge.
        let mut p = Push::default();
        assert!(!(0..100).any(|i| p.on(9000 + i * 8, (0.5, 1.5))));
    }

    #[test]
    fn a_push_is_meant() {
        // With that much each time: slowly, as usual, and fast.
        for (mm, after) in [(0.24, 528), (0.8, 160), (2.4, 160)] {
            let all: Vec<_> = (0..70).map(|i| (i * 8, mm)).collect();
            assert_eq!(meant(&mut Push::default(), &all), Some(after), "{mm} mm");
        }
        // A throw, and then a push, with a rest between them and without one.
        for rest in [200, 500, 8] {
            let mut p = Push::default();
            let first = throw(100.0, 25.0, 400, 8);
            assert_eq!(meant(&mut p, &first), None);
            let end = first.last().unwrap().0;
            let more: Vec<_> = (0..60).map(|i| (end + rest + i * 8, 0.8)).collect();
            let after = meant(&mut p, &more).unwrap();
            assert!((160..=230).contains(&after), "{after} ms after a rest of {rest}");
        }
        // A throw that goes on as a push, and is slower then.
        for slow in [0.06, 0.1, 0.2] {
            let all: Vec<_> = (0..120).map(|i| (i * 8, 8.0 * (slow + (-(i as f32) * 8.0 / 60.0).exp()))).collect();
            let after = meant(&mut Push::default(), &all).unwrap_or(u32::MAX);
            assert!((250..=600).contains(&after), "{slow}: {after}");
        }
        // Two throws, one soon after the other.
        let mut p = Push::default();
        let first = throw(100.0, 25.0, 400, 8);
        let more: Vec<_> = first.iter().map(|m| (m.0 + 500, m.1)).collect();
        assert_eq!((meant(&mut p, &first), meant(&mut p, &more)), (None, None));
    }

    #[test]
    fn a_push_with_gaps() {
        // At first only every third movement is told, and the one before each of those is not.
        let some = |all: &[(u32, f32)]| {
            let (mut p, start) = (Push::default(), all[0].0);
            all.iter().enumerate().filter(|(i, m)| m.0 - start > 45 || i % 3 == 0).find(|(_, m)| {
                if m.0 - start <= 45 {
                    p.gap();
                }
                p.on(9000 + m.0, (m.1, 0.0))
            }).map(|(_, m)| m.0 - start)
        };
        assert_eq!(some(&throw(100.0, 40.0, 450, 8)), None);
        assert_eq!(some(&throw(300.0, 100.0, 600, 8)), None);
        let after = some(&(0..60).map(|i| (i * 8, 0.8)).collect::<Vec<_>>()).unwrap();
        assert!((160..=220).contains(&after), "{after}");
    }

    #[test]
    fn a_push_on_a_busy_desktop() {
        // For 40 of every 70 milliseconds it does something else, and then tells all at once.
        let some = |all: &[(u32, f32)]| {
            let mut p = Push::default();
            all.iter().enumerate().find(|(i, m)| {
                let told = if m.0 % 70 < 40 { m.0 - m.0 % 70 + 40 } else { m.0 };
                if *i == 0 {
                    p.gap();
                }
                p.on(9000 + told, (m.1, 0.0))
            }).map(|(_, m)| m.0 - all[0].0)
        };
        for off in 0..70 {
            let later = |all: Vec<(u32, f32)>| all.into_iter().map(|m| (m.0 + off, m.1)).collect::<Vec<_>>();
            for mm in [0.8, 2.4] {
                let after = some(&later((0..60).map(|i| (i * 8, mm)).collect())).unwrap_or(u32::MAX);
                assert!((120..=240).contains(&after), "{mm} mm, {off} ms later: after {after} ms");
            }
            for (to, beyond, ms) in [(100.0, 10.0, 350), (100.0, 40.0, 450), (300.0, 100.0, 600)] {
                assert_eq!(some(&later(throw(to, beyond, ms, 8))), None, "{to} and {beyond} mm in {ms} ms, {off} ms later");
            }
        }
    }

    #[test]
    fn it_goes_over_and_comes_back_at_the_same_height() {
        let edge = Edge::all(&[ONE], Side::Right)[0];
        let along = edge.along(1919, 540);
        assert_eq!(along, 0.5);
        let mut t = There::come(Side::Right, along, (70.0, 150.0));
        assert_eq!(t.at, (INSIDE, 75.0));
        assert!(!t.go(-INSIDE, 0.0, false));
        assert_eq!(t.place(), (0.0, 0.5));
        // A small movement back is none yet, and one to the right makes up for it.
        assert!(!t.go(-2.0, 0.0, false) && !t.go(1.0, 0.0, false) && !t.go(-3.0, 0.0, false));
        assert!(!t.go(35.0, -45.0, false));
        assert_eq!(t.place(), (0.5, 0.2));
        // Beyond the far side there is nothing.
        assert!(!t.go(500.0, 0.0, false));
        assert_eq!(t.place().0, 1.0);
        // As long as something is pulled it stays, as for the way back on phones.
        assert!(!t.go(-300.0, 0.0, true));
        assert!(t.go(-4.0, 0.0, false));
        assert_eq!(edge.at(t.along()), (1917, 216));
        // A phone below, turned meanwhile.
        let mut t = There::come(Side::Below, 0.25, (70.0, 150.0));
        assert!(!t.go(0.0, -INSIDE, false));
        assert_eq!(t.place(), (0.25, 0.0));
        t.turn((150.0, 70.0));
        assert_eq!(t.at, (37.5, 0.0));
        assert!(t.go(0.0, -3.5, false));
    }
}
