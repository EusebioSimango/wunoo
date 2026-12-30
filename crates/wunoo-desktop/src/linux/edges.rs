//! The same as `reach.rs`, with Wayland. There the desktop itself watches the edges: as soon as the
//! pointer gets to one, it gives mouse and keyboard away, as if nobody had them any more, and tells
//! what they do until they are given back.
//!
//! It does so for whoever only goes for a scroll bar there, too, and even while a window is being
//! pulled. If the button is let go meanwhile, no window hears of it, and it goes on hanging on the
//! pointer. So mouse and keyboard go back at once, and are only kept the next moment, when it is
//! certain that nothing holds the pointer.

use std::{
    collections::{HashMap, HashSet},
    mem,
    os::unix::fs::FileExt,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use futures_util::{Stream, StreamExt, future::LocalBoxFuture};
use reis::{
    ei::{self, button::ButtonState, keyboard::KeyState},
    event::{DeviceCapability, EiEvent},
    tokio::EiConvertEventStream,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use wunoo_core::MouseButton;
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        randr::{ConnectionExt as _, NotifyMask},
        xproto::{ColormapAlloc, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, Rectangle, StackMode, VisualClass, WindowClass},
    },
    rust_connection::RustConnection,
};

use super::{
    glow::Glow,
    keyboard::{self, Keyboard},
    portal::{self, Edges, First, Told},
    reach::rooms,
    session::Busy,
};
use crate::{beside::{ARRIVES, Do, Edge, May, News, Push, Room, Trip, USUAL, Visit}, side::Side};

/// Whoever has thrown the pointer at the edge rests by now, and may be about to click there.
const RESTS: Duration = Duration::from_millis(32);
/// If the pointer has not come to the window along the edge by then, something holds it.
const LOOKS: Duration = Duration::from_millis(200);
/// But if nobody has pushed any more for so long, the hand rests, and a click comes next. It must not
/// go to that window.
const STILL: Duration = Duration::from_millis(60);
/// For so long it is taken as known that something holds it, and that nothing does. In that time
/// somebody may press a button.
const KNOWN: Duration = Duration::from_millis(200);
const FREE: Duration = Duration::from_millis(150);
/// A key that is held comes again within that time. As long as one is, nothing goes over: the window
/// here would not see it let go.
const TYPES: Duration = Duration::from_millis(300);
/// If it has never come after so many times, it cannot be found out here.
const BLIND: u32 = 8;
/// The device beyond the edge has to answer by then. The pointer stands still as long.
const PATIENCE: Duration = Duration::from_millis(1200);
/// With some desktops it cannot be told apart whether a device lies at that edge at all. After this
/// without any, nothing is watched any more, and the desktop asks again when one comes.
const LONELY: Duration = Duration::from_secs(3600);
/// In millimetres: so far along the edge, or away from it, it is not meant.
const ASIDE: f32 = 1.0;
const AWAY: f32 = 0.5;
/// So far from the edge, in dots, the pointer goes on here. A finger that trembles as it clicks does
/// not get it over there again, and for the desktop it is still at the edge.
const OFF: i32 = 4;
/// How far the window along the edge reaches into the screen.
const THICK: i32 = 16;
/// A click of a wheel, in what the fingers do on a touchpad.
const CLICK: f32 = 15.0;
/// The first one of GNOME that gives mouse and keyboard away again after its edges were changed.
const CHANGES: u32 = 49;
/// A desktop may say only now that it was told to watch nothing.
const LATE: Duration = Duration::from_secs(1);

