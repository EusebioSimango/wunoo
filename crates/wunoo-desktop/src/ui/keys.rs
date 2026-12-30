//! What the keys of this keyboard are on another device.

use wunoo_core::{Hand, screen::hand::BACK};

use crate::input::{MAC, keysym};

const SHIFT: u8 = 1;
/// Those that make something else of a letter than text.
const NOT_TEXT: u8 = 2 | 4 | 8;

/// Slint counts Command as Ctrl on a Mac, and Control as the key with the logo. Whoever hears of it is to
/// know that.
pub fn held(with: u8) -> u8 {
    if cfg!(target_os = "macos") { with | MAC } else { with }
}

/// A key was pressed in the window, with others held down, see `Msg::ScreenKey`.
pub fn press(hand: &Hand, text: &str, with: u8) {
    match meant(text, with) {
        Some(Meant::Text) => hand.write(text.into()),
        Some(Meant::Key(k)) => hand.press(k, with),
        None => {}
    }
}

#[derive(Debug, PartialEq)]
enum Meant {
    Text,
    /// By its number.
    Key(u32),
}

/// Slint has letters of its own for keys that have none. Those that are only held while others
/// are pressed mean nothing by themselves.
fn meant(text: &str, with: u8) -> Option<Meant> {
    let c = text.chars().next()?;
    Some(Meant::Key(match c {
        '\u{8}' => 0xff08,
        // The second one is what it is with Shift, which is in `with`.
        '\t' | '\u{19}' => 0xff09,
        '\n' | '\r' => 0xff0d,
        '\u{1b}' => 0xff1b,
        '\u{7f}' => 0xffff,
        '\u{f700}' => 0xff52,
        '\u{f701}' => 0xff54,
        '\u{f702}' => 0xff51,
        '\u{f703}' => 0xff53,
        '\u{f704}'..='\u{f71b}' => 0xffbe + (c as u32 - 0xf704),
        '\u{f727}' => 0xff63,
        '\u{f729}' => 0xff50,
        '\u{f72b}' => 0xff57,
        '\u{f72c}' => 0xff55,
        '\u{f72d}' => 0xff56,
        '\u{f72f}' => 0xff14,
        '\u{f730}' => 0xff13,
        '\u{f731}' => 0xff61,
        '\u{f735}' => 0xff67,
        '\u{f748}' => BACK,
        c if c < ' ' || ('\u{e000}'..='\u{f8ff}').contains(&c) => return None,
        c if with & NOT_TEXT != 0 => {
            // With Shift, the key is still the one of the small letter.
            let c = if with & SHIFT != 0 { c.to_lowercase().next().unwrap_or(c) } else { c };
            keysym(c)
        }
        _ => return Some(Meant::Text),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_text_unless_they_do_something() {
        assert_eq!(meant("a", 0), Some(Meant::Text));
        assert_eq!(meant("Ã", SHIFT), Some(Meant::Text));
        assert_eq!(meant("👍🏽", 0), Some(Meant::Text));
        assert_eq!(meant("c", 2), Some(Meant::Key('c' as u32)));
        assert_eq!(meant("C", 2 | SHIFT), Some(Meant::Key('c' as u32)));
        assert_eq!(meant("\u{19}", SHIFT), Some(Meant::Key(0xff09)));
        assert_eq!(meant("\u{f704}", 0), Some(Meant::Key(0xffbe)));
        assert_eq!(meant("\u{f70f}", 4), Some(Meant::Key(0xffc9)));
        // Shift, Ctrl and the like alone.
        assert_eq!(meant("\u{10}", SHIFT), None);
        assert_eq!(meant("\u{17}", 8), None);
        assert_eq!(meant("", 0), None);
    }
}
