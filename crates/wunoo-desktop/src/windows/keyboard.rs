//! What the keys of this keyboard mean, for another device that they are pressed for. Windows does not
//! get to see these keys, so what is held is remembered here, and Windows is only asked what comes of a
//! key with that.

use windows::Win32::UI::{
    Input::KeyboardAndMouse::*,
    WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

use super::input::named;
use crate::{beside::Stroke, input::keysym};

/// Windows says that Ctrl goes down before the right Alt, where that key is for third characters. This
/// tells it from a real one.
const NO_CTRL: u32 = 0x21d;
/// Asks what a key makes and changes nothing.
const ONLY_ASKS: u32 = 4;

type State = [u8; 256];

/// A key that Windows knows as this one, at this place, with these held.
#[derive(Clone)]
struct Key {
    vk: VIRTUAL_KEY,
    scan: u32,
    with: State,
}

pub struct Keyboard {
    down: [bool; 256],
    caps: bool,
    /// The right Alt is held, and makes third characters here.
    third: bool,
    /// An accent that waits for its letter.
    accent: Option<Key>,
    /// The first half of a character that takes two.
    half: Option<u16>,
}

enum Makes {
    Text(String),
    Accent,
    Nothing,
}

/// Those that stay with this computer, wherever the pointer is: how loud it is, what plays, and what
/// opens programs.
pub fn stays(vk: VIRTUAL_KEY) -> bool {
    (VK_BROWSER_BACK.0..=VK_LAUNCH_APP2.0).contains(&vk.0) || vk == VK_SLEEP
}

fn of(vk: VIRTUAL_KEY) -> usize {
    usize::from(vk.0 & 0xff)
}

/// The number that devices tell each other for it.
fn number(vk: VIRTUAL_KEY) -> Option<u32> {
    (0xff08..=0xffff).find(|s| named(*s) == Some(vk))
}

/// What the layout of whoever is in front makes of it.
fn ask(k: &Key, how: u32) -> (i32, String) {
    let mut made = [0; 16];
    // SAFETY: only asks, and writes there.
    let n = unsafe {
        let layout = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None));
        ToUnicodeEx(k.vk.0.into(), k.scan & 0xff, &k.with, &mut made, how, Some(layout))
    };
    (n, String::from_utf16_lossy(&made[..n.clamp(0, 16) as usize]))
}

impl Keyboard {
    /// As it is now.
    pub fn new() -> Self {
        // SAFETY: only asks.
        let down = std::array::from_fn(|vk| vk > 6 && unsafe { GetAsyncKeyState(vk as i32) } < 0);
        // SAFETY: only asks.
        let caps = unsafe { GetKeyState(VK_CAPITAL.0.into()) } & 1 != 0;
        Self { down, caps, third: false, accent: None, half: None }
    }

    /// Those that went down before.
    pub fn down(&self) -> Vec<VIRTUAL_KEY> {
        (0..256).filter(|k| self.down[*k]).map(|k| VIRTUAL_KEY(k as u16)).collect()
    }

    fn is(&self, vk: VIRTUAL_KEY) -> bool {
        self.down[of(vk)]
    }

    /// The keys that are held, as `Msg::ScreenKey` says it.
    pub fn held(&self) -> u8 {
        let ctrl = self.is(VK_LCONTROL) || self.is(VK_RCONTROL);
        let alt = self.is(VK_LMENU) || self.is(VK_RMENU) && !self.third;
        u8::from(self.is(VK_LSHIFT) || self.is(VK_RSHIFT)) | u8::from(ctrl) << 1 | u8::from(alt) << 2
    }

    /// One goes down or up. One that is held goes down again and again. None if nothing comes of it yet,
    /// as with Shift alone or an accent.
    pub fn key(&mut self, vk: VIRTUAL_KEY, scan: u32, down: bool) -> Option<Stroke> {
        if vk == VK_LCONTROL && scan == NO_CTRL {
            self.third = down;
            return None;
        }
        let was = std::mem::replace(&mut self.down[of(vk)], down);
        if vk == VK_RMENU && !down {
            self.third = false;
        }
        if !down {
            return None;
        }
        match vk {
            VK_LWIN | VK_RWIN => return Some(Stroke::Logo),
            VK_CAPITAL => {
                self.caps ^= !was;
                return None;
            }
            VK_LSHIFT | VK_RSHIFT | VK_LCONTROL | VK_RCONTROL | VK_LMENU | VK_RMENU | VK_SHIFT | VK_CONTROL | VK_MENU | VK_NUMLOCK => return None,
            // Whoever types for somebody else says the characters themselves.
            VK_PACKET => return self.unit(scan as u16).map(Stroke::Text),
            _ => {}
        }
        let with = self.held();
        if with & 6 != 0 {
            let k = Key { vk, scan, with: self.state(true) };
            let latin = |c: &char| (' '..='~').contains(c);
            let made = ask(&k, ONLY_ASKS).1.chars().next().filter(latin);
            // Ctrl and С is meant as Ctrl and C where the letters are not Latin ones.
            let is_letter = (b'0'..=b'9').contains(&(vk.0 as u8)) || vk.0 as u8 >= b'A' && vk.0 as u8 <= b'Z';
            let c = made.or(is_letter.then_some(vk.0 as u8 as char)).map(|c| keysym(c.to_ascii_lowercase()));
            return Some(Stroke::Key(c.or_else(|| number(vk))?, with));
        }
        match self.makes(Key { vk, scan, with: self.state(false) }) {
            Makes::Text(t) => Some(Stroke::Text(t)),
            Makes::Accent => None,
            Makes::Nothing => Some(Stroke::Key(number(vk)?, with)),
        }
    }

