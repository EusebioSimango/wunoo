//! Pointer and keyboard driven from other devices: by a phone that is a touchpad, and by whoever
//! sees this screen. Who really does it is in the part for each system.

use std::{
    sync::{Arc, mpsc::{self, RecvTimeoutError}},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use parking_lot::Mutex;
use tokio::runtime::Handle;
use wunoo_core::{MouseButton, Msg, SpecialKey, say};

use crate::{
    film::Area,
    system::{clipboard::Lent, input as system, portal::{self, Allowed}},
};

pub const SHIFT: u32 = 0xffe1;
/// Those that are held down while another one is pressed, see `Msg::ScreenKey`.
#[cfg(not(target_os = "macos"))]
const WITH: [(u8, u32); 4] = [(1, SHIFT), (2, 0xffe3), (4, 0xffe9), (8, 0xffeb)];
/// What others do with Ctrl, a Mac does with Command.
#[cfg(target_os = "macos")]
const WITH: [(u8, u32); 4] = [(1, SHIFT), (2, 0xffeb), (4, 0xffe9), (8, 0xffe3)];
/// Beside those of `Msg::ScreenKey`: they are held on a Mac, where 2 is Command and 8 is Control.
pub const MAC: u8 = 16;
/// Pixels of finger travel per wheel click.
const SCROLL_STEP: f32 = 18.0;
/// The same for a finger that pulls what it sees: about as far as programs move for a click, so
/// that it stays below the finger.
pub const PULL_STEP: f32 = 50.0;
/// More clicks at once were not meant.
const MOST_CLICKS: f32 = 28.0;

/// The desktop is only asked for pointer and keyboard while somebody uses them.
const UNUSED: Duration = Duration::from_secs(60);
/// Nobody wants to say no again and again.
const NOT_AGAIN: Duration = Duration::from_secs(60);
fn asks() -> String {
    say!("It has to be allowed on that computer first, which asks for it now")
}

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
    Gone,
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
    only_seen: Option<String>,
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
        let own = allowed.filter(|a| a.hands).map(|a| Remote::new(system::given(a, self.1.clone())));
        let _ = self.0.send(Do::Shown(Screen { id: id.into(), peer: peer.into(), area, n: None, own, only_seen }));
        Seat(self.0.clone(), id.into())
    }

    /// A device is out of reach.
    pub fn gone(&self) {
        let _ = self.0.send(Do::Gone);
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
        self.run_with(rx, system::everybody);
    }

    fn run_with(&mut self, rx: &mpsc::Receiver<Do>, mut everybody: impl FnMut(Lend) -> Result<Box<dyn Fake>>) {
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
            self.step(what, &mut everybody);
        }
    }

    fn step(&mut self, what: Do, everybody: impl FnOnce(Lend) -> Result<Box<dyn Fake>>) {
        match what {
            Do::Shown(s) => {
                let asked = matches!(self.common, Common::Asks);
                if let Some(why) = s.only_seen.clone() {
                    self.cannot(s.peer.clone(), why.into());
                }
                let usable = s.own.is_some() || s.only_seen.is_none() && match self.ready(&s.peer, everybody) {
                    Ok(r) => r.map(|r| r.fake.begin()).is_some(),
                    Err(e) => {
                        let why = format!("{e:#}");
                        tracing::info!("this screen can only be seen: {why}");
                        self.common = Common::Refused(Instant::now(), why);
                        false
                    }
                };
                if usable {
                    (self.news)(News::Usable { peer: s.peer.clone(), id: s.id.clone() });
                } else if s.is_common() {
                    // Others may have been told already, but not this one.
                    match &self.common {
                        Common::Asks if asked => self.cannot(s.peer.clone(), asks()),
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
            // It may be back soon, and still see the screen.
            Do::Gone => self.let_go(),
            Do::Msg(peer, msg) => self.msg(&peer, &msg, everybody),
            Do::Waits(peer) => {
                if matches!(self.common, Common::Asks) {
                    self.cannot(peer, asks());
                }
            }
            Do::Said(_, Ok(a)) => {
                self.common = Common::Ready(Remote::new(system::given(Arc::new(a), self.lend.clone())));
                // Those who came meanwhile wait for that.
                for s in self.screens.iter().filter(|s| s.is_common()) {
                    (self.news)(News::Usable { peer: s.peer.clone(), id: s.id.clone() });
                }
            }
            Do::Said(peer, Err(e)) => {
                if e.is::<portal::NoHands>()
                    && let Ok(fake) = everybody(self.lend.clone())
                {
                    self.common = Common::Ready(Remote::new(fake));
                    for s in self.screens.iter().filter(|s| s.is_common()) {
                        (self.news)(News::Usable { peer: s.peer.clone(), id: s.id.clone() });
                    }
                } else {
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
    fn ready(&mut self, peer: &str, everybody: impl FnOnce(Lend) -> Result<Box<dyn Fake>>) -> Result<Option<&mut Remote>> {
        let begin = match &self.common {
            Common::Nothing => true,
            Common::Refused(since, _) => since.elapsed() > NOT_AGAIN,
            _ => false,
        };
        if begin && portal::is_needed() && portal::has_hands() != Some(false) {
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
            self.common = Common::Ready(Remote::new(everybody(self.lend.clone())?));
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

    fn msg(&mut self, peer: &str, msg: &Msg, everybody: impl FnOnce(Lend) -> Result<Box<dyn Fake>>) {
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
            None => match self.ready(peer, everybody) {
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
        if let Some(why) = r.fake.refused() {
            self.cannot(peer.into(), why);
        }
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
pub trait Fake: Send {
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
    /// Why nothing came of it, for whoever tried. Once is enough.
    fn refused(&mut self) -> Option<String> {
        None
    }
}

/// What is held here for that, if somebody holds `with` there, see [`MAC`]. `key`: what is pressed with it.
fn here(with: u8, key: u32, mac: bool) -> u8 {
    let (from_mac, with) = (with & MAC != 0, with & 15);
    match (from_mac, mac) {
        // Control is Ctrl, too.
        (true, false) if with & 8 != 0 => with & !8 | 2,
        (false, true) if with & 2 != 0 => match key {
            // From one page to the next.
            0xff09 => with & !2 | 8,
            // By whole words.
            0xff08 | 0xff51 | 0xff53 | 0xffff => with & !2 | 4,
            _ => with,
        },
        _ => with,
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
        let with = here(with, 0, cfg!(target_os = "macos"));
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
                let with = here(*with, *key, cfg!(target_os = "macos"));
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
pub struct Steps(f32, f32);

impl Steps {
    pub fn add(&mut self, x: f32, y: f32) -> (i32, i32) {
        let (x, y) = (self.0 + x, self.1 + y);
        *self = Self(x.fract(), y.fract());
        (x as i32, y as i32)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_and_command_do_the_same() {
        let c = u32::from('c');
        // From others to a Mac, from a Mac to others, and from one Mac to another one.
        assert_eq!((here(2, c, true), here(2 | MAC, c, false), here(2 | MAC, c, true)), (2, 2, 2));
        assert_eq!((here(8 | MAC, c, false), here(8 | MAC, c, true), here(8, c, false)), (2, 8, 8));
        // Ctrl and Tab, and Ctrl and Left with Shift.
        assert_eq!((here(2, 0xff09, true), here(3, 0xff51, true), here(3, 0xff51, false)), (8, 5, 3));
        assert_eq!(here(2 | MAC, 0xff51, true), 2);
    }

    #[test]
    fn work_continues_after_portal_fallback() {
        struct Recording(Arc<Mutex<Vec<(f32, f32)>>>);
        impl Fake for Recording {
            fn to(&mut self, _: Area, _: f32, _: f32) -> Result<()> { Ok(()) }
            fn by(&mut self, dx: f32, dy: f32) -> Result<()> {
                self.0.lock().push((dx, dy));
                Ok(())
            }
            fn button(&mut self, _: MouseButton, _: bool) -> Result<()> { Ok(()) }
            fn wheel(&mut self, _: f32, _: f32, _: bool) -> Result<()> { Ok(()) }
            fn hold(&mut self, _: u32, _: bool) -> Result<()> { Ok(()) }
            fn stroke(&mut self, _: u32, _: &[u32]) -> Result<()> { Ok(()) }
        }

        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (tx, rx) = mpsc::channel();
        let (work_tx, _work_rx) = mpsc::channel();
        let (news_tx, news_rx) = mpsc::channel();
        let moves = Arc::new(Mutex::new(Vec::new()));
        let mut work = Work {
            tx: work_tx,
            news: move |n| drop(news_tx.send(n)),
            rt: rt.handle().clone(),
            lend: Arc::new(|_| None),
            common: Common::Asks,
            screens: vec![],
        };
        tx.send(Do::Shown(Screen {
            id: "s1".into(),
            peer: "phone".into(),
            area: Arc::new(Mutex::new((0, 0, 100, 100))),
            n: None,
            own: None,
            only_seen: None,
        })).unwrap();
        tx.send(Do::Said("phone".into(), Err(portal::NoHands.into()))).unwrap();
        tx.send(Do::Msg("phone".into(), Msg::PointerMove { dx: 3.0, dy: 4.0 })).unwrap();
        drop(tx);

        let recorded = moves.clone();
        work.run_with(&rx, move |_| Ok(Box::new(Recording(recorded.clone()))));

        assert!(news_rx.try_iter().any(|n| matches!(n, News::Usable { peer, id } if peer == "phone" && id == "s1")));
        assert_eq!(*moves.lock(), vec![(3.0, 4.0)]);
    }
}
