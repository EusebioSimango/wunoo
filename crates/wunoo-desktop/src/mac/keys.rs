//! The keys of a Mac, which have numbers of their own.

use std::{collections::HashMap, ffi::c_void, sync::LazyLock};

use objc2::rc::Retained;
use objc2_foundation::{NSData, NSObject, NSString};
use parking_lot::Mutex;

pub const SHIFT: u16 = 56;
pub const OPTION: u16 = 58;

/// The key for a number of X11, which is how devices tell each other of keys, if it is not a
/// character.
pub fn named(sym: u32) -> Option<u16> {
    /// F1 to F20.
    const F: [u16; 20] = [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90];
    const PAD: [u16; 10] = [82, 83, 84, 85, 86, 87, 88, 89, 91, 92];
    Some(match sym {
        0xff08 => 51,
        0xff09 => 48,
        0xff0d => 36,
        0xff1b => 53,
        0xff50 => 115,
        0xff51 => 123,
        0xff52 => 126,
        0xff53 => 124,
        0xff54 => 125,
        0xff55 => 116,
        0xff56 => 121,
        0xff57 => 119,
        // Where others have Insert, a Mac has Help.
        0xff63 => 114,
        0xff7f => 71,
        0xff8d => 76,
        0xffaa => 67,
        0xffab => 69,
        0xffad => 78,
        0xffae => 65,
        0xffaf => 75,
        0xffb0..=0xffb9 => PAD[(sym - 0xffb0) as usize],
        0xffbe..=0xffd1 => F[(sym - 0xffbe) as usize],
        0xffe1 => SHIFT,
        0xffe2 => 60,
        0xffe3 => 59,
        0xffe4 => 62,
        0xffe5 => 57,
        0xffe9 => OPTION,
        0xffea | 0xfe03 => 61,
        0xffeb => 55,
        0xffec => 54,
        0xffff => 117,
        _ => return None,
    })
}

/// Which character each key makes on an American keyboard, without Shift. A space means none.
const PLAIN: &[u8; 51] = b"asdfhgzxcv bqweryt123465=97-80]ou[ip lj'k;\\,/nm.  `";

type Layout = HashMap<char, (u16, u8)>;

/// The key for each character, and what has to be held with it: 1 for Shift, 2 for Option.
static LAYOUT: LazyLock<Mutex<Layout>> = LazyLock::new(|| Mutex::new(american()));

fn american() -> Layout {
    let mut all: Layout = PLAIN.iter().enumerate().filter(|(_, c)| **c != b' ').map(|(k, c)| (char::from(*c), (k as u16, 0))).collect();
    let up = |c: char| match c {
        'a'..='z' => c.to_ascii_uppercase(),
        _ => "!@#$%^&*()_+{}|:\"<>?~".chars().nth("1234567890-=[]\\;',./`".find(c).unwrap()).unwrap(),
    };
    let more: Vec<_> = all.iter().map(|(c, (k, _))| (up(*c), (*k, 1))).collect();
    all.extend(more);
    all.insert(' ', (49, 0));
    all
}

/// The same as the Mac keeps it, for what a key makes. Empty until it has told.
static KEPT: Mutex<Vec<u8>> = Mutex::new(vec![]);

/// The letter or sign on an American keyboard.
pub fn latin(key: u16) -> Option<char> {
    PLAIN.get(usize::from(key)).map(|c| char::from(*c)).filter(|c| *c != ' ')
}

/// The number that devices tell each other for a key.
pub fn number(key: u16) -> Option<u32> {
    (0xff08..=0xffff).find(|s| named(*s) == Some(key))
}

/// What a key makes with these held, as the Mac counts them: 2 for Shift, 4 for Caps Lock, 8 for Option.
/// `dead` is the accent that waits for its letter.
pub fn makes(key: u16, held: u32, dead: &mut u32) -> Option<String> {
    let bytes = KEPT.lock();
    if bytes.is_empty() {
        let (c, _) = american().into_iter().find(|(_, at)| *at == (key, u8::from(held & 2 != 0)))?;
        return Some(if held & 4 != 0 { c.to_ascii_uppercase() } else { c }.into());
    }
    let (mut n, mut to) = (0, [0; 8]);
    // SAFETY: the layout is held here meanwhile, and there is room for eight.
    let e = unsafe { UCKeyTranslate(bytes.as_ptr().cast(), key, 0, held, LMGetKbdType().into(), 0, dead, to.len(), &mut n, to.as_mut_ptr()) };
    (e == 0).then(|| String::from_utf16_lossy(&to[..n.min(to.len())]))
}

pub fn on_keyboard(c: char) -> Option<(u16, u8)> {
    LAYOUT.lock().get(&c).copied()
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: *const NSString;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut NSObject;
    fn TISGetInputSourceProperty(of: *const NSObject, what: *const NSString) -> *mut NSData;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(layout: *const c_void, key: u16, action: u16, with: u32, keyboard: u32, how: u32, dead: *mut u32, most: usize, n: *mut usize, to: *mut u16) -> i32;
}

/// Looks which keyboard the user has. A Mac only tells its first thread, which does it soon.
pub fn learn() {
    super::on_main(|_| {
        // SAFETY: the layout is there for as long as `source`, and there is room for four letters.
        unsafe {
            let Some(source) = Retained::from_raw(TISCopyCurrentKeyboardLayoutInputSource()) else { return };
            // There is none for Chinese and such, which have an American one below.
            let Some(layout) = Retained::retain(TISGetInputSourceProperty(&*source, kTISPropertyUnicodeKeyLayoutData)) else { return };
            let bytes = layout.to_vec();
            let mut all = Layout::new();
            for with in 0..4u8 {
                for key in 0..=50u16 {
                    let held = u32::from(with & 1) << 1 | u32::from(with >> 1) << 3;
                    let (mut dead, mut n, mut to) = (0, 0, [0; 4]);
                    let e = UCKeyTranslate(bytes.as_ptr().cast(), key, 3, held, LMGetKbdType().into(), 0, &mut dead, 4, &mut n, to.as_mut_ptr());
                    // One that waits for the next letter makes none by itself.
                    if e != 0 || dead != 0 {
                        continue;
                    }
                    let mut made = char::decode_utf16(to[..n.min(4)].iter().copied()).flatten();
                    if let (Some(c), None) = (made.next(), made.next())
                        && !c.is_control()
                    {
                        all.entry(c).or_insert((key, with));
                    }
                }
            }
            if all.len() > 40 {
                *LAYOUT.lock() = all;
                *KEPT.lock() = bytes;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_find_their_keys() {
        let all = american();
        for (c, at) in [('a', (0, 0)), ('A', (0, 1)), ('1', (18, 0)), ('!', (18, 1)), ('0', (29, 0)), (')', (29, 1)), ('m', (46, 0)), ('.', (47, 0)), ('`', (50, 0)), ('?', (44, 1)), ('\\', (42, 0)), ('k', (40, 0)), (' ', (49, 0))] {
            assert_eq!(all.get(&c), Some(&at), "{c}");
        }
        assert_eq!(all.len(), 95);
        assert_eq!((named(0xffbe), named(0xffb7), named(0x61)), (Some(122), Some(89), None));
    }
}