    fn unit(&mut self, u: u16) -> Option<String> {
        if (0xd800..0xdc00).contains(&u) {
            self.half = Some(u);
            return None;
        }
        let all: Vec<u16> = self.half.take().into_iter().chain([u]).collect();
        String::from_utf16(&all).ok().filter(|t| !t.chars().any(char::is_control))
    }

    /// `plain`: only with Shift, as if nothing else was held.
    fn state(&self, plain: bool) -> State {
        let mut s = [0; 256];
        let mut set = |on: bool, keys: &[VIRTUAL_KEY]| {
            if on {
                keys.iter().for_each(|k| s[of(*k)] = 0x80);
            }
        };
        set(self.held() & 1 != 0, &[VK_SHIFT, VK_LSHIFT]);
        set(self.third && !plain, &[VK_CONTROL, VK_LCONTROL, VK_MENU, VK_RMENU]);
        s[of(VK_CAPITAL)] = u8::from(self.caps && !plain);
        s
    }

    fn makes(&mut self, k: Key) -> Makes {
        let (n, text) = ask(&k, ONLY_ASKS);
        let is_text = n > 0 && !text.chars().any(char::is_control);
        match self.accent.take() {
            None if n < 0 => {
                self.accent = Some(k);
                Makes::Accent
            }
            // Windows puts them together if it is told both, one right after the other. Nobody else types
            // here meanwhile.
            Some(a) if n < 0 || is_text => {
                ask(&a, 0);
                let (n, text) = ask(&k, 0);
                if n < 0 {
                    // It waits for a letter now, and that would be one that is typed here later.
                    ask(&Key { vk: VK_SPACE, scan: 0x39, with: [0; 256] }, 0);
                    self.accent = Some(k);
                    return Makes::Accent;
                }
                Makes::Text(text)
            }
            _ if is_text => Makes::Text(text),
            _ => Makes::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the layout that the machine has, which is the one of the USA where these run.
    #[test]
    fn a_key_is_what_its_layout_makes_of_it() {
        let mut k = Keyboard { down: [false; 256], caps: false, third: false, accent: None, half: None };
        let text = |t: &str| Some(Stroke::Text(t.into()));
        let (q, c) = (VIRTUAL_KEY(b'Q'.into()), VIRTUAL_KEY(b'C'.into()));
        assert_eq!(k.key(q, 0x10, true), text("q"));
        assert_eq!(k.key(q, 0x10, false), None);
        assert_eq!((k.key(VK_LSHIFT, 0x2a, true), k.key(q, 0x10, true), k.held()), (None, text("Q"), 1));
        assert_eq!(k.key(VK_TAB, 0x0f, true), Some(Stroke::Key(0xff09, 1)));
        assert_eq!((k.key(VK_LSHIFT, 0x2a, false), k.key(q, 0x10, true)), (None, text("q")));
        // Caps Lock, held for a while.
        assert_eq!((k.key(VK_CAPITAL, 0x3a, true), k.key(VK_CAPITAL, 0x3a, true), k.key(VK_CAPITAL, 0x3a, false)), (None, None, None));
        assert_eq!(k.key(q, 0x10, true), text("Q"));
        assert_eq!((k.key(VK_LCONTROL, 0x1d, true), k.key(c, 0x2e, true)), (None, Some(Stroke::Key('c'.into(), 2))));
        assert_eq!((k.key(VK_LSHIFT, 0x2a, true), k.key(c, 0x2e, true)), (None, Some(Stroke::Key('c'.into(), 3))));
        assert_eq!(k.key(VK_BACK, 0x0e, true), Some(Stroke::Key(0xff08, 3)));
        for (key, scan) in [(VK_LCONTROL, 0x1d), (VK_LSHIFT, 0x2a)] {
            k.key(key, scan, false);
        }
        assert_eq!(k.key(VK_RETURN, 0x1c, true), Some(Stroke::Key(0xff0d, 0)));
        assert_eq!(k.key(VK_LEFT, 0x4b, true), Some(Stroke::Key(0xff51, 0)));
        assert_eq!(k.key(VK_F5, 0x3f, true), Some(Stroke::Key(0xffc2, 0)));
        assert_eq!(k.key(VK_LWIN, 0x5b, true), Some(Stroke::Logo));
        // Typed by a program, a character of two halves.
        assert_eq!((k.key(VK_PACKET, 0xd83d, true), k.key(VK_PACKET, 0xdc4d, true)), (None, text("👍")));
        // The right Alt with a Ctrl that nobody holds.
        assert_eq!((k.key(VK_LCONTROL, NO_CTRL, true), k.key(VK_RMENU, 0x38, true), k.held()), (None, None, 0));
        assert_eq!((k.key(VK_LCONTROL, NO_CTRL, false), k.key(VK_RMENU, 0x38, false), k.held()), (None, None, 0));
        assert!(stays(VK_VOLUME_UP) && stays(VK_MEDIA_PLAY_PAUSE) && !stays(VK_OEM_1) && !stays(VK_LWIN));
    }
}
