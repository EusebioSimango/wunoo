//! What has to be pressed for a character where only the desktop can do that: it presses what the
//! keyboard has, and nothing else.

use std::{collections::HashSet, sync::OnceLock, time::{Duration, Instant}};

use anyhow::Result;
use x11rb::{connection::Connection, protocol::xproto::ConnectionExt};

use super::load::functions;
use crate::input::keysym;

functions! {
    "libxkbcommon.so.0" {
        xkb_utf32_to_keysym(u32) -> u32;
    }
}

/// Keys that put something on the next letter: what comes of it, each followed by that letter.
const ACCENTS: [(u32, &str); 13] = [
    (0xfe50, "ÀAÈEÌIÒOÙUàaèeìiòoùu"),
    (0xfe51, "ÁAÉEÍIÓOÚUÝYáaéeíióoúuýyĆCćcĹLĺlŃNńnŔRŕrŚSśsŹZźz"),
    (0xfe52, "ÂAÊEÎIÔOÛUâaêeîiôoûuĈCĉcĜGĝgĤHĥhĴJĵjŜSŝsŴWŵwŶYŷy"),
    (0xfe53, "ÃAÑNÕOãañnõoĨIĩiŨUũu"),
    (0xfe54, "ĀAāaĒEēeĪIīiŌOōoŪUūu"),
    (0xfe55, "ĂAăaĔEĕeĞGğgĬIĭiŎOŏoŬUŭu"),
    (0xfe56, "ĊCċcĖEėeĠGġgİIŻZżz"),
    (0xfe57, "ÄAËEÏIÖOÜUäaëeïiöoüuÿyŸY"),
    (0xfe58, "ÅAåaŮUůu"),
    (0xfe59, "ŐOőoŰUűu"),
    (0xfe5a, "ČCčcĎDďdĚEěeĽLľlŇNňnŘRřrŠSšsŤTťtŽZžz"),
    (0xfe5b, "ÇCçcĢGģgĶKķkĻLļlŅNņnŖRŗrŞSşsŢTţt"),
    (0xfe5c, "ĄAąaĘEęeĮIįiŲUųu"),
];

/// Somebody may have chosen another language meanwhile.
const OLD: Duration = Duration::from_secs(5);

/// What the keyboard has, nothing if nobody tells, and since when that is known.
#[derive(Default)]
pub struct Letters(HashSet<u32>, Option<Instant>, bool);

impl Letters {
    pub fn set(&mut self, keys: HashSet<u32>) {
        self.0 = keys;
        self.2 = true;
    }
    /// For what X11 calls `sym`: what to press, one after the other.
    pub fn strokes(&mut self, sym: u32) -> Vec<u32> {
        let c = match sym {
            0x20..=0xff => char::from_u32(sym),
            0x0100_0000..=0x0110_ffff => char::from_u32(sym - 0x0100_0000),
            _ => None,
        };
        let Some(c) = c else { return vec![sym] };
        self.look();
        self.parts(c).unwrap_or_else(|| vec![named(c)])
    }

    /// Whether all of it can be typed, as far as anybody knows.
    pub fn can(&mut self, text: &str) -> bool {
        self.look();
        self.0.is_empty() || text.chars().all(|c| c.is_control() || self.parts(c).is_some())
    }

    fn look(&mut self) {
        if !self.2 && self.1.is_none_or(|t| t.elapsed() > OLD) {
            self.0 = has().inspect_err(|e| tracing::debug!("nobody knows the keyboard: {e:#}")).unwrap_or_default();
            self.1 = Some(Instant::now());
        }
    }

    fn parts(&self, c: char) -> Option<Vec<u32>> {
        let sym = named(c);
        if self.0.contains(&sym) {
            return Some(vec![sym]);
        }
        ACCENTS.iter().filter(|(accent, _)| self.0.contains(accent)).find_map(|(accent, all)| {
            let all: Vec<char> = all.chars().collect();
            let p = all.chunks(2).find(|p| p[0] == c)?;
            Some(vec![*accent, keysym(p[1])])
        })
    }
}

/// The server for X11 programs is there under Wayland as well, and knows the same keyboard.
fn has() -> Result<HashSet<u32>> {
    let (conn, _) = x11rb::connect(None)?;
    let (min, max) = (conn.setup().min_keycode, conn.setup().max_keycode);
    let all = conn.get_keyboard_mapping(min, max - min + 1)?.reply()?.keysyms;
    Ok(all.into_iter().filter(|s| *s != 0).collect())
}

/// What keyboards call it, which for many is not just its number.
fn named(c: char) -> u32 {
    static LIB: OnceLock<Option<Lib>> = OnceLock::new();
    let sym = match LIB.get_or_init(|| Lib::load().ok()) {
        // SAFETY: it takes any number.
        Some(l) => unsafe { (l.xkb_utf32_to_keysym)(c as u32) },
        None => 0,
    };
    if sym == 0 { keysym(c) } else { sym }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_accent_comes_before_its_letter() {
        let on = |all: &[u32]| Letters(all.iter().copied().collect(), Some(Instant::now()), false);
        // As in Portugal: one key has the tilde, and one the letter with its cedilla.
        let mut l = on(&[0xfe53, 0xfe51, 0xe7, 'a' as u32, 'e' as u32]);
        let sym = keysym;
        assert_eq!(l.strokes(sym('a')), [0x61]);
        assert_eq!(l.strokes(sym('ã')), [0xfe53, 0x61]);
        assert_eq!(l.strokes(sym('É')), [0xfe51, 0x45]);
        assert_eq!(l.strokes(sym('ç')), [0xe7]);
        // Neither this nor what makes it is there: perhaps the desktop knows better.
        assert_eq!(l.strokes(sym('ü')), [0xfc]);
        assert!(l.can("ãéa\n") && !l.can("aü") && !l.can("👍🏽"));
        assert!(on(&[]).can("ü"));
        // Return is no letter.
        assert_eq!(l.strokes(sym('\n')), [0xff0d]);
        assert!(ACCENTS.iter().all(|(_, all)| all.chars().count() % 2 == 0));
    }
}
