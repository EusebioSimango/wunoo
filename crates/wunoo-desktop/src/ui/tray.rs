//! While something is dragged with the mouse, your devices look in from the edge of the screen,
//! and take what is let go over them. What is dragged is noticed in `linux/drag.rs` and
//! `windows/drag.rs`, and how it looks is in `tray.slint`.

use slint::{PhysicalPosition, winit_030::winit::window::WindowAttributes};
use wunoo_core::say;

use super::*;
use crate::goods::Goods;
use crate::system::{
    drag::{Drags, News, Place},
    screen::Area,
};

/// Between them and the edge, and between two of them, in the measure of the window.
const GAP: f32 = 14.0;
const BETWEEN: f32 = 22.0;
/// Around them, for their shadow and for the one that grows.
const ROOM: f32 = 28.0;
/// They come in when the pointer is so near to where they will be, and leave beyond the second.
const NEAR: (f32, f32) = (110.0, 170.0);
/// So much of them is to be seen before, and is enough to touch.
const LOOKS: f32 = 28.0;
/// Whoever pushes something against the edge of the screen means them, wherever that is. In dots.
const PUSHED: i32 = 2;
/// If another monitor is so close beyond it, that is only its way there.
const BEYOND: i32 = 100;
/// Whoever picks something up close to them has to come so much closer.
const CLOSER: f32 = 40.0;
/// How long it is to be seen that something is on its way.
const GOT: Duration = Duration::from_millis(1300);
/// Until all of them are out of sight.
const LEAVES: Duration = Duration::from_millis(320);
/// What they are drawn with takes much memory. It is given back once nobody has dragged anything for
/// so long.
const RESTS: Duration = Duration::from_secs(120);

thread_local! {
    static TRAY: RefCell<Tray> = RefCell::default();
    /// A window that is made now is one of these.
    static MAKES: Cell<bool> = const { Cell::new(false) };
}

/// How these windows are different: the desktop leaves them alone, and they never get the focus.
pub(super) fn attributes(a: WindowAttributes) -> WindowAttributes {
    if MAKES.get() { crate::system::drag::apart(a) } else { super::anywhere::attributes(a) }
}

#[derive(Default)]
struct Tray {
    drags: Option<Drags>,
    main: Weak<MainWindow>,
    tx: Option<UnboundedSender<Input>>,
    windows: HashMap<Side, TrayWindow>,
    edges: Vec<Edge>,
    /// The monitors, without what the desktop has at their edges, and the one they are on.
    rooms: Vec<Area>,
    room: Option<Area>,
    /// The device that something was given to the last time.
    last: Option<String>,
    /// Grows with each time that something is dragged, for what is to happen later.
    round: u32,
}

/// The devices at one edge.
struct Edge {
    side: Side,
    ids: Vec<String>,
    kinds: Vec<String>,
    /// Where each of them is once it is here, in dots of the screen.
    at: Vec<Area>,
    /// Where something has to be let go for each of them.
    takes: Vec<Area>,
    scale: f32,
    near: bool,
    /// It was picked up so close to them.
    wary: Option<f32>,
    /// The pointer was pushed against the edge at this height, or this far from the left. They wait
    /// in the middle otherwise.
    wanted: Option<i32>,
}

impl Edge {
    /// So that each place on all the edges has a name of its own.
    fn name(&self, i: usize) -> Place {
        (self.side as usize) << 16 | i
    }
}

/// Before the program ends.
pub(super) fn end() {
    TRAY.take();
}

/// Follows whether it is wanted.
pub(super) fn set(on: bool, main: &MainWindow, tx: &UnboundedSender<Input>) {
    TRAY.with_borrow_mut(|t| {
        if on == t.drags.is_some() {
            return;
        }
        t.main = main.as_weak();
        t.tx = Some(tx.clone());
        t.drags = on.then(|| Drags::new(|n| drop(slint::invoke_from_event_loop(move || TRAY.with_borrow_mut(|t| t.hear(n)))))).and_then(|d| {
            d.inspect_err(|e| tracing::info!("nothing can be dragged to a device: {e:#}")).ok()
        });
    });
}

impl Tray {
    fn hear(&mut self, n: News) {
        match n {
            News::Begun { goods, at, rooms } => self.begin(&goods, at, rooms),
            News::At(x, y) => self.moved((x, y)),
            News::Dropped(place, goods) => self.dropped(place, goods),
            News::Over => self.over(),
        }
    }

