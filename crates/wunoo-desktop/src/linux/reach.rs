//! One pointer for all devices: pushed over an edge of this screen it goes on to the device that
//! lies there, and mouse and keyboard go with it.
//!
//! At the edge there is a barrier of X11, which costs nothing as long as nobody pushes. While the
//! pointer is away it rests unseen where it left, and what the mouse does is read as it comes.
//! With Wayland the desktop does all this itself, see `edges.rs`.

use std::{
    collections::HashMap,
    os::fd::AsRawFd,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use wunoo_core::{Hand, MouseButton, screen::hand::{BACK, HOME}};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        randr::{self, ConnectionExt as _},
        xfixes::{BarrierDirections, ConnectionExt as _},
        xinput::{self, BarrierFlags, ConnectionExt as _, DeviceClassData, Fp3232, ScrollType, ValuatorMode, XIEventMask},
        xproto::{ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, GrabMode, GrabStatus, InputFocus, KeyButMask, NotifyDetail, NotifyMode, Rectangle, WindowClass},
    },
    rust_connection::RustConnection,
};

use super::{edges, glow::Glow, keyboard::{Keyboard, Stroke}, portal};

/// Where a device lies, for whoever sits at this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

/// What it takes until a push is meant: so many milliseconds, for so many of them it has to be known
/// how fast it is, and so many millimetres of the screen.
const LONG: u32 = 160;
const SEEN: u32 = 130;
const FAR: f32 = 16.0;
/// Whoever goes so far beyond the edge wants nothing that is at it, even if it took no time at all.
const BEYOND: f32 = 200.0;
/// After so many milliseconds it is another push.
const RESTS: u32 = 150;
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
const PATIENCE: Duration = Duration::from_secs(2);
/// It has just come back, and whoever moves it is not done with that.
pub(super) const ARRIVES: Duration = Duration::from_millis(350);
/// Some desktops and windows want the keyboard back as the pointer leaves them. After this it is
/// somebody who wants something else.
const SETTLES: Duration = Duration::from_millis(300);
/// Dots per millimetre where a monitor does not know its size: 96 to an inch.
pub(super) const USUAL: f32 = 3.78;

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

pub(super) enum Do {
    /// Where devices lie, and those of them that lead somewhere now.
    Sides(Vec<Side>, Vec<Side>),
    Ask,
    Go(Visit),
    Size(String, (f32, f32)),
    Back(String),
}

/// Has a thread of its own.
pub struct Reach(Box<dyn Fn(Do) + Send + Sync>);

impl Reach {
    pub fn new(news: impl Fn(News) + Send + 'static) -> Result<Self> {
        if portal::is_needed() {
            return Ok(Self(Box::new(edges::watch(news)?)));
        }
        let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
        let root = conn.setup().roots[screen].root;
        conn.xfixes_query_version(5, 0)?.reply()?;
        let v = conn.xinput_xi_query_version(2, 3)?.reply()?;
        if (v.major_version, v.minor_version) < (2, 3) {
            bail!("this display does not tell when somebody pushes against its edge");
        }
        conn.randr_select_input(root, randr::NotifyMask::SCREEN_CHANGE)?;
        let hits = xinput::EventMask { deviceid: ALL_MASTERS, mask: vec![XIEventMask::BARRIER_HIT] };
        conn.xinput_xi_select_events(root, &[hits])?;
        // Where the pointer rests while it is away. One cannot see it there.
        let (dot, gc, unseen, win) = (conn.generate_id()?, conn.generate_id()?, conn.generate_id()?, conn.generate_id()?);
        conn.create_pixmap(1, dot, root, 1, 1)?;
        conn.create_gc(gc, dot, &CreateGCAux::new().foreground(0))?;
        conn.poly_fill_rectangle(dot, gc, &[Rectangle { x: 0, y: 0, width: 1, height: 1 }])?;
        conn.create_cursor(unseen, dot, dot, 0, 0, 0, 0, 0, 0, 0, 0)?;
        let all = EventMask::KEY_PRESS | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::FOCUS_CHANGE;
        let how = CreateWindowAux::new().override_redirect(1).event_mask(all).cursor(unseen);
        conn.create_window(0, win, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &how)?.check()?;
        let glow = Glow::new(&conn, screen).inspect_err(|e| tracing::debug!("{e:#}")).ok();
        let conn = Arc::new(conn);
        let (tx, rx) = mpsc::channel();
        let work = Work { conn: conn.clone(), root, win, unseen, news, glow, sides: vec![], barriers: HashMap::new(), push: Push::default(), pushed: None, away: None, keyboard: None, back: None };
        thread::Builder::new().name("reach".into()).spawn(move || work.run(&rx))?;
        Ok(Self(Box::new(move |what| {
            let _ = tx.send(what);
            // The thread waits for the display, so that has to wake it.
            let _ = conn.send_event(false, win, EventMask::NO_EVENT, ClientMessageEvent::new(32, win, NONE, [0; 5]));
            let _ = conn.flush();
        })))
    }

