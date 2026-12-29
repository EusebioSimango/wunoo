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
use wunoo_core::MouseButton;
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

use crate::side::Side;
pub use crate::beside::{May, News, Visit};
use crate::beside::{ARRIVES, Do, Edge, PATIENCE, Push, RESTS, Room, Trip, USUAL};
use super::{edges, glow::Glow, keyboard::Keyboard, portal};

/// Some desktops and windows want the keyboard back as the pointer leaves them. After this it is
/// somebody who wants something else.
const SETTLES: Duration = Duration::from_millis(300);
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

/// As a barrier wants it: from where to where, and in which direction it can be crossed.
fn barrier(e: &Edge) -> ([i32; 4], BarrierDirections) {
    let r = e.room;
    match e.side {
        Side::Left => ([r.x, e.from, r.x, e.to], BarrierDirections::POSITIVE_X),
        Side::Right => ([r.x + r.w, e.from, r.x + r.w, e.to], BarrierDirections::NEGATIVE_X),
        Side::Above => ([e.from, r.y, e.to, r.y], BarrierDirections::POSITIVE_Y),
        Side::Below => ([e.from, r.y + r.h, e.to, r.y + r.h], BarrierDirections::NEGATIVE_Y),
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
                None if self.away.is_none() && self.push.lasts() => RESTS as i32,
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
            let ([x1, y1, x2, y2], open) = barrier(&e);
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
        let lines = |rooms: &[Room], side| Edge::all(rooms, side).iter().map(|e| barrier(e).0).collect::<Vec<_>>();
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
}