    fn begin(&mut self, goods: &Goods, at: (i32, i32), rooms: Vec<Area>) {
        self.round += 1;
        self.edges.clear();
        SCREEN.with_borrow(|s| {
            for d in s.view.devices.iter().filter(|d| d.online) {
                let side = d.side.unwrap_or(Side::Right);
                let i = self.edges.iter().position(|e| e.side == side).unwrap_or_else(|| {
                    self.edges.push(Edge { side, ids: vec![], kinds: vec![], at: vec![], takes: vec![], scale: 1.0, near: false, wary: None, wanted: None });
                    self.edges.len() - 1
                });
                self.edges[i].ids.push(d.id.clone());
                self.edges[i].kinds.push(d.kind.clone());
            }
        });
        let Some(main) = self.main.upgrade().filter(|_| !self.edges.is_empty()) else { return };
        for e in &self.edges {
            let w = match self.windows.entry(e.side) {
                std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
                std::collections::hash_map::Entry::Vacant(v) => {
                    MAKES.set(true);
                    let w = TrayWindow::new();
                    MAKES.set(false);
                    match w {
                        // Where the processor draws it, Windows shows black instead of what is behind it.
                        #[cfg(windows)]
                        Ok(w) if w.window().set_rendering_notifier(|_, _| {}).is_err() => {
                            return tracing::info!("the devices are not shown while something is dragged: nothing here can be seen through");
                        }
                        Ok(w) => {
                            dress(&w.global::<Theme>(), (None, None));
                            v.insert(w)
                        }
                        Err(e) => return tracing::warn!("the devices cannot be shown: {e}"),
                    }
                }
            };
            w.global::<Theme>().set_moves(main.global::<Theme>().get_moves());
            w.global::<Theme>().set_strong(main.global::<Theme>().get_strong());
            w.set_side(e.side.name().into());
            w.set_gap(GAP);
            (w.set_here(false), w.set_near(false), w.set_over(-1), w.set_got(-1));
            let (sign, says, done) = match goods {
                Goods::Files(f) if f.len() == 1 => (Sign::File, say!("Send it"), say!("On its way")),
                Goods::Files(f) => (Sign::Files, say!("Send all {}", f.len()), say!("On their way")),
                Goods::Page { .. } => (Sign::Page, say!("Open it there"), say!("Opens there")),
                Goods::Text(_) => (Sign::Text, say!("Copy it there"), say!("Copied there")),
                Goods::Promise | Goods::Made(_) => (Sign::File, say!("Send it"), say!("On its way")),
            };
            w.set_sign(sign);
            w.set_says(says.into());
            w.set_done(done.into());
        }
        self.rooms = rooms;
        self.room = None;
        self.moved(at);
        let round = self.round;
        // Once they are there, out of sight, they can come in with a movement.
        Timer::single_shot(Duration::from_millis(30), move || TRAY.with_borrow_mut(|t| if t.round == round { t.look_in(at) }));
    }

    fn look_in(&mut self, at: (i32, i32)) {
        // By now it is known how large a dot is.
        self.stand();
        for e in &mut self.edges {
            let d = e.distance(at);
            e.wary = (d < NEAR.0).then_some(d);
            if let Some(w) = self.windows.get(&e.side) {
                w.window().with_winit_window(|w| {
                    let _ = w.set_cursor_hittest(false);
                    #[cfg(windows)]
                    crate::system::drag::leave_alone(w);
                    #[cfg(target_os = "macos")]
                    crate::system::frame::bare(w);
                });
                w.set_here(true);
            }
        }
        self.moved(at);
    }

