//! Pointer and keyboard driven from other devices, through XTEST: by a phone that is a touchpad,
//! and by whoever sees this screen.

use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
    thread,
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use wunoo_core::{MouseButton, Msg, SpecialKey};
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{ConnectionExt as _, KEY_PRESS_EVENT, KEY_RELEASE_EVENT},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use super::screen::Area;

const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const MOTION: u8 = 6;
const SHIFT: u32 = 0xffe1;
/// Those that are held down while another one is pressed, see `Msg::ScreenKey`.
const WITH: [(u8, u32); 4] = [(1, SHIFT), (2, 0xffe3), (4, 0xffe9), (8, 0xffeb)];
/// Pixels of finger travel per wheel click.
const SCROLL_STEP: f32 = 18.0;
/// The same for a finger that pulls what it sees: about as far as programs move for a click, so
/// that it stays below the finger.
const PULL_STEP: f32 = 50.0;

/// What other devices do here. It has a thread of its own: nothing else that goes on in this app
/// may keep it waiting.
#[derive(Clone)]
pub struct Hands(mpsc::Sender<Do>);

enum Do {
    Msg(String, Msg),
    Shown(Screen),
    Hidden(String),
    Gone(String),
}

/// One that is seen by another device.
struct Screen {
    id: String,
    peer: String,
    area: Arc<Mutex<Area>>,
    /// Of the latest place.
    n: Option<u32>,
}

