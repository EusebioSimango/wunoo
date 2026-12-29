//! How others use the pointer and the keyboard of this computer: X11 does it for everybody, through
//! XTEST, and with Wayland the desktop does it for those that somebody has allowed to.

use std::{collections::HashMap, sync::Arc, thread, time::Duration};

use anyhow::{Context, Result};
use wunoo_core::MouseButton;
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{ConnectionExt as _, KEY_PRESS_EVENT, KEY_RELEASE_EVENT},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use super::{letters::Letters, portal::{self, Allowed}};
use crate::{film::Area, input::{Fake, Lend, PULL_STEP, SHIFT, Steps, keysym}};

const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const MOTION: u8 = 6;
const INSERT: u32 = 0xff63;

/// Whoever has nothing of their own.
pub fn everybody() -> Result<Box<dyn Fake>> {
    Ok(Box::new(Display::new()?))
}

/// With what the desktop gave away.
pub fn given(allowed: Arc<Allowed>, lend: Lend) -> Box<dyn Fake> {
    Box::new(Desktop::new(allowed, lend))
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