    /// Puts them where they belong on this monitor.
    fn stand(&mut self) {
        let Some(room) = self.room else { return };
        SCREEN.with_borrow(|s| {
            for e in &mut self.edges {
                let Some(w) = self.windows.get(&e.side) else { continue };
                for _ in 0..3 {
                    size::settle(w.window());
                    e.scale = w.window().scale_factor();
                    let of = |v: u16| f32::from(v) / e.scale;
                    let (size, all) = layout(e.side, &e.kinds, (of(room.2), of(room.3)));
                    let one = self.last.as_ref().and_then(|l| e.ids.iter().position(|id| id == l)).unwrap_or(0);
                    let (at, dots) = place(e.side, size, room, e.scale, e.wanted.map(|w| w - (middle(e.side, all[one]) * e.scale) as i32));
                    w.window().set_size(size::dots(size.0, size.1, e.scale));
                    w.window().set_position(PhysicalPosition::new(at.0, at.1));
                    let name = |id: &String| s.view.devices.iter().find(|d| d.id == *id).map(|d| (&d.name).into()).unwrap_or_default();
                    let berth = |(i, b): (usize, &Berth4)| Berth { name: name(&e.ids[i]), kind: (&e.kinds[i]).into(), x: b.0, y: b.1, w: b.2, h: b.3 };
                    w.set_berths(model(all.iter().enumerate().map(berth).collect()));
                    e.at = all.iter().map(|b| dots(*b)).collect();
                    e.takes = takes(e.side, &e.at, room);
                    // How large a dot is may be known only once the window is there.
                    let there = w.show().is_ok();
                    size::settle(w.window());
                    if !there || w.window().scale_factor() == e.scale {
                        break;
                    }
                }
            }
        });
    }

    fn moved(&mut self, at: (i32, i32)) {
        let room = self.rooms.iter().copied().find(|r| within(*r, at)).or(self.room).or(self.rooms.first().copied());
        let mut moves = room != self.room;
        self.room = room;
        for e in self.edges.iter_mut().filter(|e| !e.near) {
            if e.pushed(at, room, &self.rooms) && !e.touched(at, room) {
                e.wanted = Some(if e.side.is_upright() { at.1 } else { at.0 });
                moves = true;
            }
        }
        if moves {
            self.stand();
        }
        let mut changed = false;
        for e in &mut self.edges {
            let Some(w) = self.windows.get(&e.side).filter(|w| w.get_here()) else { continue };
            let d = e.distance(at);
            if d > NEAR.1 {
                e.wary = None;
            }
            let near = if e.near {
                d <= NEAR.1
            } else {
                e.pushed(at, room, &self.rooms) || e.touched(at, room) || (d < NEAR.0 && e.wary.is_none_or(|w| d + CLOSER <= w))
            };
            if near != e.near {
                (e.near, changed) = (near, true);
                w.set_near(near);
            }
            let over = e.takes.iter().position(|a| e.near && within(*a, at)).map_or(-1, |i| i as i32);
            if over != w.get_over() {
                w.set_over(over);
            }
        }
        if changed {
            self.open();
        }
    }

    /// Where something can be let go now.
    fn open(&self) {
        let Some(d) = &self.drags else { return };
        let above = self.edges.iter().filter_map(|e| id(self.windows.get(&e.side)?)).collect();
        let all = self.edges.iter().filter(|e| e.near).flat_map(|e| e.takes.iter().enumerate().map(|(i, a)| (e.name(i), *a)));
        d.places(all.collect(), above);
    }

    fn dropped(&mut self, place: Place, goods: Goods) {
        let mut all = self.edges.iter().flat_map(|e| e.ids.iter().enumerate().map(move |(i, id)| (e.name(i), e.side, i, id)));
        let Some((_, side, i, to)) = all.find(|p| p.0 == place) else { return };
        self.last = Some(to.clone());
        if let Some(w) = self.windows.get(&side) {
            w.set_got(i as i32);
            let round = self.round;
            Timer::single_shot(GOT, move || TRAY.with_borrow_mut(|t| if t.round == round { t.leave() }));
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(Input::Ui(Action::Give { to: to.clone(), goods }));
        }
    }

    fn over(&mut self) {
        if let Some(d) = &self.drags {
            d.places(vec![], vec![]);
        }
        let mut busy = false;
        for w in self.windows.values() {
            w.set_here(false);
            w.set_over(-1);
            busy |= w.get_got() >= 0;
        }
        if !busy {
            self.leave();
        }
    }

    fn leave(&mut self) {
        for w in self.windows.values() {
            (w.set_here(false), w.set_got(-1));
        }
        let round = self.round;
        let later = |after, what: fn(&mut Self)| Timer::single_shot(after, move || TRAY.with_borrow_mut(|t| if t.round == round { what(t) }));
        later(LEAVES, |t| t.windows.values().for_each(|w| drop(w.hide())));
        later(RESTS, |t| {
            t.windows.clear();
            // What is free inside of the heap otherwise stays with this program.
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            // SAFETY: this always works.
            Timer::single_shot(LEAVES, || _ = unsafe { libc::malloc_trim(0) });
        });
    }
}