impl Screen {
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
    pub fn new(news: impl Fn(News) + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new().name("hands".into()).spawn(move || work(&rx, &news))?;
        Ok(Self(tx))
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

    /// `peer` sees that part of the screen.
    pub fn shown(&self, peer: &str, id: &str, area: Arc<Mutex<Area>>) -> Seat {
        let _ = self.0.send(Do::Shown(Screen { id: id.into(), peer: peer.into(), area, n: None }));
        Seat(self.0.clone(), id.into())
    }

    pub fn gone(&self, peer: &str) {
        let _ = self.0.send(Do::Gone(peer.into()));
    }
}

fn work(rx: &mpsc::Receiver<Do>, news: &impl Fn(News)) {
    let mut remote: Option<Remote> = None;
    let mut screens: Vec<Screen> = vec![];
    let ready = |r: &mut Option<Remote>| {
        if r.is_none() {
            *r = Some(Remote::new()?);
        }
        anyhow::Ok(())
    };
    while let Ok(what) = rx.recv() {
        let r = match what {
            Do::Shown(s) => {
                let r = ready(&mut remote);
                match &r {
                    Ok(()) => news(News::Usable { peer: s.peer.clone(), id: s.id.clone() }),
                    Err(e) => tracing::info!("this screen can only be seen: {e:#}"),
                }
                screens.push(s);
                Ok(())
            }
            Do::Hidden(id) => {
                screens.retain(|s| s.id != id);
                remote.iter_mut().try_for_each(Remote::let_go)
            }
            Do::Gone(peer) => {
                screens.retain(|s| s.peer != peer);
                remote.iter_mut().try_for_each(Remote::let_go)
            }
            Do::Msg(peer, msg) => {
                let screen = msg.used_screen().map(|id| screens.iter_mut().find(|s| s.id == id && s.peer == peer));
                if screen.as_ref().is_some_and(Option::is_none) {
                    // It is no longer shown there.
                    continue;
                }
                if let Err(e) = ready(&mut remote) {
                    // Once per gesture, not once per pixel.
                    if !matches!(msg, Msg::PointerMove { .. } | Msg::Scroll { .. } | Msg::ScreenMove { .. } | Msg::ScreenPull { .. } | Msg::ScreenWheel { .. }) {
                        news(News::Cannot { peer, why: format!("{e:#}") });
                    }
                    continue;
                }
                let Some(r) = &mut remote else { continue };
                match screen.flatten() {
                    Some(s) => {
                        let late = match msg {
                            Msg::ScreenMove { n, .. } | Msg::ScreenTouch { n, .. } => s.is_late(n),
                            _ => false,
                        };
                        // A touch counts all the same, and at its own place.
                        if late && matches!(msg, Msg::ScreenMove { .. }) { Ok(()) } else { r.on_screen(&msg, *s.area.lock()) }
                    }
                    None => r.apply(&msg),
                }
            }
        };
        if let Err(e) = r {
            tracing::warn!("cannot use this computer from another device: {e:#}");
            remote = None;
        }
    }
}

struct Remote {
    conn: RustConnection,
    root: u32,
    /// keysym -> (keycode, needs shift)
    keys: HashMap<u32, (u8, bool)>,
    /// A keycode without symbols, borrowed for characters not on the layout.
    spare: Option<(u8, u8)>,
    borrowed: Option<u32>,
    rest: (f32, f32),
    scroll: (f32, f32),
    /// Buttons that are down.
    held: Vec<u8>,
}

impl Remote {
    fn new() -> Result<Self> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
            bail!("controlling the pointer is not possible on Wayland yet");
        }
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
        Ok(Self { conn, root, keys, spare, borrowed: None, rest: (0.0, 0.0), scroll: (0.0, 0.0), held: vec![] })
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.conn.xtest_fake_input(kind, detail, 0, self.root, x, y, 0)?;
        Ok(())
    }

    /// Moves the pointer to a place on that part of the screen.
    fn to(&self, (left, top, wide, high): Area, x: f32, y: f32) -> Result<()> {
        let at = |v: f32, from: i16, size: u16| from + (v.clamp(0.0, 1.0) * f32::from(size)).min(f32::from(size) - 1.0) as i16;
        // 0 says that this is a place and not a way to go.
        self.fake(MOTION, 0, at(x, left, wide), at(y, top, high))
    }

    fn button(&mut self, button: MouseButton, down: bool) -> Result<()> {
        let b = match button {
            MouseButton::Left => 1,
            MouseButton::Middle => 2,
            MouseButton::Right => 3,
        };
        self.held.retain(|h| *h != b);
        if down {
            self.held.push(b);
        }
        self.fake(if down { BUTTON_PRESS } else { BUTTON_RELEASE }, b, 0, 0)
    }

    /// Whoever held a button down no longer can.
    fn let_go(&mut self) -> Result<()> {
        for b in std::mem::take(&mut self.held) {
            self.fake(BUTTON_RELEASE, b, 0, 0)?;
        }
        self.conn.flush()?;
        Ok(())
    }

    /// Turns the wheel. Fingers move content: dragging up scrolls down.
    fn wheel(&mut self, dx: f32, dy: f32) -> Result<()> {
        self.scroll.0 += dx.clamp(-500.0, 500.0);
        self.scroll.1 += dy.clamp(-500.0, 500.0);
        while self.scroll.1.abs() >= SCROLL_STEP {
            self.click(if self.scroll.1 < 0.0 { 5 } else { 4 })?;
            self.scroll.1 -= SCROLL_STEP * self.scroll.1.signum();
        }
        while self.scroll.0.abs() >= SCROLL_STEP {
            self.click(if self.scroll.0 < 0.0 { 7 } else { 6 })?;
            self.scroll.0 -= SCROLL_STEP * self.scroll.0.signum();
        }
        Ok(())
    }

    fn click(&self, button: u8) -> Result<()> {
        self.fake(BUTTON_PRESS, button, 0, 0)?;
        self.fake(BUTTON_RELEASE, button, 0, 0)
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
                    std::thread::sleep(std::time::Duration::from_millis(25));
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

    fn text(&mut self, text: &str) -> Result<()> {
        for c in text.chars().take(4000) {
            self.key(keysym(c))?;
        }
        Ok(())
    }

    /// One stroke of `sym`, with others held down.
    fn stroke(&mut self, sym: u32, with: u8) -> Result<()> {
        let held: Vec<u8> = WITH.iter().filter(|(bit, _)| with & bit != 0).filter_map(|(_, s)| Some(self.keys.get(s)?.0)).collect();
        for k in &held {
            self.fake(KEY_PRESS_EVENT, *k, 0, 0)?;
        }
        let r = self.key(sym);
        for k in held.iter().rev() {
            self.fake(KEY_RELEASE_EVENT, *k, 0, 0)?;
        }
        r
    }

    /// What whoever sees the screen does there. `area` is the part that they see.
    fn on_screen(&mut self, msg: &Msg, area: Area) -> Result<()> {
        match msg {
            Msg::ScreenMove { x, y, .. } => self.to(area, *x, *y)?,
            Msg::ScreenTouch { x, y, button, down, .. } => {
                self.to(area, *x, *y)?;
                self.button(*button, *down)?;
            }
            Msg::ScreenPull { x, y, dx, dy, .. } if dx.is_finite() && dy.is_finite() => {
                self.to(area, *x, *y)?;
                let by = |d: f32, size: u16| d * f32::from(size) * SCROLL_STEP / PULL_STEP;
                self.wheel(by(*dx, area.2), by(*dy, area.3))?;
            }
            Msg::ScreenWheel { x, y, dx, dy, .. } if dx.is_finite() && dy.is_finite() => {
                self.to(area, *x, *y)?;
                self.wheel(dx * SCROLL_STEP, dy * SCROLL_STEP)?;
            }
            Msg::ScreenType { text, .. } => self.text(text)?,
            Msg::ScreenKey { key, with, .. } => self.stroke(*key, *with)?,
            _ => {}
        }
        self.conn.flush()?;
        Ok(())
    }

    /// What a phone does that is a touchpad and a keyboard.
    fn apply(&mut self, msg: &Msg) -> Result<()> {
        match msg {
            Msg::PointerMove { dx, dy } if dx.is_finite() && dy.is_finite() => {
                // Keep fractions, or slow movements never add up to a pixel.
                let (x, y) = (self.rest.0 + dx, self.rest.1 + dy);
                self.rest = (x.fract(), y.fract());
                self.fake(MOTION, 1, x.trunc() as i16, y.trunc() as i16)?;
            }
            Msg::PointerButton { button, down } => self.button(*button, *down)?,
            Msg::Scroll { dx, dy } if dx.is_finite() && dy.is_finite() => self.wheel(*dx, *dy)?,
            Msg::TypeText { text } => self.text(text)?,
            Msg::KeyPress { key } => self.key(match key {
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
            })?,
            _ => {}
        }
        self.conn.flush()?;
        Ok(())
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        let _ = self.let_go();
        if let (Some(_), Some((code, per))) = (self.borrowed, self.spare) {
            let _ = self.conn.change_keyboard_mapping(1, code, per, &vec![0; per as usize]);
            let _ = self.conn.flush();
        }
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
