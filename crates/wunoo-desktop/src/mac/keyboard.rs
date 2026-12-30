//! What the keys of this keyboard mean, for another device that they are pressed for. The Mac does not
//! get to see these keys.

use std::time::{Duration, Instant};

use objc2_core_graphics::CGEventFlags;

use super::keys::{makes, number};
use crate::{beside::Stroke, input::{MAC, keysym}};

/// Command alone leads home if it is let go of within that time. Nobody wants that who only thinks about
/// what to press with it.
const TAP: Duration = Duration::from_millis(300);
const COMMAND: [u16; 2] = [54, 55];

#[derive(Default)]
pub struct Keyboard {
    with: u8,
    /// Shift, Caps Lock and Option, as the layout counts them.
    makes: u32,
    /// An accent that waits for its letter.
    dead: u32,
    /// Command went down then, and nothing else has happened since.
    tap: Option<Instant>,
}

impl Keyboard {
    pub fn new(flags: CGEventFlags) -> Self {
        let mut k = Self::default();
        k.now(flags);
        k
    }

    fn now(&mut self, flags: CGEventFlags) {
        let is = |f: CGEventFlags| u8::from(flags.0 & f.0 != 0);
        let shift = is(CGEventFlags::MaskShift);
        self.with = shift | is(CGEventFlags::MaskCommand) << 1 | is(CGEventFlags::MaskAlternate) << 2 | is(CGEventFlags::MaskControl) << 3;
        self.makes = u32::from(shift) << 1 | u32::from(is(CGEventFlags::MaskAlphaShift)) << 2 | u32::from(is(CGEventFlags::MaskAlternate)) << 3;
    }

    /// The keys that are held, as `Msg::ScreenKey` says it.
    pub fn held(&self) -> u8 {
        self.with | MAC
    }

    /// Something was done with the mouse.
    pub fn used(&mut self) {
        self.tap = None;
    }

    /// Shift, Command and such.
    pub fn holds(&mut self, key: u16, flags: CGEventFlags) -> Option<Stroke> {
        let before = std::mem::replace(self, Self { dead: self.dead, ..Self::new(flags) });
        let is_command = COMMAND.contains(&key);
        if is_command && flags.0 & CGEventFlags::MaskCommand.0 != 0 {
            self.tap = Some(Instant::now()).filter(|_| before.with == 0);
            return None;
        }
        (is_command && before.tap.is_some_and(|t| t.elapsed() < TAP)).then_some(Stroke::Logo)
    }

    /// One goes down, or is held and goes down again. None if nothing comes of it yet, as with an accent.
    pub fn key(&mut self, key: u16, flags: CGEventFlags) -> Option<Stroke> {
        self.now(flags);
        self.tap = None;
        if self.with & (2 | 8) != 0 {
            self.dead = 0;
            // As if nothing else was held. С is meant as C where the letters are not Latin ones.
            let c = makes(key, 0, &mut 0).and_then(|t| t.chars().next()).filter(|c| (' '..='~').contains(c)).or_else(|| super::keys::latin(key));
            return Some(Stroke::Key(c.map(keysym).or_else(|| number(key))?, self.held()));
        }
        let text = makes(key, self.makes, &mut self.dead).unwrap_or_default();
        if text.is_empty() && self.dead != 0 {
            return None;
        }
        if !text.is_empty() && !text.chars().any(|c| c.is_control() || ('\u{e000}'..='\u{f8ff}').contains(&c)) {
            return Some(Stroke::Text(text));
        }
        Some(Stroke::Key(number(key)?, self.held()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The runners have an American keyboard.
    #[test]
    fn a_key_is_what_it_makes() {
        let none = CGEventFlags(0);
        let (shift, command, control, option) = (CGEventFlags::MaskShift, CGEventFlags::MaskCommand, CGEventFlags::MaskControl, CGEventFlags::MaskAlternate);
        let mut k = Keyboard::new(none);
        let text = |t: &str| Some(Stroke::Text(t.into()));
        assert_eq!((k.key(0, none), k.key(0, shift), k.key(18, shift), k.key(49, none)), (text("a"), text("A"), text("!"), text(" ")));
        assert_eq!(k.key(0, CGEventFlags::MaskAlphaShift), text("A"));
        // Return, and Option with an arrow.
        assert_eq!((k.key(36, none), k.key(123, option)), (Some(Stroke::Key(0xff0d, MAC)), Some(Stroke::Key(0xff51, 4 | MAC))));
        let c = u32::from('c');
        assert_eq!((k.key(8, command), k.key(8, command | shift)), (Some(Stroke::Key(c, 2 | MAC)), Some(Stroke::Key(c, 3 | MAC))));
        assert_eq!(k.key(8, control), Some(Stroke::Key(c, 8 | MAC)));
        assert_eq!(k.holds(59, none), None);
        // Command alone leads home, but not if something was pressed with it.
        assert_eq!((k.holds(55, command), k.holds(55, none)), (None, Some(Stroke::Logo)));
        assert_eq!((k.holds(55, command), k.key(8, command), k.holds(55, none)), (None, Some(Stroke::Key(c, 2 | MAC)), None));
        k.holds(55, command);
        k.used();
        assert_eq!(k.holds(55, none), None);
    }
}