impl Edge {
    /// From the pointer to all of them, in the measure of the window.
    fn distance(&self, at: (i32, i32)) -> f32 {
        let Some(a) = around(&self.at) else { return f32::MAX };
        let beyond = |v: i32, from: i32, to: i32| (from - v).max(v - to).max(0);
        beyond(at.0, a.0, a.2).max(beyond(at.1, a.1, a.3)) as f32 / self.scale
    }

    /// The pointer is pushed against the edge of the screen, wherever that is.
    fn pushed(&self, at: (i32, i32), room: Option<Area>, rooms: &[Area]) -> bool {
        let Some(room) = room.filter(|r| within(*r, at)) else { return false };
        let (x, y) = (i32::from(room.0), i32::from(room.1));
        let (right, below) = (x + i32::from(room.2), y + i32::from(room.3));
        let (to_go, beyond) = match self.side {
            Side::Left => (at.0 - x, (x - BEYOND, at.1)),
            Side::Right => (right - 1 - at.0, (right + BEYOND, at.1)),
            Side::Above => (at.1 - y, (at.0, y - BEYOND)),
            Side::Below => (below - 1 - at.1, (at.0, below + BEYOND)),
        };
        to_go < PUSHED && !rooms.iter().any(|r| within(*r, beyond))
    }

    /// The pointer is on what is to be seen of them.
    fn touched(&self, at: (i32, i32), room: Option<Area>) -> bool {
        let (Some(a), Some(r)) = (around(&self.at), room) else { return false };
        let looks = (LOOKS * self.scale) as i32;
        let (x, y) = (i32::from(r.0), i32::from(r.1));
        let (right, below) = (x + i32::from(r.2), y + i32::from(r.3));
        match self.side {
            Side::Left => at.0 < x + looks && (a.1..a.3).contains(&at.1),
            Side::Right => at.0 >= right - looks && (a.1..a.3).contains(&at.1),
            Side::Above => at.1 < y + looks && (a.0..a.2).contains(&at.0),
            Side::Below => at.1 >= below - looks && (a.0..a.2).contains(&at.0),
        }
    }
}

/// Left, top, right and bottom of all of them.
fn around(all: &[Area]) -> Option<(i32, i32, i32, i32)> {
    let one = |a: &Area| (i32::from(a.0), i32::from(a.1), i32::from(a.0) + i32::from(a.2), i32::from(a.1) + i32::from(a.3));
    all.iter().map(one).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
}

/// Hands throw things right against the edge of the screen. So each takes what is let go beside it,
/// too: up to the edge, and halfway to the next one.
fn takes(side: Side, all: &[Area], room: Area) -> Vec<Area> {
    let all: Vec<_> = all.iter().filter_map(|a| around(&[*a])).collect();
    let Some(r) = around(&[room]) else { return vec![] };
    let one = |(i, a): (usize, &(i32, i32, i32, i32))| {
        let (mut left, mut top, mut right, mut below) = *a;
        let before = i.checked_sub(1).map(|i| all[i]);
        let after = all.get(i + 1);
        match side {
            Side::Left | Side::Right => {
                top = before.map_or(top, |b| (b.3 + top) / 2);
                below = after.map_or(below, |n| (below + n.1) / 2);
            }
            Side::Above | Side::Below => {
                left = before.map_or(left, |b| (b.2 + left) / 2);
                right = after.map_or(right, |n| (right + n.0) / 2);
            }
        }
        match side {
            Side::Left => left = r.0,
            Side::Right => right = r.2,
            Side::Above => top = r.1,
            Side::Below => below = r.3,
        }
        (left as i16, top as i16, (right - left).max(0) as u16, (below - top).max(0) as u16)
    };
    all.iter().enumerate().map(one).collect()
}

fn within(a: Area, at: (i32, i32)) -> bool {
    around(&[a]).is_some_and(|a| (a.0..a.2).contains(&at.0) && (a.1..a.3).contains(&at.1))
}

fn id(w: &TrayWindow) -> Option<u32> {
    w.window().with_winit_window(super::number)?
}

/// Left, top, width and height, in the measure of the window.
type Berth4 = (f32, f32, f32, f32);