    /// `all`: where devices lie. `now`: those of them that are within reach.
    pub fn sides(&self, all: Vec<Side>, now: Vec<Side>) {
        (self.0)(Do::Sides(all, now));
    }

    /// Somebody sits here and wants the pointer to go over. So the desktop may ask, if it has to.
    pub fn ask(&self) {
        (self.0)(Do::Ask);
    }

    /// The device beyond the edge lets the pointer in.
    pub fn go(&self, visit: Visit) {
        (self.0)(Do::Go(visit));
    }

    /// Its display was turned.
    pub fn size(&self, id: String, size: (f32, f32)) {
        (self.0)(Do::Size(id, size));
    }

    /// It cannot stay there.
    pub fn back(&self, id: String) {
        (self.0)(Do::Back(id));
    }
}

/// What `held` says of the keys with the logo.
const LOGO: u8 = 8;

/// Every pointer, whatever moves it. x11rb has this number as something else.
const ALL_MASTERS: u16 = 1;

/// A monitor, in dots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Room {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// How many of them there are to a millimetre.
    pub dots: f32,
}

/// A side of a monitor, or the part of it beyond which there is no other one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Edge {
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

    /// As a barrier wants it: from where to where, and in which direction it can be crossed.
    fn line(&self) -> ([i32; 4], BarrierDirections) {
        let r = self.room;
        match self.side {
            Side::Left => ([r.x, self.from, r.x, self.to], BarrierDirections::POSITIVE_X),
            Side::Right => ([r.x + r.w, self.from, r.x + r.w, self.to], BarrierDirections::NEGATIVE_X),
            Side::Above => ([self.from, r.y, self.to, r.y], BarrierDirections::POSITIVE_Y),
            Side::Below => ([self.from, r.y + r.h, self.to, r.y + r.h], BarrierDirections::NEGATIVE_Y),
        }
    }

    /// Which part of the side is at that place, from 0 to 1.
    pub fn along(&self, x: i32, y: i32) -> f32 {
        let r = self.room;
        let part = if self.side.is_upright() { (y - r.y) as f32 / r.h as f32 } else { (x - r.x) as f32 / r.w as f32 };
        part.clamp(0.0, 1.0)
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

impl Side {
    const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Above, Self::Below];

    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
            Side::Above => "above",
            Side::Below => "below",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    pub fn opposite(self) -> Self {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Above => Side::Below,
            Side::Below => Side::Above,
        }
    }

    pub fn is_upright(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }

    /// Of a movement, how far it goes over this side, and how far along it.
    pub fn over(self, dx: f32, dy: f32) -> (f32, f32) {
        match self {
            Side::Left => (-dx, dy),
            Side::Right => (dx, dy),
            Side::Above => (-dy, dx),
            Side::Below => (dy, dx),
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
pub(super) struct Push {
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

    /// Nothing has happened for a while.
    fn rests(&mut self) {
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
pub(super) struct Trip {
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

struct Away {
    trip: Trip,
    /// Whoever had the keyboard before.
    focus: (InputFocus, u32),
    since: Instant,
    /// What each mouse or touchpad calls its movements.
    axes: HashMap<u16, Axes>,
}

/// The numbers of what a mouse tells: aside and down for the pointer, and the same for its wheel,
/// with how much is one click.
#[derive(Debug, Clone, Default)]
struct Axes {
    moves: bool,
    wheel: Vec<(u16, bool, f32)>,
}

struct Work<F> {
    conn: Arc<RustConnection>,
    root: u32,
    win: u32,
    unseen: u32,
    news: F,
    /// Shows where it goes over.
    glow: Option<Glow>,
    sides: Vec<Side>,
    barriers: HashMap<u32, Edge>,
    push: Push,
    /// The device there was asked, and since when.
    pushed: Option<(Edge, f32, Instant)>,
    away: Option<Away>,
    keyboard: Option<Keyboard>,
    /// When it came back last.
    back: Option<Instant>,
}

fn number(v: Fp3232) -> f32 {
    v.integral as f32 + v.frac as f32 / 4_294_967_296.0
}

impl<F: Fn(News)> Work<F> {
    fn run(mut self, rx: &mpsc::Receiver<Do>) {
        while let Ok(e) = self.next() {
            loop {
                match rx.try_recv() {
                    Ok(what) => {
                        if let Err(e) = self.act(what) {
                            tracing::warn!("the pointer cannot go over: {e:#}");
                            self.come_back(false);
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
            let done = match e {
                Some(e) => self.event(e),
                // Nobody pushes any more, or the device there does not answer.
                None => {
                    self.pushed = None;
                    self.glow(None);
                    Ok(())
                }
            };
            if let Err(e) = done {
                tracing::warn!("the pointer comes back: {e:#}");
                self.come_back(false);
            }
        }
    }

    /// Nothing, if there is something to do when nothing happens for a while.
    fn next(&self) -> Result<Option<Event>> {
        loop {
            if let Some(e) = self.conn.poll_for_event()? {
                return Ok(Some(e));
            }
            let patience = match self.pushed {
                Some((.., t)) => (PATIENCE.saturating_sub(t.elapsed())).as_millis() as i32,
                None if self.away.is_none() && self.push.lasts => RESTS as i32,
                None => -1,
            };
            let mut p = libc::pollfd { fd: self.conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut p, 1, patience) } == 0 {
                return Ok(None);
            }
        }
    }

    /// How much of the mark is to be seen, and where. Without it, everything else still works.
    fn glow(&mut self, at: Option<(Edge, f32, f32)>) {
        if at.is_none() && self.pushed.is_none() {
            self.push.rests();
        }
        let Some(g) = &mut self.glow else { return };
        let done = match at {
            Some((e, along, part)) => g.show(&self.conn, e.side, e.end(along), e.room.dots, part),
            None => g.hide(&self.conn),
        };
        if let Err(e) = done.and_then(|()| Ok(self.conn.flush()?)) {
            tracing::debug!("no mark at the edge: {e:#}");
            self.glow = None;
        }
    }

    fn act(&mut self, what: Do) -> Result<()> {
        match what {
            Do::Sides(_, now) => {
                self.sides = now;
                self.watch()
            }
            // Everybody has mouse and keyboard here.
            Do::Ask => Ok(()),
            Do::Go(v) => self.go(v),
            Do::Size(id, size) => {
                if let Some(a) = self.away.as_mut().filter(|a| a.trip.visit.id == id) {
                    a.trip.turned(size);
                }
                Ok(())
            }
            Do::Back(id) => {
                if self.away.as_ref().is_some_and(|a| a.trip.visit.id == id) {
                    self.come_back(false);
                }
                self.pushed = None;
                self.glow(None);
                Ok(())
            }
        }
    }

    /// Puts barriers at the sides that lead somewhere.
    fn watch(&mut self) -> Result<()> {
        for b in self.barriers.drain().map(|b| b.0) {
            self.conn.xfixes_delete_pointer_barrier(b)?;
        }
        let rooms: Vec<Room> = if self.sides.is_empty() { vec![] } else { rooms(&self.conn, self.root)? };
        for e in self.sides.iter().flat_map(|s| Edge::all(&rooms, *s)) {
            let id = self.conn.generate_id()?;
            let ([x1, y1, x2, y2], open) = e.line();
            let n = |v: i32| v.clamp(0, i32::from(u16::MAX)) as u16;
            self.conn.xfixes_create_pointer_barrier(id, self.root, n(x1), n(y1), n(x2), n(y2), open, &[])?;
            self.barriers.insert(id, e);
        }
        self.conn.flush()?;
        Ok(())
    }

    fn event(&mut self, e: Event) -> Result<()> {
        match e {
            Event::XinputBarrierHit(b) => self.hit(&b),
            Event::RandrScreenChangeNotify(_) => {
                self.come_back(false);
                return self.watch();
            }
            _ if self.away.is_none() => {}
            Event::XinputRawMotion(m) => self.moved(&m),
            Event::ButtonPress(b) => self.button(b.detail, b.state.into(), true),
            Event::ButtonRelease(b) => self.button(b.detail, b.state.into(), false),
            Event::KeyPress(k) => self.key(k.detail, k.state.into()),
            // Where no window has the keyboard, it goes to the one below the pointer, and that is
            // told here when this one gets it for itself.
            Event::FocusOut(f) if f.event == self.win && f.detail != NotifyDetail::POINTER => match f.mode {
                NotifyMode::UNGRAB => {}
                // The desktop takes a key for itself. If that is the one with the logo, somebody
                // wants something from this desktop, which shows nothing as long as the pointer is
                // held. Not so with the volume keys.
                NotifyMode::GRAB => {
                    if held(self.conn.query_pointer(self.root)?.reply()?.mask.into()) & LOGO != 0 {
                        self.come_back(false);
                    }
                }
                // Something else has the keyboard now, such as the lock screen or another window.
                _ => {
                    let early = self.away.as_ref().is_some_and(|a| a.since.elapsed() < SETTLES);
                    tracing::debug!(early, detail = ?f.detail, "something else has the keyboard");
                    if early {
                        self.conn.set_input_focus(InputFocus::POINTER_ROOT, self.win, CURRENT_TIME)?;
                        self.conn.flush()?;
                    } else {
                        self.come_back(true);
                    }
                }
            },
            _ => {}
        }
        Ok(())
    }

    fn hit(&mut self, b: &xinput::BarrierHitEvent) {
        let Some(e) = self.barriers.get(&b.barrier).copied() else { return };
        // Something is pulled, or a menu is open.
        let busy = u32::from(b.flags) & u32::from(BarrierFlags::DEVICE_IS_GRABBED) != 0;
        if busy || self.away.is_some() || self.back.is_some_and(|t| t.elapsed() < ARRIVES) {
            self.push = Push::default();
            return;
        }
        if self.pushed.is_some() {
            return;
        }
        let far = e.side.over(number(b.dx) / e.room.dots, number(b.dy) / e.room.dots);
        let meant = self.push.on(b.time, far);
        let along = e.along(b.root_x >> 16, b.root_y >> 16);
        self.glow(Some((e, along, if meant { 1.0 } else { self.push.shown() })));
        if meant {
            self.pushed = Some((e, along, Instant::now()));
            (self.news)(News::Pushed(e.side));
        }
    }

    fn go(&mut self, visit: Visit) -> Result<()> {
        let Some((edge, along, _)) = self.pushed.take() else {
            self.glow(None);
            // Whoever pushed has waited long enough, or was needed here.
            (self.news)(News::Back(visit.id));
            return Ok(());
        };
        if self.away.is_some() {
            self.come_back(false);
        }
        let c = &self.conn;
        let p = c.query_pointer(self.root)?.reply()?;
        let focus = c.get_input_focus()?.reply()?;
        c.configure_window(self.win, &ConfigureWindowAux::new().x(i32::from(p.root_x)).y(i32::from(p.root_y)))?;
        c.map_window(self.win)?;
        // From here on `come_back` has to undo it.
        self.away = Some(Away { trip: Trip::start(visit, edge, along), focus: (focus.revert_to, focus.focus), since: Instant::now(), axes: HashMap::new() });
        let g = c.grab_pointer(false, self.win, EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE, GrabMode::ASYNC, GrabMode::ASYNC, self.win, self.unseen, CURRENT_TIME)?.reply()?;
        if g.status != GrabStatus::SUCCESS {
            bail!("something else holds the pointer");
        }
        c.set_input_focus(InputFocus::POINTER_ROOT, self.win, CURRENT_TIME)?;
        self.listen(true)?;
        match &mut self.keyboard {
            Some(k) => k.look(&self.conn, self.root),
            none => *none = Keyboard::new(&self.conn, self.root).inspect_err(|e| tracing::warn!("no keyboard for other devices: {e:#}")).ok(),
        }
        self.conn.flush()?;
        tracing::debug!(side = ?edge.side, "the pointer goes over");
        Ok(())
    }

    /// Whether every movement of the mouse is told, wherever the pointer is.
    fn listen(&self, on: bool) -> Result<()> {
        let mask = if on { XIEventMask::BARRIER_HIT | XIEventMask::RAW_MOTION } else { XIEventMask::BARRIER_HIT };
        self.conn.xinput_xi_select_events(self.root, &[xinput::EventMask { deviceid: ALL_MASTERS, mask: vec![mask] }])?;
        Ok(())
    }

    /// `taken`: something else has the keyboard now, and keeps it.
    fn come_back(&mut self, taken: bool) {
        let Some(a) = self.away.take() else { return };
        tracing::debug!(taken, "the pointer is back");
        self.back = Some(Instant::now());
        self.glow(None);
        let (x, y) = a.trip.end();
        let c = &self.conn;
        // Whatever fails here, the rest is still to be done.
        let _ = self.listen(false);
        let _ = c.ungrab_pointer(CURRENT_TIME);
        let _ = c.warp_pointer(NONE, self.root, 0, 0, 0, 0, x as i16, y as i16);
        if !taken {
            // It may be gone by now. Then the desktop finds another one.
            let _ = c.set_input_focus(a.focus.0, a.focus.1, CURRENT_TIME);
        }
        let _ = c.unmap_window(self.win);
        let _ = c.flush();
        (self.news)(News::Back(a.trip.visit.id));
    }

    fn moved(&mut self, m: &xinput::RawMotionEvent) {
        let Some(a) = &mut self.away else { return };
        if !a.axes.contains_key(&m.sourceid) {
            let axes = axes(&self.conn, m.sourceid).inspect_err(|e| tracing::debug!("nobody knows that mouse: {e:#}")).unwrap_or_default();
            a.axes.insert(m.sourceid, axes);
        }
        let axes = &a.axes[&m.sourceid];
        let (mut by, mut turned) = ((0.0, 0.0), (0.0, 0.0));
        let told = m.valuator_mask.iter().enumerate().flat_map(|(i, w)| (0..32).filter(move |b| w & 1 << b != 0).map(move |b| (i * 32 + b) as u16));
        for (n, v) in told.zip(m.axisvalues.iter().map(|v| number(*v))) {
            match n {
                0 if axes.moves => by.0 = v,
                1 if axes.moves => by.1 = v,
                n => match axes.wheel.iter().find(|w| w.0 == n) {
                    Some((_, true, click)) => turned.0 += v / click,
                    Some((_, false, click)) => turned.1 += v / click,
                    None => {}
                },
            }
        }
        if by != (0.0, 0.0) && a.trip.by(by.0, by.1) {
            return self.come_back(false);
        }
        if turned != (0.0, 0.0) {
            // Nobody says here which keys are held.
            let with = self.conn.query_pointer(self.root).ok().and_then(|p| p.reply().ok()).map_or(0, |p| held(p.mask.into()));
            a.trip.turn(turned.0, turned.1, with);
        }
    }

    fn button(&mut self, n: u8, state: u16, down: bool) {
        let Some(a) = &mut self.away else { return };
        let b = match n {
            1 => MouseButton::Left,
            2 => MouseButton::Middle,
            3 => MouseButton::Right,
            // A wheel that also says how far it turned is heard in `moved`.
            4..=7 if down && a.axes.values().all(|a| a.wheel.is_empty()) => {
                let (right, down) = [(0.0, -1.0), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)][usize::from(n) - 4];
                return a.trip.turn(right, down, held(state));
            }
            8 | 9 if down => return a.trip.aside(n == 8),
            _ => return,
        };
        a.trip.button(b, down, held(state));
    }

    fn key(&mut self, code: u8, state: u16) {
        let (Some(a), Some(k)) = (&self.away, &mut self.keyboard) else { return };
        if k.press(code.into(), state).is_some_and(|s| a.trip.stroke(s)) {
            self.come_back(false);
        }
    }
}

/// The keys that are held, as `Msg::ScreenKey` says it, out of what X11 says.
pub fn held(state: u16) -> u8 {
    let on = |mask: KeyButMask| state & u16::from(mask) != 0;
    u8::from(on(KeyButMask::SHIFT)) | u8::from(on(KeyButMask::CONTROL)) << 1 | u8::from(on(KeyButMask::MOD1)) << 2 | u8::from(on(KeyButMask::MOD4)) << 3
}

/// How to push the pointer from wherever it is to one and the same place, and where that is, seen
/// from the upper left of all monitors. That is for desktops that take movements only.
pub fn known_place() -> Result<(Vec<(i32, i32)>, (i32, i32))> {
    let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
    let all = rooms(&conn, conn.setup().roots[screen].root)?;
    let (x, y) = (all.iter().map(|r| r.x).min().context("no monitor")?, all.iter().map(|r| r.y).min().unwrap_or(0));
    let (way, at) = into_corner(&all);
    Ok((way, (at.0 - x, at.1 - y)))
}

/// The lower right corner, as in others something may open once the pointer is pushed into them.
fn into_corner(rooms: &[Room]) -> (Vec<(i32, i32)>, (i32, i32)) {
    if let [r] = rooms {
        return (vec![(2 * r.w, 2 * r.h)], (r.x + r.w - 1, r.y + r.h - 1));
    }
    // Whoever goes too far at once stays on the same monitor.
    const STEP: i32 = 200;
    let far = |of: fn(&Room) -> (i32, i32)| (rooms.iter().map(|r| of(r).1).max().unwrap_or(0) - rooms.iter().map(|r| of(r).0).min().unwrap_or(0)) / STEP + 1;
    let (across, down) = (far(|r| (r.x, r.x + r.w)), far(|r| (r.y, r.y + r.h)));
    // First to the right, so that nothing opens in the upper left one.
    let legs = [(STEP, 0, across), (0, -STEP, down), (STEP, 0, across), (0, STEP, down), (STEP, 0, across), (0, STEP, down)];
    let way: Vec<_> = legs.iter().flat_map(|(x, y, n)| std::iter::repeat_n((*x, *y), *n as usize)).collect();
    let is_in = |r: &Room, (x, y): (i32, i32)| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y);
    let Some(first) = rooms.first() else { return (vec![], (0, 0)) };
    let mut at = (first.x + first.w / 2, first.y + first.h / 2);
    for (dx, dy) in &way {
        let to = (at.0 + dx, at.1 + dy);
        at = match rooms.iter().find(|r| is_in(r, at)) {
            Some(r) if !rooms.iter().any(|o| is_in(o, to)) => (to.0.clamp(r.x, r.x + r.w - 1), to.1.clamp(r.y, r.y + r.h - 1)),
            _ => to,
        };
    }
    (way, at)
}

/// All of this screen, in dots, and how large it is in millimetres. With Wayland, the server for
/// X11 programs knows it as well.
pub fn desk() -> Result<(super::screen::Area, (f32, f32))> {
    let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
    let all = rooms(&conn, conn.setup().roots[screen].root)?;
    let first = all.first().context("no monitor")?;
    let (x, y) = (all.iter().map(|r| r.x).min().unwrap_or(0), all.iter().map(|r| r.y).min().unwrap_or(0));
    let (w, h) = (all.iter().map(|r| r.x + r.w).max().unwrap_or(0) - x, all.iter().map(|r| r.y + r.h).max().unwrap_or(0) - y);
    Ok(((x as i16, y as i16, w as u16, h as u16), (w as f32 / first.dots, h as f32 / first.dots)))
}

pub(super) fn rooms(conn: &RustConnection, root: u32) -> Result<Vec<Room>> {
    let all = conn.randr_get_monitors(root, true)?.reply()?.monitors;
    Ok(all.iter().map(|m| {
        let dots = if m.width_in_millimeters > 0 { f32::from(m.width) / m.width_in_millimeters as f32 } else { USUAL };
        // Some televisions say that they are 16 by 9 millimetres.
        let dots = if (1.5..30.0).contains(&dots) { dots } else { USUAL };
        Room { x: m.x.into(), y: m.y.into(), w: m.width.into(), h: m.height.into(), dots }
    }).collect())
}

fn axes(conn: &RustConnection, device: u16) -> Result<Axes> {
    let info = conn.xinput_xi_query_device(device)?.reply()?.infos;
    let mut a = Axes::default();
    for c in info.iter().flat_map(|i| &i.classes) {
        match &c.data {
            DeviceClassData::Valuator(v) if v.number == 0 => a.moves = v.mode == ValuatorMode::RELATIVE,
            DeviceClassData::Scroll(s) if number(s.increment) != 0.0 => a.wheel.push((s.number, s.scroll_type == ScrollType::HORIZONTAL, number(s.increment))),
            _ => {}
        }
    }
    Ok(a)
}

impl<F> Drop for Work<F> {
    fn drop(&mut self) {
        let _ = self.conn.ungrab_pointer(CURRENT_TIME);
        let _ = self.conn.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Room = Room { x: 0, y: 0, w: 1920, h: 1080, dots: 5.0 };

    #[test]
    fn only_sides_without_another_monitor_lead_away() {
        let lines = |rooms: &[Room], side| Edge::all(rooms, side).iter().map(|e| e.line().0).collect::<Vec<_>>();
        assert_eq!(lines(&[ONE], Side::Left), [[0, 0, 0, 1080]]);
        assert_eq!(lines(&[ONE], Side::Right), [[1920, 0, 1920, 1080]]);
        assert_eq!(lines(&[ONE], Side::Below), [[0, 1080, 1920, 1080]]);
        // A lower one to the right of it, a bit further down.
        let two = Room { x: 1920, y: 300, w: 1280, h: 1024, dots: 4.0 };
        assert_eq!(lines(&[ONE, two], Side::Right), [[1920, 0, 1920, 300], [3200, 300, 3200, 1324]]);
        assert_eq!(lines(&[ONE, two], Side::Left), [[0, 0, 0, 1080], [1920, 1080, 1920, 1324]]);
        assert_eq!(lines(&[ONE, two], Side::Above), [[0, 0, 1920, 0], [1920, 300, 3200, 300]]);
    }

    #[test]
    fn from_everywhere_it_gets_to_the_same_corner() {
        assert_eq!(into_corner(&[ONE]), (vec![(3840, 2160)], (1919, 1079)));
        // A higher one to the right of a laptop, and one above it that is wider.
        let right = Room { x: 1920, y: -500, w: 2560, h: 1440, dots: 4.0 };
        let above = Room { x: -300, y: -1440, w: 2560, h: 1440, dots: 4.0 };
        for (rooms, corner) in [([ONE, right], (4479, 939)), ([right, ONE], (4479, 939)), ([ONE, above], (2259, -1)), ([above, ONE], (2259, -1))] {
            let (way, at) = into_corner(&rooms);
            assert_eq!(at, corner);
            assert!(way.len() < 200, "{}", way.len());
        }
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