/// Starts to watch, and says how to tell what is wanted.
pub(super) fn watch(news: impl Fn(News) + Send + 'static) -> Result<impl Fn(Do) + Send + Sync + 'static> {
    let (tx, rx) = unbounded_channel();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    // Nothing else is to be waited for between the mouse and the other device.
    thread::Builder::new().name("reach".into()).spawn(move || rt.block_on(Work::new(news).run(rx)))?;
    Ok(move |what| drop(tx.send(what)))
}

/// What the server for X11 programs is still good for: it shows where the pointer goes over, and
/// whether something holds it. Of that, the desktop only says that the pointer is over a window,
/// and it does not say so while a button is held.
struct Glass {
    conn: Arc<RustConnection>,
    root: u32,
    /// Lies along the edge for a moment. One can neither see it nor the pointer on it.
    under: u32,
    glow: Option<Glow>,
    /// So many of its dots are as wide as one of the desktop. None while it sees other monitors.
    fine: Option<f32>,
}

/// What X11 programs get to know.
enum Seen {
    /// The pointer is over the window along the edge.
    Pointer,
    /// There may be other monitors.
    Rooms,
}

impl Glass {
    fn new(seen: UnboundedSender<Seen>) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
        let s = conn.setup().roots[screen].clone();
        let clear = s.allowed_depths.iter().filter(|d| d.depth == 32).flat_map(|d| &d.visuals).find(|v| v.class == VisualClass::TRUE_COLOR).context("nothing can be seen through")?.visual_id;
        let (dot, gc, unseen, colors, under) = (conn.generate_id()?, conn.generate_id()?, conn.generate_id()?, conn.generate_id()?, conn.generate_id()?);
        conn.create_pixmap(1, dot, s.root, 1, 1)?;
        conn.create_gc(gc, dot, &CreateGCAux::new().foreground(0))?;
        conn.poly_fill_rectangle(dot, gc, &[Rectangle { x: 0, y: 0, width: 1, height: 1 }])?;
        conn.create_cursor(unseen, dot, dot, 0, 0, 0, 0, 0, 0, 0, 0)?;
        conn.create_colormap(ColormapAlloc::NONE, colors, s.root, clear)?;
        let how = CreateWindowAux::new().override_redirect(1).colormap(colors).border_pixel(0).background_pixel(0).cursor(unseen).event_mask(EventMask::POINTER_MOTION);
        conn.create_window(32, under, s.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, clear, &how)?.check()?;
        conn.randr_select_input(s.root, NotifyMask::SCREEN_CHANGE | NotifyMask::CRTC_CHANGE)?;
        let glow = Glow::new(&conn, screen).inspect_err(|e| tracing::debug!("{e:#}")).ok();
        let conn = Arc::new(conn);
        let waits = conn.clone();
        thread::Builder::new().name("glass".into()).spawn(move || {
            while let Ok(e) = waits.wait_for_event() {
                let what = match e {
                    // For X11 programs the pointer stays where it has left one of their windows. As
                    // this one was the last, the pointer always seems to be on it as soon as it is
                    // there again. It has only come when it moves, which it does with the desktop's
                    // word.
                    Event::MotionNotify(_) => Seen::Pointer,
                    Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => Seen::Rooms,
                    _ => continue,
                };
                if seen.send(what).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self { conn, root: s.root, under, glow, fine: None })
    }

    /// The monitors as the desktop counts, with how many dots a millimetre has. None if this server
    /// sees others.
    fn fit(&mut self, all: &[(i32, i32, i32, i32)]) -> Result<Option<Vec<Room>>> {
        let (fine, rooms) = fit(all, &rooms(&self.conn, self.root)?).unzip();
        self.fine = fine;
        Ok(rooms)
    }

    /// Puts the window along that edge. The pointer is on it then, wherever there it is by now.
    fn cover(&self, e: &Edge) -> Result<()> {
        let Some(fine) = self.fine else { return Ok(()) };
        let (r, long) = (e.room, e.to - e.from);
        let (x, y, w, h) = match e.side {
            Side::Left => (r.x, e.from, THICK, long),
            Side::Right => (r.x + r.w - THICK, e.from, THICK, long),
            Side::Above => (e.from, r.y, long, THICK),
            Side::Below => (e.from, r.y + r.h - THICK, long, THICK),
        };
        let dots = |v: i32| (v as f32 * fine) as i32;
        let place = ConfigureWindowAux::new().x(dots(x)).y(dots(y)).width(dots(w).max(1) as u32).height(dots(h).max(1) as u32).stack_mode(StackMode::ABOVE);
        self.conn.configure_window(self.under, &place)?;
        self.conn.map_window(self.under)?;
        Ok(self.conn.flush()?)
    }

    fn uncover(&self) -> Result<()> {
        self.conn.unmap_window(self.under)?;
        Ok(self.conn.flush()?)
    }

    /// How much of the mark is to be seen, and where. Without it, everything else still works.
    fn glow(&mut self, at: Option<(&Edge, f32, f32)>) {
        let (Some(g), Some(fine)) = (&mut self.glow, self.fine) else { return };
        let done = match at {
            Some((e, along, part)) => {
                let (x, y) = e.end(along);
                // The last dot there, and not the first one of what is one dot for the desktop.
                let more = |v: i32, last: bool| if last { ((v + 1) as f32 * fine) as i32 - 1 } else { (v as f32 * fine) as i32 };
                g.show(&self.conn, e.side, (more(x, e.side == Side::Right), more(y, e.side == Side::Below)), e.room.dots * fine, part)
            }
            None => g.hide(&self.conn),
        };
        if let Err(e) = done.and_then(|()| Ok(self.conn.flush()?)) {
            tracing::debug!("no mark at the edge: {e:#}");
            self.glow = None;
        }
    }
}

/// How much finer X11 programs see the same monitors, and the monitors with their dots to a
/// millimetre. None if they are not the same ones.
fn fit(all: &[(i32, i32, i32, i32)], here: &[Room]) -> Option<(f32, Vec<Room>)> {
    let wide = |r: &(i32, i32, i32, i32)| r.0 + r.2;
    let fine = here.iter().map(|r| r.x + r.w).max()? as f32 / all.iter().map(wide).max().filter(|w| *w > 0)? as f32;
    let rooms = all.iter().map(|&(x, y, w, h)| {
        let is = |a: i32, b: i32| (a as f32 * fine - b as f32).abs() <= 2.0;
        let r = here.iter().find(|r| is(x, r.x) && is(y, r.y) && is(w, r.w) && is(h, r.h))?;
        Some(Room { x, y, w, h, dots: r.dots / fine })
    }).collect::<Option<Vec<_>>>()?;
    Some((fine, rooms))
}

/// What the desktop has allowed.
struct Line {
    edges: Edges,
    told: Box<dyn Stream<Item = Told> + Unpin>,
    context: ei::Context,
    events: EiConvertEventStream,
    /// What it watches, by the number under which it knows them.
    lines: HashMap<u32, Edge>,
    /// And what it was told to watch, on which monitors.
    sides: Vec<Side>,
    state: u32,
}

impl Line {
    /// Somebody may be asked first.
    async fn open() -> Result<Self> {
        let edges = portal::edges().await?;
        let told = Box::new(edges.told().await?);
        let context = ei::Context::new(edges.line().await?)?;
        let (_, events) = context.handshake_tokio("wunoo", ei::handshake::ContextType::Receiver).await.map_err(|e| anyhow::anyhow!("the desktop tells nothing: {e}"))?;
        Ok(Self { edges, told, context, events, lines: HashMap::new(), sides: vec![], state: 0 })
    }
}

/// Mouse and keyboard are here.
struct Given {
    /// By which number.
    n: u32,
    edge: Edge,
    /// Where the pointer would be by now, had it not been held up. In dots of the desktop.
    at: (f32, f32),
    /// How far it was pushed over the edge, and how far along it, in millimetres.
    over: f32,
    along: f32,
    last: Instant,
}

/// What somebody wants who has pushed the pointer against the edge.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Wants {
    /// That is not to be seen yet.
    What,
    /// Something here.
    Here,
    /// To the device there.
    Over,
}

impl Given {
    fn new(n: u32, edge: Edge, at: (f64, f64)) -> Self {
        Self { n, edge, at: (at.0 as f32, at.1 as f32), over: 0.0, along: 0.0, last: Instant::now() }
    }

    /// `now` in milliseconds.
    fn by(&mut self, dx: f32, dy: f32, now: u32, push: &mut Push) -> Wants {
        let r = self.edge.room;
        self.at = ((self.at.0 + dx).clamp(r.x as f32, (r.x + r.w - 1) as f32), (self.at.1 + dy).clamp(r.y as f32, (r.y + r.h - 1) as f32));
        self.last = Instant::now();
        let far = self.edge.side.over(dx / r.dots, dy / r.dots);
        self.over += far.0;
        self.along += far.1.abs();
        let meant = push.on(now, far);
        if self.over < -AWAY || self.along > self.over.max(0.0) + ASIDE || push.slows() {
            Wants::Here
        } else if meant {
            Wants::Over
        } else {
            Wants::What
        }
    }

    /// Where it goes on here.
    fn place(&self) -> (i32, i32) {
        let (r, (x, y)) = (self.edge.room, (self.at.0 as i32, self.at.1 as i32));
        match self.edge.side {
            Side::Left => (x.max(r.x + OFF), y),
            Side::Right => (x.min(r.x + r.w - 1 - OFF), y),
            Side::Above => (x, y.max(r.y + OFF)),
            Side::Below => (x, y.min(r.y + r.h - 1 - OFF)),
        }
    }

    fn part(&self) -> f32 {
        self.edge.along(self.at.0 as i32, self.at.1 as i32)
    }
}

/// Whether something holds the pointer, such as a window that is being pulled.
#[derive(Debug, Clone, Copy)]
enum Holds {
    Unknown,
    /// The window along the edge is there, since then.
    Looks(Instant),
    No(Instant),
    Yes(Instant),
}

struct Work<F> {
    news: F,
    /// Whether this desktop can watch other edges later.
    changes: bool,
    /// Where devices lie, and those of these sides that lead somewhere now.
    all: Vec<Side>,
    now: Vec<Side>,
    /// Something else is wanted since the pointer has left.
    late: bool,
    /// Since when nobody is there, for a desktop that watches all the same.
    lonely: Option<Instant>,
    /// When the desktop was told what to watch.
    watched: Option<Instant>,
    may: May,
    /// The question of the desktop is on the screen.
    opens: Option<LocalBoxFuture<'static, Result<Line>>>,
    line: Option<Line>,
    glass: Option<Glass>,
    /// The pointer is over the window along the edge.
    sees: UnboundedReceiver<Seen>,
    seen: UnboundedSender<Seen>,
    /// How often it was not, as long as it never was. None once it was.
    blind: Option<u32>,
    given: Option<Given>,
    /// What the mouse did before the desktop had said where it is.
    early: (f32, f32, u32),
    holds: Holds,
    push: Push,
    /// The device there was asked, and since when.
    pushed: Option<Instant>,
    away: Option<Trip>,
    /// When it came to an edge last, and when it came back.
    hit: Instant,
    back: Option<Instant>,
    keyboard: Option<Keyboard>,
    /// What is held and locked, and the layout. A few desktops tell it.
    keys: Option<(u32, u32, u32, u32)>,
    /// For those that do not.
    locked: (u32, u32),
    /// Which keys were pressed since the desktop has given them, and when one was for a window here.
    pressed: HashSet<u32>,
    typed: Option<Instant>,
    /// Those that were let go, but not for the window here that has seen them pressed.
    stuck: Vec<u32>,
    /// What is done on another device does not count as done here, and the screen would get dark in
    /// the middle of it. This does not end as soon as the pointer is back: for the desktop nobody
    /// was here all that time.
    busy: Busy,
}

enum Next {
    Do(Option<Do>),
    Open(Result<Line>),
    Told(Option<Told>),
    Event(Option<Result<EiEvent, reis::Error>>),
    /// The pointer is over the window along the edge.
    Seen(Seen),
    /// Something has taken long enough.
    Due,
}

/// Never, if there is nothing to wait for.
async fn some<T>(f: Option<impl Future<Output = T>>) -> T {
    match f {
        Some(f) => f.await,
        None => std::future::pending().await,
    }
}

impl<F: Fn(News)> Work<F> {
    fn new(news: F) -> Self {
        let (seen, sees) = unbounded_channel();
        Self {
            news,
            changes: false,
            all: vec![],
            now: vec![],
            late: false,
            lonely: None,
            watched: None,
            may: May::Yes,
            opens: None,
            line: None,
            glass: None,
            sees,
            seen,
            blind: Some(0),
            given: None,
            early: (0.0, 0.0, 0),
            holds: Holds::Unknown,
            push: Push::default(),
            pushed: None,
            away: None,
            hit: Instant::now(),
            back: None,
            keyboard: None,
            keys: None,
            locked: (0, 0),
            pressed: HashSet::new(),
            typed: None,
            stuck: vec![],
            busy: Busy::new("Its mouse is used on another device"),
        }
    }

    async fn run(mut self, mut rx: UnboundedReceiver<Do>) {
        self.changes = portal::gnome().await.is_none_or(|v| v >= CHANGES);
        loop {
            match self.next(&mut rx).await {
                Next::Do(None) => return,
                Next::Do(Some(d)) => self.act(d).await,
                Next::Open(l) => {
                    self.opens = None;
                    self.opened(l).await;
                }
                Next::Told(t) => self.told(t.unwrap_or(Told::Over)).await,
                Next::Event(Some(Ok(EiEvent::Disconnected(_)))) | Next::Event(None) => self.lost(May::Asks),
                Next::Event(Some(Ok(e))) => self.event(e).await,
                Next::Event(Some(Err(e))) => {
                    tracing::warn!("the desktop tells nothing any more: {e}");
                    self.lost(May::Asks);
                }
                Next::Seen(Seen::Pointer) => self.on(),
                Next::Seen(Seen::Rooms) => self.told(Told::Rooms).await,
                Next::Due => self.due().await,
            }
            if self.late && self.away.is_none() && self.pushed.is_none() {
                self.arrange().await;
            }
        }
    }

    async fn next(&mut self, rx: &mut UnboundedReceiver<Do>) -> Next {
        let due = self.when();
        let (told, events) = self.line.as_mut().map(|l| (l.told.next(), l.events.next())).unzip();
        tokio::select! {
            biased;
            d = rx.recv() => Next::Do(d),
            l = some(self.opens.as_mut()) => Next::Open(l),
            t = some(told) => Next::Told(t),
            e = some(events) => Next::Event(e),
            Some(s) = self.sees.recv() => Next::Seen(s),
            () = some(due.map(|t| tokio::time::sleep_until(t.into()))) => Next::Due,
        }
    }

    fn when(&self) -> Option<Instant> {
        let looks = if let Holds::Looks(t) = self.holds { Some((t + LOOKS).min(self.hit + STILL)) } else { None };
        let rests = self.given.as_ref().filter(|_| self.away.is_none()).map(|g| self.pushed.map_or(g.last + RESTS, |t| t + PATIENCE));
        let lonely = self.lonely.filter(|_| self.line.is_some()).map(|t| t + LONELY);
        [looks, rests, lonely].into_iter().flatten().min()
    }

    async fn due(&mut self) {
        let is = |t: Instant, after: Duration| t.elapsed() >= after;
        if let Holds::Looks(t) = self.holds {
            if is(t, LOOKS) {
                self.holds = Holds::Yes(Instant::now());
                self.blind = self.blind.map(|n| n + 1);
                self.uncover();
            } else if is(self.hit, STILL) {
                self.holds = Holds::Unknown;
                self.uncover();
            }
        }
        match (&self.given, self.pushed) {
            _ if self.away.is_some() => {}
            // The device there does not answer.
            (_, Some(t)) if is(t, PATIENCE) => self.give_back(None).await,
            (Some(g), None) if is(g.last, RESTS) => self.give_back(None).await,
            _ => {}
        }
        if self.lonely.is_some_and(|t| is(t, LONELY)) {
            self.lonely = None;
            self.lost(May::Asks);
        }
    }

    fn may(&mut self, may: May) {
        if self.may != may {
            tracing::debug!(?may, "the pointer may leave this screen");
            self.may = may;
            (self.news)(News::May(may));
        }
    }

    async fn act(&mut self, what: Do) {
        match what {
            Do::Sides(all, now) => {
                self.lonely = if now.is_empty() && !self.changes { self.lonely.or(Some(Instant::now())) } else { None };
                (self.all, self.now) = (all, now);
                self.arrange().await;
            }
            Do::Ask => {
                if self.line.is_none() && self.opens.is_none() && portal::before_edges().await != First::Never {
                    self.open();
                }
            }
            Do::Go(v) => self.go(v),
            Do::Size(id, size) => {
                if let Some(a) = self.away.as_mut().filter(|a| a.visit.id == id) {
                    a.turned(size);
                }
            }
            Do::Back(id) => {
                if self.away.as_ref().is_some_and(|a| a.visit.id == id) {
                    self.come_back().await;
                } else if self.pushed.is_some() {
                    self.give_back(None).await;
                }
            }
        }
    }

    /// The sides that the desktop is to watch.
    fn wanted(&self) -> &[Side] {
        // One that cannot change them watches all of them, also while nobody is there.
        if self.changes { &self.now } else { &self.all }
    }

    async fn arrange(&mut self) {
        // The desktop would take the mouse back from the other device.
        self.late = self.away.is_some() || self.pushed.is_some();
        if self.late {
            return;
        }
        if self.line.is_none() {
            if self.now.is_empty() || self.opens.is_some() || matches!(self.may, May::No | May::Never) {
                return;
            }
            return match portal::before_edges().await {
                First::Nothing => self.open(),
                First::Asks => self.may(May::Asks),
                First::Never => self.may(May::Never),
            };
        }
        if self.are_others().await {
            return self.anew(May::Asks).await;
        }
        let Some(l) = &self.line else { return };
        let is_right = self.wanted().iter().all(|s| l.sides.contains(s)) && (!self.changes || l.sides.iter().all(|s| self.now.contains(s)));
        if self.all.is_empty() || !is_right && !self.changes {
            self.lost(May::Asks);
        } else if !is_right {
            self.watch().await;
        }
    }

    fn open(&mut self) {
        self.may(May::Asking);
        self.opens = Some(Box::pin(Line::open()));
    }

    async fn opened(&mut self, l: Result<Line>) {
        match l {
            Ok(l) => {
                self.line = Some(l);
                self.may(May::Yes);
                self.watch().await;
            }
            Err(e) if e.is::<portal::Refused>() => self.may(May::No),
            Err(e) => {
                tracing::warn!("the pointer cannot leave this screen: {e:#}");
                self.may(May::No);
            }
        }
    }

    /// Tells the desktop at which edges somebody may push the pointer over.
    async fn watch(&mut self) {
        self.give_back(None).await;
        let done = self.draw_lines().await;
        self.watched = Some(Instant::now());
        if let Err(e) = done {
            tracing::warn!("the pointer cannot leave this screen: {e:#}");
            self.lost(May::Asks);
        }
    }

    /// The desktop watches nothing any more.
    async fn anew(&mut self, may: May) {
        if self.changes {
            self.come_back().await;
            self.watch().await;
        } else {
            self.lost(may);
        }
    }

    /// Whether the monitors are others by now. The desktop forgets the edges then.
    async fn are_others(&self) -> bool {
        let Some(l) = self.line.as_ref().filter(|l| !l.lines.is_empty()) else { return false };
        !l.edges.rooms().await.is_ok_and(|(_, state)| state == l.state)
    }

    async fn draw_lines(&mut self) -> Result<()> {
        let wanted = self.wanted().to_vec();
        let Some(l) = &mut self.line else { return Ok(()) };
        l.sides.clone_from(&wanted);
        if !l.lines.is_empty() {
            // It takes others only while it watches none, which it may do by itself.
            if let Err(e) = l.edges.on(false).await {
                tracing::debug!("{e:#}");
            }
            l.lines.clear();
        }
        if wanted.is_empty() {
            return Ok(());
        }
        let (all, state) = l.edges.rooms().await?;
        let glass = match self.glass.take() {
            Some(g) => Ok(g),
            None => Glass::new(self.seen.clone()),
        };
        let fits = glass.and_then(|mut g| g.fit(&all).map(|rooms| (g, rooms)));
        let rooms = match fits {
            Ok((g, rooms)) => {
                self.glass = Some(g);
                rooms.unwrap_or_default()
            }
            Err(e) => {
                tracing::debug!("the pointer goes over without a mark: {e:#}");
                vec![]
            }
        };
        let rooms = if rooms.is_empty() { all.iter().map(|&(x, y, w, h)| Room { x, y, w, h, dots: USUAL }).collect() } else { rooms };
        let lines: Vec<(u32, Edge)> = (1..).zip(wanted.iter().flat_map(|s| Edge::all(&rooms, *s))).collect();
        l.state = state;
        let not = l.edges.lines(&lines.iter().map(|(n, e)| (*n, line(e))).collect::<Vec<_>>(), state).await?;
        l.lines = lines.into_iter().filter(|(n, _)| !not.contains(n)).collect();
        if l.lines.is_empty() {
            bail!("the desktop watches none of these edges");
        }
        tracing::debug!(sides = ?wanted, "the desktop watches the edges");
        l.edges.on(true).await
    }

    /// The desktop tells nothing any more.
    fn lost(&mut self, may: May) {
        self.uncover();
        self.glow(None);
        (self.given, self.pushed, self.holds, self.line) = (None, None, Holds::Unknown, None);
        if let Some(a) = self.away.take() {
            a.end();
            (self.news)(News::Back(a.visit.id));
            self.loosen();
        }
        // It asks again for as long as somebody is there to go to.
        self.may(may);
    }

    async fn told(&mut self, t: Told) {
        tracing::trace!(?t, "the desktop says");
        match t {
            Told::Given(n, line, at) => self.given(n, line, at).await,
            // Not by us. Whoever sits here has got it back with the keys that GNOME has for it.
            Told::Taken(n) => {
                if self.given.as_ref().is_some_and(|g| g.n == n) {
                    tracing::debug!("the desktop has taken mouse and keyboard back");
                    self.given = None;
                    self.pushed = None;
                    self.come_back().await;
                    let may = if self.are_others().await { May::Asks } else { May::No };
                    self.anew(may).await;
                }
            }
            // That was us.
            Told::Off if self.changes && self.watched.is_some_and(|t| t.elapsed() < LATE) => {}
            Told::Off => self.anew(May::No).await,
            Told::Rooms => {
                if self.are_others().await {
                    self.anew(May::Asks).await;
                }
            }
            Told::Over => self.lost(May::No),
        }
    }

    /// The pointer has got to an edge.
    async fn given(&mut self, n: u32, line: u32, at: (f64, f64)) {
        let early = mem::take(&mut self.early);
        self.hit = Instant::now();
        let Some(l) = &self.line else { return };
        // Not every desktop says over which one.
        let Some(edge) = l.lines.get(&line).or_else(|| l.lines.values().min_by_key(|e| off(e, at) as i64)).copied() else {
            if l.edges.give_back(n, at).await.is_err() {
                self.lost(May::Asks);
            }
            return;
        };
        let mut g = Given::new(n, edge, at);
        // Nobody knows how long that took.
        self.push.gap();
        g.by(early.0, early.1, if early.2 > 0 { early.2 } else { ms(0, clock()) }, &mut self.push);
        self.given = Some(g);
        // Once the hand has slowed down a click comes next, and nothing is to lie there then.
        let is = |t: Option<Instant>, for_: Duration| t.is_some_and(|t| t.elapsed() < for_);
        let leads = self.now.contains(&edge.side) && !self.push.slows() && !is(self.back, ARRIVES) && !is(self.typed, TYPES);
        let can_look = self.glass.as_ref().is_some_and(|g| g.fine.is_some()) && self.blind.is_none_or(|n| n < BLIND);
        let (is_free, looks) = match self.holds {
            Holds::Unknown => (false, true),
            Holds::Looks(_) => (false, false),
            Holds::No(t) => (t.elapsed() < FREE, t.elapsed() >= FREE),
            Holds::Yes(t) => (false, t.elapsed() >= KNOWN),
        };
        if leads && (is_free || !can_look) {
            return;
        }
        if leads && looks {
            self.look();
        }
        self.give_back(None).await;
    }

    /// Puts the window along the edge, to see whether something holds the pointer.
    fn look(&mut self) {
        let Some(g) = &self.given else { return };
        match self.glass.as_ref().map(|glass| glass.cover(&g.edge)) {
            Some(Err(e)) => {
                tracing::debug!("nobody knows whether something holds the pointer: {e:#}");
                self.glass = None;
            }
            _ => self.holds = Holds::Looks(Instant::now()),
        }
    }

    /// The pointer is over that window, so nothing holds it.
    fn on(&mut self) {
        self.blind = None;
        if self.away.is_none() {
            if let Holds::Looks(t) = self.holds {
                tracing::trace!(after = ?t.elapsed(), "nothing holds the pointer");
            }
            self.holds = Holds::No(Instant::now());
            // Whoever clicks there means what is below.
            self.uncover();
        }
    }

    fn uncover(&mut self) {
        if let Some(Err(e)) = self.glass.as_ref().map(Glass::uncover) {
            tracing::debug!("{e:#}");
            self.glass = None;
        }
    }

    fn glow(&mut self, part: Option<f32>) {
        let Some(glass) = &mut self.glass else { return };
        glass.glow(self.given.as_ref().and_then(|g| Some((&g.edge, g.part(), part?))));
    }

    /// The desktop has mouse and keyboard again. `at`: where the pointer goes on, if not where it
    /// would be by now.
    async fn give_back(&mut self, at: Option<(i32, i32)>) {
        self.glow(None);
        self.pushed = None;
        let Some(g) = self.given.take() else { return };
        tracing::trace!(n = g.n, rests = ?g.last.elapsed(), "the desktop gets it back");
        // By the next time, something may hold it.
        if let Holds::No(_) = self.holds {
            self.holds = Holds::Unknown;
        }
        let (x, y) = at.unwrap_or_else(|| g.place());
        let Some(l) = &self.line else { return };
        if let Err(e) = l.edges.give_back(g.n, (x.into(), y.into())).await {
            // Then nobody here could use them any more. As this ends, the desktop has them again.
            tracing::warn!("the desktop does not take mouse and keyboard back: {e:#}");
            self.lost(May::Asks);
        }
    }

    fn go(&mut self, visit: Visit) {
        let (Some(_), Some(g)) = (self.pushed.take(), &self.given) else {
            // Whoever pushed has waited long enough, or was needed here.
            return (self.news)(News::Back(visit.id));
        };
        tracing::debug!(side = ?g.edge.side, "the pointer goes over");
        if let Some(k) = &mut self.keyboard {
            k.start(self.locked.0, self.locked.1);
            if let Some((held, latched, locked, layout)) = self.keys {
                k.told(held, latched, locked, layout);
            }
        }
        // Older desktops leave the pointer standing there.
        if let Some(glass) = &self.glass {
            let _ = glass.cover(&g.edge);
        }
        self.away = Some(Trip::start(visit, g.edge, g.part()));
        self.busy.now();
    }

    async fn come_back(&mut self) {
        let Some(a) = self.away.take() else { return };
        tracing::debug!("the pointer is back");
        self.back = Some(Instant::now());
        self.give_back(Some(a.end())).await;
        self.uncover();
        (self.news)(News::Back(a.visit.id));
        self.loosen();
    }

    async fn event(&mut self, e: EiEvent) {
        if self.away.is_some() {
            self.busy.now();
        }
        match e {
            EiEvent::SeatAdded(s) => {
                s.seat.bind_capabilities(DeviceCapability::Pointer | DeviceCapability::Button | DeviceCapability::Scroll | DeviceCapability::Keyboard);
                if let Some(Err(e)) = self.line.as_ref().map(|l| l.context.flush()) {
                    tracing::warn!("the desktop does not listen: {e}");
                }
            }
            EiEvent::DeviceAdded(d) => {
                if let Some(k) = d.device.keymap() {
                    let map = || -> Result<Keyboard> {
                        let mut b = vec![0; k.size as usize];
                        std::fs::File::from(k.fd.try_clone()?).read_exact_at(&mut b, 0)?;
                        Keyboard::from_text(&b)
                    };
                    self.keyboard = map().inspect_err(|e| tracing::warn!("no keyboard for other devices: {e:#}")).ok();
                }
            }
            EiEvent::DeviceStartEmulating(_) if self.given.is_none() => {
                self.early = (0.0, 0.0, 0);
                self.pressed.clear();
            }
            EiEvent::KeyboardModifiers(m) => {
                self.keys = Some((m.depressed, m.latched, m.locked, m.group));
                if self.away.is_some() && let Some(k) = &mut self.keyboard {
                    k.told(m.depressed, m.latched, m.locked, m.group);
                }
            }
            EiEvent::PointerMotion(m) => self.moved(m.dx, m.dy, ms(m.time, clock())).await,
            EiEvent::Button(b) => self.button(b.button, b.state == ButtonState::Press).await,
            EiEvent::ScrollDelta(s) => self.turned(s.dx / CLICK, s.dy / CLICK).await,
            EiEvent::ScrollDiscrete(s) => self.turned(s.discrete_dx as f32 / 120.0, s.discrete_dy as f32 / 120.0).await,
            EiEvent::KeyboardKey(k) => self.key(k.key, k.state == KeyState::Press).await,
            _ => {}
        }
    }

    async fn moved(&mut self, dx: f32, dy: f32, now: u32) {
        if let Some(a) = &mut self.away {
            if a.by(dx, dy) {
                self.come_back().await;
            }
            return;
        }
        let Some(g) = &mut self.given else {
            // The desktop has not said yet where that is.
            self.early = (self.early.0 + dx, self.early.1 + dy, now);
            return;
        };
        match g.by(dx, dy, now, &mut self.push) {
            Wants::Here => self.give_back(None).await,
            // It waits for the other device.
            _ if self.pushed.is_some() => {}
            Wants::Over => {
                let side = g.edge.side;
                self.pushed = Some(Instant::now());
                self.glow(Some(1.0));
                (self.news)(News::Pushed(side));
                // The other device takes longer to answer than this.
                if self.keys.is_none() {
                    self.locked = (keyboard::locked(), portal::layout().await);
                }
            }
            Wants::What => self.glow(Some(self.push.shown())),
        }
    }

    /// Something is done that is meant for a window here, and that is lost. The next one is not.
    async fn is_here(&mut self) -> bool {
        if self.away.is_none() {
            tracing::debug!(rests = ?self.given.as_ref().map(|g| g.last.elapsed()), "that was meant for something here");
            self.give_back(None).await;
        }
        self.away.is_none()
    }

    async fn button(&mut self, n: u32, down: bool) {
        if self.is_here().await {
            return;
        }
        let with = self.held();
        let Some(a) = &mut self.away else { return };
        let b = match n {
            0x110 => MouseButton::Left,
            0x111 => MouseButton::Right,
            0x112 => MouseButton::Middle,
            // Those at the side, back and forward.
            0x113 | 0x116 if down => return a.aside(true),
            0x114 | 0x115 if down => return a.aside(false),
            _ => return,
        };
        a.button(b, down, with);
    }

    async fn turned(&mut self, right: f32, down: f32) {
        if self.is_here().await || (right, down) == (0.0, 0.0) {
            return;
        }
        let with = self.held();
        if let Some(a) = &self.away {
            a.turn(right, down, with);
        }
    }

    async fn key(&mut self, n: u32, down: bool) {
        if down {
            self.pressed.insert(n);
        } else if !self.pressed.remove(&n) {
            self.stuck.push(n);
        }
        if self.is_here().await {
            if down {
                self.typed = Some(Instant::now());
            }
            return self.loosen();
        }
        // X11 counts them from 8.
        let stroke = self.keyboard.as_mut().and_then(|k| k.key(n + 8, down));
        if let (Some(a), Some(s)) = (&self.away, stroke)
            && a.stroke(s)
        {
            self.come_back().await;
        }
    }

    /// Nobody but whoever sits here can let go of such a key, by pressing it once more.
    fn loosen(&mut self) {
        if let Some(n) = self.stuck.first() {
            tracing::debug!(n, "the desktop has not seen a key let go");
            (self.news)(News::Stuck(keyboard::name(*n)));
            self.stuck.clear();
        }
    }

    /// The keys that are held, as `Msg::ScreenKey` says it.
    fn held(&self) -> u8 {
        self.keyboard.as_ref().map_or(0, |k| super::reach::held(k.held()))
    }
}

/// When something was done, in milliseconds, and not when it was heard of: on a busy computer a whole
/// throw comes at once, and then it would look like something else. GNOME says it in microseconds of
/// the clock that all programs have, KDE in milliseconds of it.
fn ms(said: u64, now: u64) -> u32 {
    let said = if said < now / 100 { said * 1000 } else { said };
    let known = now.abs_diff(said) < 30_000_000;
    ((if known { said } else { now }) / 1000) as u32
}

/// That clock, in microseconds.
pub(super) fn clock() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}