/// How large the window has to be for them, and where each one is in it once it is here.
/// They get smaller if there is not enough `room`.
fn layout(side: Side, kinds: &[String], room: (f32, f32)) -> ((f32, f32), Vec<Berth4>) {
    let upright = matches!(side, Side::Left | Side::Right);
    let size = |k: &String| match k.as_str() {
        "phone" => (104.0, 204.0),
        "tablet" => (150.0, 204.0),
        _ => (212.0, 140.0),
    };
    let along = |s: (f32, f32)| if upright { s.1 } else { s.0 };
    let across = |s: (f32, f32)| if upright { s.0 } else { s.1 };
    let long = kinds.iter().map(|k| along(size(k)) + BETWEEN).sum::<f32>() - BETWEEN;
    let k = ((along(room) - 2.0 * ROOM) / long).clamp(0.3, 1.0);
    let deep = GAP + kinds.iter().map(|x| across(size(x)) * k).fold(0.0, f32::max) + ROOM;
    let long = long * k + 2.0 * ROOM;
    let mut next = ROOM;
    let all = kinds.iter().map(|x| {
        let (w, h) = (size(x).0 * k, size(x).1 * k);
        let at = next;
        next += along((w, h)) + BETWEEN * k;
        match side {
            Side::Left => (GAP, at, w, h),
            Side::Right => (deep - GAP - w, at, w, h),
            Side::Above => (at, GAP, w, h),
            Side::Below => (at, deep - GAP - h, w, h),
        }
    });
    let all = all.collect();
    (if upright { (deep, long) } else { (long, deep) }, all)
}

/// How far the middle of it is from where the window begins.
fn middle(side: Side, b: Berth4) -> f32 {
    if side.is_upright() { b.1 + b.3 / 2.0 } else { b.0 + b.2 / 2.0 }
}

