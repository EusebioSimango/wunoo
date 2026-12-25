//! Pointer and keyboard driven from a phone, through XTEST.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use wunoo_core::{MouseButton, Msg, SpecialKey};
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{ConnectionExt as _, KEY_PRESS_EVENT, KEY_RELEASE_EVENT},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const MOTION: u8 = 6;
const SHIFT: u32 = 0xffe1;
/// Pixels of finger travel per wheel click.
const SCROLL_STEP: f32 = 18.0;

pub struct Remote {
    conn: RustConnection,
    root: u32,
    /// keysym -> (keycode, needs shift)
    keys: HashMap<u32, (u8, bool)>,
    /// A keycode without symbols, borrowed for characters not on the layout.
    spare: Option<(u8, u8)>,
    borrowed: Option<u32>,
    rest: (f32, f32),
    scroll: (f32, f32),
}

impl Remote {
    pub fn new() -> Result<Self> {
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
        Ok(Self { conn, root, keys, spare, borrowed: None, rest: (0.0, 0.0), scroll: (0.0, 0.0) })
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.conn.xtest_fake_input(kind, detail, 0, self.root, x, y, 0)?;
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

    pub fn apply(&mut self, msg: &Msg) -> Result<()> {
        match msg {
            Msg::PointerMove { dx, dy } if dx.is_finite() && dy.is_finite() => {
                // Keep fractions, or slow movements never add up to a pixel.
                let (x, y) = (self.rest.0 + dx, self.rest.1 + dy);
                self.rest = (x.fract(), y.fract());
                self.fake(MOTION, 1, x.trunc() as i16, y.trunc() as i16)?;
            }
            Msg::PointerButton { button, down } => {
                let b = match button {
                    MouseButton::Left => 1,
                    MouseButton::Middle => 2,
                    MouseButton::Right => 3,
                };
                self.fake(if *down { BUTTON_PRESS } else { BUTTON_RELEASE }, b, 0, 0)?;
            }
            Msg::Scroll { dx, dy } if dx.is_finite() && dy.is_finite() => {
                self.scroll.0 += dx.clamp(-500.0, 500.0);
                self.scroll.1 += dy.clamp(-500.0, 500.0);
                // Fingers move content: dragging up scrolls down.
                while self.scroll.1.abs() >= SCROLL_STEP {
                    self.click(if self.scroll.1 < 0.0 { 5 } else { 4 })?;
                    self.scroll.1 -= SCROLL_STEP * self.scroll.1.signum();
                }
                while self.scroll.0.abs() >= SCROLL_STEP {
                    self.click(if self.scroll.0 < 0.0 { 7 } else { 6 })?;
                    self.scroll.0 -= SCROLL_STEP * self.scroll.0.signum();
                }
            }
            Msg::TypeText { text } => {
                for c in text.chars().take(4000) {
                    self.key(keysym(c))?;
                }
            }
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
        if let (Some(_), Some((code, per))) = (self.borrowed, self.spare) {
            let _ = self.conn.change_keyboard_mapping(1, code, per, &vec![0; per as usize]);
            let _ = self.conn.flush();
        }
    }
}

fn keysym(c: char) -> u32 {
    match c {
        '\n' => 0xff0d,
        '\t' => 0xff09,
        c if (' '..='~').contains(&c) || ('\u{a0}'..='\u{ff}').contains(&c) => c as u32,
        c => 0x0100_0000 | c as u32,
    }
}
