//! Pointer and keyboard driven from other devices: by a phone that is a touchpad, and by whoever
//! sees this screen. X11 does it for everybody, through XTEST, and with Wayland the desktop does
//! it for those that somebody has allowed to.

use std::{
    collections::HashMap,
    sync::{Arc, mpsc::{self, RecvTimeoutError}},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use parking_lot::Mutex;
use tokio::runtime::Handle;
use wunoo_core::{MouseButton, Msg, SpecialKey};
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{ConnectionExt as _, KEY_PRESS_EVENT, KEY_RELEASE_EVENT},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use super::{letters::Letters, loan::Lent, portal::{self, Allowed}, screen::Area};

const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const MOTION: u8 = 6;
const SHIFT: u32 = 0xffe1;
const INSERT: u32 = 0xff63;
/// Those that are held down while another one is pressed, see `Msg::ScreenKey`.
const WITH: [(u8, u32); 4] = [(1, SHIFT), (2, 0xffe3), (4, 0xffe9), (8, 0xffeb)];
/// Pixels of finger travel per wheel click.
const SCROLL_STEP: f32 = 18.0;
/// The same for a finger that pulls what it sees: about as far as programs move for a click, so
/// that it stays below the finger.
const PULL_STEP: f32 = 50.0;
/// More clicks at once were not meant.
const MOST_CLICKS: f32 = 28.0;

/// The desktop is only asked for pointer and keyboard while somebody uses them.
const UNUSED: Duration = Duration::from_secs(60);
/// Nobody wants to say no again and again.
const NOT_AGAIN: Duration = Duration::from_secs(60);
const ASKS: &str = "It has to be allowed on that computer first, which asks for it now";

/// What other devices do here. It has a thread of its own: nothing else that goes on in this app
/// may keep it waiting.
#[derive(Clone)]
pub struct Hands(mpsc::Sender<Do>, Lend);

/// Puts a text where it can be pasted from, for a moment, if that is possible.
pub type Lend = Arc<dyn Fn(&str) -> Option<Lent> + Send + Sync>;

enum Do {
    Msg(String, Msg),
    Shown(Screen),
    Hidden(String),
    Gone(String),
    /// Somebody at this computer has to say yes first.
    Waits(String),
    /// What came of that.
    Said(String, Result<Allowed>),
}

/// One that is seen by another device.
struct Screen {
    id: String,
    peer: String,
    area: Arc<Mutex<Area>>,
    /// Of the latest place.
    n: Option<u32>,
    /// Pointer and keyboard that were allowed together with it.
    own: Option<Remote>,
    /// Why it can only be seen.
    only_seen: Option<&'static str>,
}

impl Screen {
    /// Whoever uses it does so with what is there for everybody.
    fn is_common(&self) -> bool {
        self.own.is_none() && self.only_seen.is_none()
    }

    fn is_late(&mut self, n: u32) -> bool {
        let late = self.n.is_some_and(|l| n.wrapping_sub(l) as i32 <= 0);
        if !late {
            self.n = Some(n);
        }
        late
    }
}

pub enum News {
    /// The screen `id` can be used by those who see it.
    Usable { peer: String, id: String },
    Cannot { peer: String, why: String },
}

/// As long as this is there, whoever sees the screen can also use it.
pub struct Seat(mpsc::Sender<Do>, String);

impl Drop for Seat {
    fn drop(&mut self) {
        let _ = self.0.send(Do::Hidden(std::mem::take(&mut self.1)));
    }
}

impl Hands {
    pub fn new(rt: Handle, lend: Lend, news: impl Fn(News) + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let me = Self(tx.clone(), lend.clone());
        thread::Builder::new().name("hands".into()).spawn(move || Work { tx, news, rt, lend, common: Common::Nothing, screens: vec![] }.run(&rx))?;
        Ok(me)
    }

    /// Whether this is for them, and not for the rest of the app.
    pub fn take(&self, peer: &str, msg: &Msg) -> bool {
        let mine = msg.used_screen().is_some()
            || matches!(
                msg,
                Msg::PointerMove { .. } | Msg::PointerButton { .. } | Msg::Scroll { .. } | Msg::TypeText { .. } | Msg::KeyPress { .. }
            );
        if mine {
            let _ = self.0.send(Do::Msg(peer.into(), msg.clone()));
        }
        mine
    }

    /// `peer` sees that part of the screen. `allowed`: what the desktop gave away for it.
    pub fn shown(&self, peer: &str, id: &str, area: Arc<Mutex<Area>>, allowed: Option<Arc<Allowed>>) -> Seat {
        let only_seen = allowed.as_ref().and_then(|a| a.only_seen());
        let own = allowed.filter(|a| a.hands).map(|a| Remote::new(Box::new(Desktop::new(a, self.1.clone()))));
        let _ = self.0.send(Do::Shown(Screen { id: id.into(), peer: peer.into(), area, n: None, own, only_seen }));
        Seat(self.0.clone(), id.into())
    }

    pub fn gone(&self, peer: &str) {
        let _ = self.0.send(Do::Gone(peer.into()));
    }
}

/// Pointer and keyboard for whoever does not have their own.
enum Common {
    Nothing,
    Ready(Remote),
    /// Somebody at this computer is asked.
    Asks,
    /// When, and in which words.
    Refused(Instant, String),
}

struct Work<F> {
    tx: mpsc::Sender<Do>,
    news: F,
    rt: Handle,
    lend: Lend,
    common: Common,
    screens: Vec<Screen>,
}

impl<F: Fn(News)> Work<F> {
    fn run(mut self, rx: &mpsc::Receiver<Do>) {
        loop {
            let what = match rx.recv_timeout(UNUSED) {
                Ok(w) => w,
                Err(RecvTimeoutError::Timeout) => {
                    let used = self.screens.iter().any(Screen::is_common);
                    if portal::is_needed() && !used && matches!(self.common, Common::Ready(_)) {
                        self.common = Common::Nothing;
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            match what {
                Do::Shown(s) => {
                    let asked = matches!(self.common, Common::Asks);
                    if let Some(why) = s.only_seen {
                        self.cannot(s.peer.clone(), why.into());
                    }
                    let usable = s.own.is_some() || s.only_seen.is_none() && match self.ready(&s.peer) {
                        Ok(r) => r.map(|r| r.fake.begin()).is_some(),
                        Err(e) => {
                            tracing::info!("this screen can only be seen: {e:#}");
                            false
                        }
                    };
                    if usable {
                        (self.news)(News::Usable { peer: s.peer.clone(), id: s.id.clone() });
                    } else if s.is_common() {
                        // Others may have been told already, but not this one.
                        match &self.common {
                            Common::Asks if asked => self.cannot(s.peer.clone(), ASKS.into()),
                            Common::Refused(_, why) => self.cannot(s.peer.clone(), why.clone()),
                            _ => {}
                        }
                    }
                    self.screens.push(s);
                }
                Do::Hidden(id) => {
                    self.let_go();
                    self.screens.retain(|s| s.id != id);
                }
                Do::Gone(peer) => {
                    self.let_go();
                    self.screens.retain(|s| s.peer != peer);
                }
                Do::Msg(peer, msg) => self.msg(&peer, &msg),
                Do::Waits(peer) => {
                    if matches!(self.common, Common::Asks) {
                        self.cannot(peer, ASKS.into());
                    }
                }
                Do::Said(_, Ok(a)) => {
                    self.common = Common::Ready(Remote::new(Box::new(Desktop::new(Arc::new(a), self.lend.clone()))));
                    // Those who came meanwhile wait for that.
                    for s in self.screens.iter().filter(|s| s.is_common()) {
                        (self.news)(News::Usable { peer: s.peer.clone(), id: s.id.clone() });
                    }
                }
                Do::Said(peer, Err(e)) => {
                    let why = format!("{e:#}");
                    self.common = Common::Refused(Instant::now(), why.clone());
                    self.cannot(peer, why);
                }
            }
        }
    }

    fn cannot(&self, peer: String, why: String) {
        (self.news)(News::Cannot { peer, why });
    }

    /// What everybody uses. None if it is not to be had now.
    fn ready(&mut self, peer: &str) -> Result<Option<&mut Remote>> {
        let begin = match &self.common {
            Common::Nothing => true,
            Common::Refused(since, _) => since.elapsed() > NOT_AGAIN,
            _ => false,
        };
        if begin && portal::is_needed() {
            let (tx, peer) = (self.tx.clone(), peer.to_string());
            self.rt.spawn(async move {
                let mut asks = std::pin::pin!(portal::hands());
                let r = match tokio::time::timeout(Duration::from_secs(1), &mut asks).await {
                    Ok(r) => r,
                    Err(_) => {
                        let _ = tx.send(Do::Waits(peer.clone()));
                        asks.await
                    }
                };
                let _ = tx.send(Do::Said(peer, r));
            });
            self.common = Common::Asks;
        } else if begin {
            self.common = Common::Ready(Remote::new(Box::new(Display::new()?)));
        }
        Ok(if let Common::Ready(r) = &mut self.common { Some(r) } else { None })
    }

    /// Whoever held a button down no longer can.
    fn let_go(&mut self) {
        let common = if let Common::Ready(r) = &mut self.common { Some(r) } else { None };
        for r in self.screens.iter_mut().filter_map(|s| s.own.as_mut()).chain(common) {
            if let Err(e) = r.let_go() {
                tracing::warn!("a button may still be held down: {e:#}");
            }
        }
    }

    fn msg(&mut self, peer: &str, msg: &Msg) {
        let (mut i, mut area) = (None, None);
        if let Some(id) = msg.used_screen() {
            // Otherwise it is no longer shown there.
            let Some(at) = self.screens.iter().position(|s| s.id == id && s.peer == peer && s.only_seen.is_none()) else { return };
            let s = &mut self.screens[at];
            let late = match msg {
                Msg::ScreenMove { n, .. } | Msg::ScreenTouch { n, .. } => s.is_late(*n),
                _ => false,
            };
            // A touch counts all the same, and at its own place.
            if late && matches!(msg, Msg::ScreenMove { .. }) {
                return;
            }
            area = Some(*s.area.lock());
            i = s.own.is_some().then_some(at);
        } else if portal::is_needed() {
            // Whatever was allowed for a screen is good for this, too.
            i = self.screens.iter().position(|s| s.own.is_some());
        }
        let r = match i {
            Some(i) => self.screens[i].own.as_mut(),
            None => match self.ready(peer) {
                Ok(r) => r,
                Err(e) => {
                    // Once per gesture, not once per pixel.
                    if !matches!(msg, Msg::PointerMove { .. } | Msg::Scroll { .. } | Msg::ScreenMove { .. } | Msg::ScreenPull { .. } | Msg::ScreenWheel { .. }) {
                        self.cannot(peer.into(), format!("{e:#}"));
                    }
                    return;
                }
            },
        };
        let Some(r) = r else { return };
        let done = match area {
            Some(a) => r.on_screen(msg, a),
            None => r.apply(msg),
        };
        if let Err(e) = done {
            tracing::warn!("cannot use this computer from another device: {e:#}");
            match i {
                Some(i) => self.screens[i].own = None,
                None => self.common = Common::Nothing,
            }
        }
    }
}

/// Who really does it.
trait Fake: Send {
    /// Somebody begins to use it. Until now the pointer may have been moved by others.
    fn begin(&mut self) {}
    /// Moves the pointer to a place on that part of the screen.
    fn to(&mut self, area: Area, x: f32, y: f32) -> Result<()>;
    fn by(&mut self, dx: f32, dy: f32) -> Result<()>;
    fn button(&mut self, button: MouseButton, down: bool) -> Result<()>;
    /// Turns the wheel by so many clicks. `fingers`: somebody pulls at what is there.
    fn wheel(&mut self, right: f32, down: f32, fingers: bool) -> Result<()>;
    /// A key that is held while something else happens.
    fn hold(&mut self, sym: u32, down: bool) -> Result<()>;
    /// One stroke of `sym`, with others held down.
    fn stroke(&mut self, sym: u32, with: &[u32]) -> Result<()>;
    fn text(&mut self, text: &str) -> Result<()> {
        text.chars().try_for_each(|c| self.stroke(keysym(c), &[]))
    }
    /// All of it is to happen now.
    fn done(&mut self) -> Result<()> {
        Ok(())
    }
}

struct Remote {
    fake: Box<dyn Fake>,
    /// Buttons that are down.
    held: Vec<MouseButton>,
    /// Keys that are held together with them, see [`WITH`].
    with: u8,
}

impl Remote {
    fn new(fake: Box<dyn Fake>) -> Self {
        Self { fake, held: vec![], with: 0 }
    }

    /// `with`: keys that are held while something is clicked or pulled, until it is let go.
    fn button(&mut self, button: MouseButton, down: bool, with: u8) -> Result<()> {
        if down && self.held.is_empty() {
            self.hold(with)?;
        }
        self.held.retain(|h| *h != button);
        if down {
            self.held.push(button);
        }
        self.fake.button(button, down)?;
        if self.held.is_empty() { self.hold(0) } else { Ok(()) }
    }

    /// Those keys are down from now on, and no others.
    fn hold(&mut self, with: u8) -> Result<()> {
        let before = std::mem::replace(&mut self.with, with);
        for (bit, sym) in WITH {
            if (before ^ with) & bit != 0 {
                self.fake.hold(sym, with & bit != 0)?;
            }
        }
        Ok(())
    }

    fn let_go(&mut self) -> Result<()> {
        for b in std::mem::take(&mut self.held) {
            self.fake.button(b, false)?;
        }
        self.hold(0)?;
        self.fake.done()
    }

    /// Fingers move content: dragging up scrolls down.
    fn pull(&mut self, dx: f32, dy: f32, fingers: bool) -> Result<()> {
        let most = |v: f32| (-v).clamp(-MOST_CLICKS, MOST_CLICKS);
        self.fake.wheel(most(dx), most(dy), fingers)
    }

    fn text(&mut self, text: &str) -> Result<()> {
        let end = text.char_indices().nth(4000).map_or(text.len(), |(i, _)| i);
        self.fake.text(&text[..end])
    }

    /// What whoever sees the screen does there. `area` is the part that they see.
    fn on_screen(&mut self, msg: &Msg, area: Area) -> Result<()> {
        match msg {
            Msg::ScreenMove { x, y, .. } => self.fake.to(area, *x, *y)?,
            Msg::ScreenTouch { x, y, button, down, with, .. } => {
                self.fake.to(area, *x, *y)?;
                self.button(*button, *down, *with)?;
            }
            Msg::ScreenPull { x, y, dx, dy, .. } if dx.is_finite() && dy.is_finite() => {
                self.fake.to(area, *x, *y)?;
                let by = |d: f32, size: u16| d * f32::from(size) / PULL_STEP;
                self.pull(by(*dx, area.2), by(*dy, area.3), true)?;
            }
            Msg::ScreenWheel { x, y, dx, dy, with, .. } if dx.is_finite() && dy.is_finite() => {
                self.fake.to(area, *x, *y)?;
                let before = self.with;
                self.hold(*with)?;
                self.pull(*dx, *dy, false)?;
                self.hold(before)?;
            }
            Msg::ScreenType { text, .. } => self.text(text)?,
            Msg::ScreenKey { key, with, .. } => {
                let with: Vec<u32> = WITH.iter().filter(|(bit, _)| with & bit != 0).map(|(_, s)| *s).collect();
                self.fake.stroke(*key, &with)?;
            }
            _ => {}
        }
        self.fake.done()
    }

    /// What a phone does that is a touchpad and a keyboard.
    fn apply(&mut self, msg: &Msg) -> Result<()> {
        match msg {
            Msg::PointerMove { dx, dy } if dx.is_finite() && dy.is_finite() => self.fake.by(*dx, *dy)?,
            Msg::PointerButton { button, down } => self.button(*button, *down, 0)?,
            Msg::Scroll { dx, dy } if dx.is_finite() && dy.is_finite() => self.pull(dx / SCROLL_STEP, dy / SCROLL_STEP, true)?,
            Msg::TypeText { text } => self.text(text)?,
            Msg::KeyPress { key } => self.fake.stroke(
                match key {
                    SpecialKey::Backspace => 0xff08,
                    SpecialKey::Tab => 0xff09,
                    SpecialKey::Enter => 0xff0d,
                    SpecialKey::Escape => 0xff1b,
                    SpecialKey::Left => 0xff51,
                    SpecialKey::Up => 0xff52,
                    SpecialKey::Right => 0xff53,
                    SpecialKey::Down => 0xff54,
                    SpecialKey::VolumeDown => 0x1008_ff11,
                    SpecialKey::VolumeUp => 0x1008_ff13,
                    SpecialKey::F5 => 0xffc2,
                },
                &[],
            )?,
            _ => {}
        }
        self.fake.done()
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        let _ = self.let_go();
    }
}

/// Whole steps out of small ones, the rest of which is kept, or slow movements would never add
/// up to one.
#[derive(Default)]
struct Steps(f32, f32);

impl Steps {
    fn add(&mut self, x: f32, y: f32) -> (i32, i32) {
        let (x, y) = (self.0 + x, self.1 + y);
        *self = Self(x.fract(), y.fract());
        (x as i32, y as i32)
    }
}

/// X11 does it for everybody.
struct Display {
    conn: RustConnection,
    root: u32,
    /// keysym -> (keycode, needs shift)
    keys: HashMap<u32, (u8, bool)>,
    /// A keycode without symbols, borrowed for characters not on the layout.
    spare: Option<(u8, u8)>,
    borrowed: Option<u32>,
    moves: Steps,
    clicks: Steps,
}

impl Display {
    fn new() -> Result<Self> {
        let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
        conn.xtest_get_version(2, 2)?.reply().context("XTEST is not available")?;
        let root = conn.setup().roots[screen].root;
        let (min, max) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let map = conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        let per = map.keysyms_per_keycode as usize;
        let mut keys = HashMap::new();
        let mut spare = None;
        for (i, syms) in map.keysyms.chunks(per).enumerate() {
            let code = min + i as u8;
            if syms.iter().all(|s| *s == 0) {
                spare = Some((code, map.keysyms_per_keycode));
            }
            for (level, s) in syms.iter().take(2).enumerate().filter(|(_, s)| **s != 0) {
                keys.entry(*s).or_insert((code, level == 1));
            }
        }
        Ok(Self { conn, root, keys, spare, borrowed: None, moves: Steps::default(), clicks: Steps::default() })
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.conn.xtest_fake_input(kind, detail, 0, self.root, x, y, 0)?;
        Ok(())
    }

    fn click(&self, button: u8, times: u32) -> Result<()> {
        for _ in 0..times {
            self.fake(BUTTON_PRESS, button, 0, 0)?;
            self.fake(BUTTON_RELEASE, button, 0, 0)?;
        }
        Ok(())
    }

    fn key(&mut self, sym: u32) -> Result<()> {
        let (code, shift) = match self.keys.get(&sym) {
            Some(k) => *k,
            None => {
                let Some((code, per)) = self.spare else { return Ok(()) };
                if self.borrowed != Some(sym) {
                    let syms = vec![sym; per as usize];
                    self.conn.change_keyboard_mapping(1, code, per, &syms)?;
                    self.conn.flush()?;
                    // Applications need a moment to notice the new layout.
                    thread::sleep(Duration::from_millis(25));
                    self.borrowed = Some(sym);
                }
                (code, false)
            }
        };
        let shift = shift.then(|| self.keys.get(&SHIFT)).flatten().map(|k| k.0);
        if let Some(s) = shift {
            self.fake(KEY_PRESS_EVENT, s, 0, 0)?;
        }
        self.fake(KEY_PRESS_EVENT, code, 0, 0)?;
        self.fake(KEY_RELEASE_EVENT, code, 0, 0)?;
        if let Some(s) = shift {
            self.fake(KEY_RELEASE_EVENT, s, 0, 0)?;
        }
        Ok(())
    }
}

impl Fake for Display {
    fn to(&mut self, (left, top, wide, high): Area, x: f32, y: f32) -> Result<()> {
        let at = |v: f32, from: i16, size: u16| from + (v.clamp(0.0, 1.0) * f32::from(size)).min(f32::from(size) - 1.0) as i16;
        // 0 says that this is a place and not a way to go.
        self.fake(MOTION, 0, at(x, left, wide), at(y, top, high))
    }

    fn by(&mut self, dx: f32, dy: f32) -> Result<()> {
        let (x, y) = self.moves.add(dx, dy);
        self.fake(MOTION, 1, x as i16, y as i16)
    }

    fn button(&mut self, button: MouseButton, down: bool) -> Result<()> {
        let b = match button {
            MouseButton::Left => 1,
            MouseButton::Middle => 2,
            MouseButton::Right => 3,
        };
        self.fake(if down { BUTTON_PRESS } else { BUTTON_RELEASE }, b, 0, 0)
    }

    fn wheel(&mut self, right: f32, down: f32, _: bool) -> Result<()> {
        let (x, y) = self.clicks.add(right, down);
        self.click(if y > 0 { 5 } else { 4 }, y.unsigned_abs())?;
        self.click(if x > 0 { 7 } else { 6 }, x.unsigned_abs())
    }

    fn hold(&mut self, sym: u32, down: bool) -> Result<()> {
        let Some((code, _)) = self.keys.get(&sym) else { return Ok(()) };
        self.fake(if down { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT }, *code, 0, 0)
    }

    fn stroke(&mut self, sym: u32, with: &[u32]) -> Result<()> {
        let held: Vec<u8> = with.iter().filter_map(|s| Some(self.keys.get(s)?.0)).collect();
        for k in &held {
            self.fake(KEY_PRESS_EVENT, *k, 0, 0)?;
        }
        let r = self.key(sym);
        for k in held.iter().rev() {
            self.fake(KEY_RELEASE_EVENT, *k, 0, 0)?;
        }
        r
    }

    fn done(&mut self) -> Result<()> {
        self.conn.flush()?;
        Ok(())
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        if let (Some(_), Some((code, per))) = (self.borrowed, self.spare) {
            let _ = self.conn.change_keyboard_mapping(1, code, per, &vec![0; per as usize]);
            let _ = self.conn.flush();
        }
    }
}

/// With Wayland the desktop does it.
struct Desktop {
    allowed: Arc<Allowed>,
    /// Where the pointer was put last, if the desktop only takes movements, and no places.
    at: Option<(f32, f32)>,
    clicks: Steps,
    letters: Letters,
    lend: Lend,
}

impl Desktop {
    fn new(allowed: Arc<Allowed>, lend: Lend) -> Self {
        Self { allowed, at: None, clicks: Steps::default(), letters: Letters::default(), lend }
    }
}

impl Fake for Desktop {
    fn begin(&mut self) {
        self.at = None;
    }

    fn to(&mut self, (.., wide, high): Area, x: f32, y: f32) -> Result<()> {
        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        if self.allowed.monitor.is_some() {
            return self.allowed.move_to((wide, high), x, y);
        }
        let (w, h) = (f32::from(wide), f32::from(high));
        let from = match self.at {
            Some(p) => p,
            // Nobody says where it is. From a corner the way is known.
            None => {
                let (way, at) = super::reach::known_place()?;
                way.into_iter().try_for_each(|(dx, dy)| self.allowed.move_by(dx.into(), dy.into()))?;
                (at.0 as f32, at.1 as f32)
            }
        };
        self.at = Some((x * w, y * h));
        // At an edge it goes on, and the desktop holds it there: so it stays right, even if
        // somebody has touched the mouse there meanwhile.
        let more = |v: f32, size: f32| if v <= 0.0 { -size } else if v >= 1.0 { size } else { 0.0 };
        self.allowed.move_by((x * w - from.0 + more(x, w)).into(), (y * h - from.1 + more(y, h)).into())
    }

    fn by(&mut self, dx: f32, dy: f32) -> Result<()> {
        self.allowed.move_by(dx.into(), dy.into())
    }

    fn button(&mut self, button: MouseButton, down: bool) -> Result<()> {
        let b = match button {
            MouseButton::Left => portal::LEFT,
            MouseButton::Middle => portal::MIDDLE,
            MouseButton::Right => portal::RIGHT,
        };
        self.allowed.button(b, down)
    }

    fn wheel(&mut self, right: f32, down: f32, fingers: bool) -> Result<()> {
        if fingers {
            return self.allowed.scroll((right * PULL_STEP).into(), (down * PULL_STEP).into());
        }
        let (x, y) = self.clicks.add(right, down);
        for (across, n) in [(false, y), (true, x)] {
            if n != 0 {
                self.allowed.wheel(across, n)?;
            }
        }
        Ok(())
    }

    fn hold(&mut self, sym: u32, down: bool) -> Result<()> {
        self.allowed.key(sym, down)
    }

    fn stroke(&mut self, sym: u32, with: &[u32]) -> Result<()> {
        for k in with {
            self.allowed.key(*k, true)?;
        }
        for s in self.letters.strokes(sym) {
            self.allowed.key(s, true)?;
            self.allowed.key(s, false)?;
        }
        with.iter().rev().try_for_each(|k| self.allowed.key(*k, false))
    }

    fn text(&mut self, text: &str) -> Result<()> {
        // What the keyboard does not have, such as 👍, would be lost. Shift and Insert paste it in
        // more programs than Ctrl and V do.
        if !self.letters.can(text)
            && let Some(lent) = (self.lend)(text)
        {
            self.stroke(INSERT, &[SHIFT])?;
            lent.wait();
            return Ok(());
        }
        text.chars().try_for_each(|c| self.stroke(keysym(c), &[]))
    }
}

/// The number that X11 has for a character, or for the key that makes it.
pub fn keysym(c: char) -> u32 {
    match c {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        c if (' '..='~').contains(&c) || ('\u{a0}'..='\u{ff}').contains(&c) => c as u32,
        c => 0x0100_0000 | c as u32,
    }
}