/// Where a window of this `size` stands on the monitor, in dots, and what turns a place in it into
/// one on the screen. `from`: where along the edge it should begin, if not so that it is in the middle.
fn place(side: Side, size: (f32, f32), room: Area, scale: f32, from: Option<i32>) -> ((i32, i32), impl Fn(Berth4) -> Area) {
    let (w, h) = ((size.0 * scale).round() as i32, (size.1 * scale).round() as i32);
    let (x, y, rw, rh) = (i32::from(room.0), i32::from(room.1), i32::from(room.2), i32::from(room.3));
    let along = |begin: i32, spare: i32| from.map_or(begin + spare / 2, |f| f.clamp(begin, begin + spare.max(0)));
    let at = match side {
        Side::Left => (x, along(y, rh - h)),
        Side::Right => (x + rw - w, along(y, rh - h)),
        Side::Above => (along(x, rw - w), y),
        Side::Below => (along(x, rw - w), y + rh - h),
    };
    let dots = move |b: Berth4| {
        let dot = |v: f32| (v * scale).round();
        ((at.0 as f32 + dot(b.0)) as i16, (at.1 as f32 + dot(b.1)) as i16, dot(b.2) as u16, dot(b.3) as u16)
    };
    (at, dots)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM_OF: Area = (1920, 32, 1920, 1048);

    fn edge(side: Side, kinds: &[&str], scale: f32) -> Edge {
        let kinds: Vec<String> = kinds.iter().map(|k| k.to_string()).collect();
        let (size, all) = layout(side, &kinds, (1920.0 / scale, 1048.0 / scale));
        let (_, dots) = super::place(side, size, ROOM_OF, scale, None);
        let at: Vec<Area> = all.iter().map(|b| dots(*b)).collect();
        Edge { side, ids: kinds.clone(), takes: takes(side, &at, ROOM_OF), at, kinds, scale, near: false, wary: None, wanted: None }
    }

    #[test]
    fn they_stand_at_their_edge_of_the_monitor() {
        for side in [Side::Left, Side::Right, Side::Above, Side::Below] {
            for scale in [1.0, 1.5, 2.0] {
                let e = edge(side, &["phone", "laptop", "tablet"], scale);
                let (l, t, r, b) = around(&e.at).unwrap();
                assert!(l >= 1920 && t >= 32 && r <= 3840 && b <= 1080, "{side:?} {scale}: {l} {t} {r} {b}");
                let gap = (GAP * scale).round() as i32;
                let away = match side {
                    Side::Left => l - 1920,
                    Side::Right => 3840 - r,
                    Side::Above => t - 32,
                    Side::Below => 1080 - b,
                };
                assert!((away - gap).abs() <= 1, "{side:?} {scale}: {away}");
                // None of them covers another.
                for (i, a) in e.at.iter().enumerate() {
                    for b in &e.at[i + 1..] {
                        let (a, b) = (around(&[*a]).unwrap(), around(&[*b]).unwrap());
                        assert!(a.2 <= b.0 || b.2 <= a.0 || a.3 <= b.1 || b.3 <= a.1);
                    }
                }
            }
        }
    }

    #[test]
    fn what_is_thrown_against_the_edge_is_taken() {
        let on = |e: &Edge, at: (i32, i32)| e.takes.iter().position(|a| within(*a, at));
        let e = edge(Side::Right, &["laptop", "phone"], 1.0);
        let (a, b) = (around(&[e.at[0]]).unwrap(), around(&[e.at[1]]).unwrap());
        assert_eq!((on(&e, (3839, a.1 + 5)), on(&e, (3839, b.3 - 5))), (Some(0), Some(1)));
        // Between the two it is the nearer one, and always one of them.
        assert_eq!((on(&e, (3839, a.3 + 1)), on(&e, (3839, b.1 - 2))), (Some(0), Some(1)));
        // Not on the way there, nor far above or below them.
        assert_eq!((on(&e, (a.0 - 1, a.1 + 5)), on(&e, (3839, a.1 - 1)), on(&e, (3839, b.3))), (None, None, None));
        let e = edge(Side::Above, &["laptop", "phone"], 2.0);
        let (a, b) = (around(&[e.at[0]]).unwrap(), around(&[e.at[1]]).unwrap());
        // What the desktop has at the edge itself is not theirs.
        assert_eq!((on(&e, (a.0 + 5, 32)), on(&e, (b.0 + 5, 32)), on(&e, (a.0 + 5, 31))), (Some(0), Some(1), None));
    }

    #[test]
    fn the_pointer_is_near_or_on_what_is_to_be_seen() {
        let e = edge(Side::Right, &["phone"], 1.0);
        let mid = 32 + 1048 / 2;
        assert_eq!(e.distance((3800, mid)), 0.0);
        assert!(e.distance((3600, mid)) > NEAR.0 && e.distance((3640, mid)) < NEAR.0);
        // Up in the corner it is far from them.
        assert!(e.distance((3839, 40)) > NEAR.1);
        assert!(e.touched((3839, mid), Some(ROOM_OF)) && !e.touched((3805, mid), Some(ROOM_OF)) && !e.touched((3839, 40), Some(ROOM_OF)));
    }

    #[test]
    fn they_come_to_whoever_pushes_against_the_edge() {
        let room = Some(ROOM_OF);
        let e = edge(Side::Right, &["phone"], 1.0);
        assert!(e.pushed((3839, 40), room, &[ROOM_OF]) && !e.pushed((3830, 40), room, &[ROOM_OF]));
        // On what the desktop has there itself, or on the way to another monitor.
        assert!(!e.pushed((3839, 20), room, &[ROOM_OF]));
        assert!(!e.pushed((3839, 400), room, &[ROOM_OF, (3840, 300, 1280, 1024)]));
        assert!(e.pushed((3839, 200), room, &[ROOM_OF, (3840, 300, 1280, 1024)]));
        for (side, at) in [(Side::Left, (1920, 500)), (Side::Above, (2000, 32)), (Side::Below, (2000, 1079))] {
            assert!(edge(side, &["phone"], 1.0).pushed(at, room, &[ROOM_OF]) && !e.pushed(at, room, &[ROOM_OF]), "{side:?}");
        }
        // The second one is below the pointer, but all of them stay on the monitor.
        let (size, all) = layout(Side::Right, &["laptop".into(), "phone".into()], (1920.0, 1048.0));
        let begins = |at: i32| super::place(Side::Right, size, ROOM_OF, 1.0, Some(at - middle(Side::Right, all[1]) as i32)).0.1;
        assert_eq!(begins(600), 600 - middle(Side::Right, all[1]) as i32);
        assert_eq!((begins(40), begins(1079)), (32, 1080 - size.1 as i32));
    }

    #[test]
    fn many_of_them_get_smaller() {
        let kinds = vec!["phone".to_string(); 9];
        let ((_, high), all) = layout(Side::Right, &kinds, (1366.0, 700.0));
        assert!(high <= 700.5, "{high}");
        assert!(all.last().unwrap().1 + all.last().unwrap().3 <= 700.0);
    }
}