/// How far that place is from the edge.
fn off(e: &Edge, (x, y): (f64, f64)) -> f64 {
    let r = e.room;
    match e.side {
        Side::Left => (x - f64::from(r.x)).abs(),
        Side::Right => (x - f64::from(r.x + r.w)).abs(),
        Side::Above => (y - f64::from(r.y)).abs(),
        Side::Below => (y - f64::from(r.y + r.h)).abs(),
    }
}

/// From the first dot at an edge to the last one.
fn line(e: &Edge) -> [i32; 4] {
    let r = e.room;
    match e.side {
        Side::Left => [r.x, e.from, r.x, e.to - 1],
        Side::Right => [r.x + r.w, e.from, r.x + r.w, e.to - 1],
        Side::Above => [e.from, r.y, e.to - 1, r.y],
        Side::Below => [e.from, r.y + r.h, e.to - 1, r.y + r.h],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Room = Room { x: 0, y: 0, w: 1920, h: 1080, dots: 5.0 };

    fn given(side: Side, at: (f64, f64)) -> Given {
        Given::new(1, Edge::all(&[ONE], side)[0], at)
    }

    #[test]
    fn a_line_ends_with_the_last_dot() {
        let two = Room { x: 1920, y: 300, w: 1280, h: 1024, dots: 4.0 };
        let lines = |side| Edge::all(&[ONE, two], side).iter().map(line).collect::<Vec<_>>();
        assert_eq!(lines(Side::Right), [[1920, 0, 1920, 299], [3200, 300, 3200, 1323]]);
        assert_eq!(lines(Side::Above), [[0, 0, 1919, 0], [1920, 300, 3199, 300]]);
        assert_eq!(lines(Side::Below), [[0, 1080, 1919, 1080], [1920, 1324, 3199, 1324]]);
    }

    #[test]
    fn what_somebody_wants_there() {
        // On with it: after a while it is meant.
        let (mut g, mut p) = (given(Side::Right, (1920.0, 500.0)), Push::default());
        let all: Vec<Wants> = (0..30).map(|i| g.by(4.0, 0.0, 5000 + i * 8, &mut p)).collect();
        assert_eq!(all.iter().position(|w| *w == Wants::Over), Some(20), "{all:?}");
        assert!(all[..20].iter().all(|w| *w == Wants::What));
        // It was thrown there, and the hand slows down.
        let (mut g, mut p) = (given(Side::Right, (1920.0, 500.0)), Push::default());
        let n = (0..100).position(|i| g.by(40.0 * 0.8_f32.powi(i), 0.0, 5000 + i as u32 * 8, &mut p) != Wants::What);
        assert_eq!(n, Some(11));
        // Down along it: no push, however long it lasts, and the pointer has gone on meanwhile.
        let (mut g, mut p) = (given(Side::Right, (1920.0, 500.0)), Push::default());
        let n = (0..100).position(|i| g.by(1.0, 6.0, 5000 + i * 8, &mut p) == Wants::Here);
        assert_eq!((n, g.place()), (Some(1), (1915, 512)));
        // Back at once.
        let (mut g, mut p) = (given(Side::Left, (0.0, 500.0)), Push::default());
        assert_eq!(g.by(-2.0, 0.0, 5000, &mut p), Wants::What);
        assert_eq!(g.by(9.0, 0.0, 5008, &mut p), Wants::Here);
        assert_eq!(g.place(), (9, 500));
    }

    #[test]
    fn the_time_of_all_desktops() {
        let now = 86_400_000_000;
        assert_eq!(ms(now - 5000, now), 86_399_995);
        assert_eq!(ms(now / 1000 - 5, now), 86_399_995);
        // None, or that of another clock.
        assert_eq!((ms(0, now), ms(1_800_000_000_000_000, now)), (86_400_000, 86_400_000));
        assert!(clock() > 0);
    }

    #[test]
    fn it_goes_on_a_little_off_the_edge() {
        for (side, at, off) in [
            (Side::Right, (1920.0, 500.0), (1915, 500)),
            (Side::Left, (0.0, 500.0), (4, 500)),
            (Side::Above, (700.0, 0.0), (700, 4)),
            (Side::Below, (700.0, 1080.0), (700, 1075)),
        ] {
            let mut g = given(side, at);
            g.by(0.0, 0.0, 0, &mut Push::default());
            assert_eq!(g.place(), off);
        }
    }

    #[test]
    fn monitors_that_x11_programs_see_finer() {
        let room = |x, y, w, h, dots| Room { x, y, w, h, dots };
        // As they are.
        assert_eq!(fit(&[(0, 0, 1920, 1080)], &[ONE]), Some((1.0, vec![ONE])));
        // Twice as fine, and in another order.
        let here = [room(3840, 0, 2560, 1440, 10.0), room(0, 0, 3840, 2160, 12.0)];
        assert_eq!(fit(&[(0, 0, 1920, 1080), (1920, 0, 1280, 720)], &here), Some((2.0, vec![room(0, 0, 1920, 1080, 6.0), room(1920, 0, 1280, 720, 5.0)])));
        // Not the same ones.
        assert_eq!(fit(&[(0, 0, 1920, 1080)], &[room(0, 0, 1280, 1024, 4.0)]), None);
        assert_eq!((fit(&[], &[ONE]), fit(&[(0, 0, 1920, 1080)], &[])), (None, None));
    }
}
