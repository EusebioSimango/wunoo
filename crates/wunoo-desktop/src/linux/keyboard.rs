//! What the keys of this keyboard mean, for another device that they are pressed for. The display
//! only tells which key it was; the layout and the accents are looked up here, with the library
//! that every desktop has for it.

use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs,
    ptr::{null, null_mut},
};

use anyhow::{Context, Result};
use x11rb::{protocol::xproto::{AtomEnum, ConnectionExt}, rust_connection::RustConnection};

use super::load::functions;
use crate::beside::Stroke;

type Ptr = *mut c_void;

/// As the library wants them: the rules, the model, the layouts, their variants, and options.
#[repr(C)]
pub struct Names([*const c_char; 5]);

functions! {
    "libxkbcommon.so.0" {
        xkb_context_new(i32) -> Ptr;
        xkb_context_unref(Ptr) -> ();
        xkb_keymap_new_from_names(Ptr, *const Names, i32) -> Ptr;
        xkb_keymap_new_from_string(Ptr, *const c_char, i32, i32) -> Ptr;
        xkb_keymap_get_as_string(Ptr, i32) -> *mut c_char;
        xkb_keymap_unref(Ptr) -> ();
        xkb_state_new(Ptr) -> Ptr;
        xkb_state_unref(Ptr) -> ();
        xkb_state_update_mask(Ptr, u32, u32, u32, u32, u32, u32) -> i32;
        xkb_state_update_key(Ptr, u32, i32) -> i32;
        xkb_state_serialize_mods(Ptr, i32) -> u32;
        xkb_state_serialize_layout(Ptr, i32) -> u32;
        xkb_state_key_get_one_sym(Ptr, u32) -> u32;
        xkb_keysym_to_utf32(u32) -> u32;
        xkb_keysym_to_lower(u32) -> u32;
        xkb_compose_table_new_from_locale(Ptr, *const c_char, i32) -> Ptr;
        xkb_compose_table_unref(Ptr) -> ();
        xkb_compose_state_new(Ptr, i32) -> Ptr;
        xkb_compose_state_unref(Ptr) -> ();
        xkb_compose_state_feed(Ptr, u32) -> i32;
        xkb_compose_state_get_status(Ptr) -> i32;
        xkb_compose_state_get_utf8(Ptr, *mut c_char, usize) -> i32;
        xkb_compose_state_reset(Ptr) -> ();
    }
}

pub struct Keyboard {
    lib: Lib,
    names: [CString; 5],
    context: Ptr,
    keymap: Ptr,
    state: Ptr,
    /// What is held and locked, where nobody says so with each key.
    now: Ptr,
    down: Vec<u32>,
    /// Somebody does say so.
    told: bool,
    /// Both null where nobody knows how accents come about.
    accents: Ptr,
    accent: Ptr,
}

// SAFETY: nothing in the library belongs to a thread, and nobody else has these.
unsafe impl Send for Keyboard {}

/// `Shift` and the like together, and the layout in use, for `xkb_state_serialize_…`.
const HELD: i32 = 1 << 3;
const LAYOUT: i32 = 1 << 7;

/// What people call a key that changes what the others do. `n`: as the kernel counts them.
pub fn name(n: u32) -> Option<&'static str> {
    Some(match n {
        29 | 97 => "Ctrl",
        42 | 54 => "Shift",
        56 => "Alt",
        100 => "the right Alt",
        125 | 126 => "the key with the logo",
        _ => return None,
    })
}

/// Whether Caps Lock and Num Lock are on, as the lights of the keyboard say. With Wayland, nobody
/// else does.
pub fn locked() -> u32 {
    let on = |name: &str| fs::read_dir("/sys/class/leds").is_ok_and(|d| d.flatten().any(|l| {
        l.file_name().to_string_lossy().ends_with(name) && fs::read_to_string(l.path().join("brightness")).is_ok_and(|b| b.trim() != "0")
    }));
    u32::from(on("::capslock")) << 1 | u32::from(on("::numlock")) << 4
}

/// What the desktop has told the display about the keyboard.
fn names(conn: &RustConnection, root: u32) -> Result<[CString; 5]> {
    let a = conn.intern_atom(false, b"_XKB_RULES_NAMES")?.reply()?.atom;
    let all = conn.get_property(false, root, a, AtomEnum::STRING, 0, 1024)?.reply()?.value;
    let mut parts = all.split(|b| *b == 0).map(|p| CString::new(p).unwrap_or_default());
    Ok(std::array::from_fn(|_| parts.next().unwrap_or_default()))
}

impl Keyboard {
    pub fn new(conn: &RustConnection, root: u32) -> Result<Self> {
        Self::of(names(conn, root)?)
    }

    /// Whether it is still the same, and otherwise what it is now.
    pub fn look(&mut self, conn: &RustConnection, root: u32) {
        // SAFETY: it is only there if the library knew the way there.
        unsafe {
            if !self.accent.is_null() {
                (self.lib.xkb_compose_state_reset)(self.accent);
            }
        }
        if let Ok(n) = names(conn, root)
            && n != self.names
            && let Ok(new) = Self::of(n)
        {
            *self = new;
        }
    }

    #[cfg(test)]
    pub fn of_layout(layout: &str) -> Result<Self> {
        Self::of(["evdev", "pc105", layout, "", ""].map(|n| CString::new(n).unwrap()))
    }

    fn of(names: [CString; 5]) -> Result<Self> {
        let n = Names(std::array::from_fn(|i| if names[i].is_empty() { null() } else { names[i].as_ptr() }));
        // SAFETY: the names are there until `make` is done with them.
        let mut me = Self::make(|lib, context| unsafe {
            let map = (lib.xkb_keymap_new_from_names)(context, &n, 0);
            if map.is_null() { (lib.xkb_keymap_new_from_names)(context, null(), 0) } else { map }
        })?;
        me.names = names;
        Ok(me)
    }

    /// `map`: all of it, as desktops with Wayland tell it.
    pub fn from_text(map: &[u8]) -> Result<Self> {
        let text = CString::new(map.split(|b| *b == 0).next().unwrap_or_default())?;
        // SAFETY: the text is there until `make` is done with it. 1 is the only kind of text there is.
        Self::make(|lib, context| unsafe { (lib.xkb_keymap_new_from_string)(context, text.as_ptr(), 1, 0) })
    }

    /// Serializes the default XKB keymap as NUL-terminated text, for virtual keyboards when no
    /// compositor keymap was received.
    pub fn default_text() -> Result<Vec<u8>> {
        let me = Self::make(|lib, context| unsafe { (lib.xkb_keymap_new_from_names)(context, null(), 0) })?;
        // SAFETY: `me.keymap` is valid; `xkb_keymap_get_as_string` returns a malloc'd C string.
        let ptr = unsafe { (me.lib.xkb_keymap_get_as_string)(me.keymap, 1) };
        anyhow::ensure!(!ptr.is_null(), "cannot serialize keymap");
        // SAFETY: NUL-terminated C string from libxkbcommon, freed with libc::free.
        let mut bytes = unsafe { CStr::from_ptr(ptr) }.to_bytes_with_nul().to_vec();
        unsafe { libc::free(ptr.cast()) };
        if bytes.last() != Some(&0) {
            bytes.push(0);
        }
        Ok(bytes)
    }

    /// Updates the modifier state for key `code` and returns `(depressed, latched, locked, layout)`.
    pub fn step(&mut self, code: u32, down: bool) -> (u32, u32, u32, u32) {
        // SAFETY: `self.now` is valid for the lifetime of `self`.
        unsafe {
            (self.lib.xkb_state_update_key)(self.now, code, i32::from(down));
            (
                (self.lib.xkb_state_serialize_mods)(self.now, 1),
                (self.lib.xkb_state_serialize_mods)(self.now, 2),
                (self.lib.xkb_state_serialize_mods)(self.now, 4),
                (self.lib.xkb_state_serialize_layout)(self.now, LAYOUT),
            )
        }
    }

    fn make(map: impl FnOnce(&Lib, Ptr) -> Ptr) -> Result<Self> {
        let lib = Lib::load()?;
        let mut me = Self { lib, names: Default::default(), context: null_mut(), keymap: null_mut(), state: null_mut(), now: null_mut(), down: vec![], told: false, accents: null_mut(), accent: null_mut() };
        let var = |n| std::env::var(n).ok().filter(|v| !v.is_empty());
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"].into_iter().find_map(var).unwrap_or("C".into());
        // SAFETY: as the headers of the library say. Whatever is null is not used any further, and
        // `drop` leaves it alone.
        unsafe {
            me.context = (me.lib.xkb_context_new)(0);
            anyhow::ensure!(!me.context.is_null(), "no context");
            me.keymap = map(&me.lib, me.context);
            anyhow::ensure!(!me.keymap.is_null(), "the layout is not known");
            me.state = (me.lib.xkb_state_new)(me.keymap);
            me.now = (me.lib.xkb_state_new)(me.keymap);
            anyhow::ensure!(!me.state.is_null() && !me.now.is_null(), "no state");
            let locale = CString::new(locale).context("a strange locale")?;
            me.accents = (me.lib.xkb_compose_table_new_from_locale)(me.context, locale.as_ptr(), 0);
            if !me.accents.is_null() {
                me.accent = (me.lib.xkb_compose_state_new)(me.accents, 0);
            }
        }
        Ok(me)
    }

    /// From here on it is `key` that is told what happens. Nothing is held yet. `locked` as X11
    /// counts it, and the layout in use.
    pub fn start(&mut self, locked: u32, layout: u32) {
        self.told(0, 0, locked, layout);
        self.told = false;
        self.down.clear();
        if !self.accent.is_null() {
            // SAFETY: it is there as long as this is.
            unsafe { (self.lib.xkb_compose_state_reset)(self.accent) };
        }
    }

    /// Some desktops say themselves what is held, what will be let go with the next key and what is
    /// locked, each time it changes. Then it is not worked out here.
    pub fn told(&mut self, held: u32, latched: u32, locked: u32, layout: u32) {
        self.told = true;
        // SAFETY: the state is there as long as this is, and takes any numbers.
        unsafe { (self.lib.xkb_state_update_mask)(self.now, held, latched, locked, 0, 0, layout) };
    }

    /// The keys that are held, as X11 says it.
    pub fn held(&self) -> u16 {
        // SAFETY: the state is there as long as this is.
        let (held, layout) = unsafe { ((self.lib.xkb_state_serialize_mods)(self.now, HELD), (self.lib.xkb_state_serialize_layout)(self.now, LAYOUT)) };
        (held & 0xff | (layout & 3) << 13) as u16
    }

    /// The key `code` goes down or up. One that is held goes down again and again.
    pub fn key(&mut self, code: u32, down: bool) -> Option<Stroke> {
        let stroke = if down { self.press(code, self.held()) } else { None };
        // One that goes up here may have gone down on another device.
        if !self.told && down != self.down.contains(&code) {
            // SAFETY: the state is there as long as this is, and takes any number.
            unsafe { (self.lib.xkb_state_update_key)(self.now, code, i32::from(down)) };
        }
        self.down.retain(|c| *c != code);
        if down {
            self.down.push(code);
        }
        stroke
    }

    /// The key `code` was pressed, with those held that `held` names, both as X11 has them. None if
    /// nothing comes of it yet, as with Shift alone or an accent.
    pub fn press(&mut self, code: u32, held: u16) -> Option<Stroke> {
        let layout = u32::from(held >> 13 & 3);
        let sym = self.sym(code, held, layout);
        let bit = |b: u16, as_: u8| if held & 1 << b != 0 { as_ } else { 0 };
        let with = bit(0, 1) | bit(2, 2) | bit(3, 4) | bit(6, 8);
        match sym {
            0xffeb | 0xffec => return Some(Stroke::Logo),
            // Those that are only held while others are pressed.
            0 | 0xffe1..=0xffee | 0xfe01..=0xfe13 | 0xff7e | 0xff7f => return None,
            _ => {}
        }
        if with & (2 | 4 | 8) != 0 {
            // Ctrl and С is meant as Ctrl and C where the letters are not Latin ones.
            let latin = |s: u32| (0x20..0x7f).contains(&s);
            let sym = Some(sym).filter(|s| latin(*s) || self.char(*s).is_none_or(|c| c.is_control()))
                .or_else(|| (0..4).map(|l| self.sym(code, held, l)).find(|s| latin(*s)))
                .unwrap_or(sym);
            // SAFETY: it takes any number.
            return Some(Stroke::Key(plain(unsafe { (self.lib.xkb_keysym_to_lower)(sym) }), with));
        }
        if let Some(a) = self.accented(sym) {
            return a.map(Stroke::Text);
        }
        Some(match self.char(sym) {
            Some(c) if !c.is_control() => Stroke::Text(c.into()),
            _ => Stroke::Key(plain(sym), with),
        })
    }

    /// What X11 calls it that `code` makes with those held.
    pub fn sym(&self, code: u32, held: u16, layout: u32) -> u32 {
        // SAFETY: the state is there as long as this is.
        unsafe {
            (self.lib.xkb_state_update_mask)(self.state, u32::from(held & 0xff), 0, 0, layout, 0, 0);
            (self.lib.xkb_state_key_get_one_sym)(self.state, code)
        }
    }

    fn char(&self, sym: u32) -> Option<char> {
        // SAFETY: it takes any number.
        char::from_u32(unsafe { (self.lib.xkb_keysym_to_utf32)(sym) }).filter(|c| *c != '\0')
    }

    /// None if this has nothing to do with an accent, and otherwise what came of it, which may be
    /// nothing yet.
    fn accented(&mut self, sym: u32) -> Option<Option<String>> {
        if self.accent.is_null() {
            return None;
        }
        // SAFETY: the buffer is as long as it says.
        unsafe {
            (self.lib.xkb_compose_state_feed)(self.accent, sym);
            match (self.lib.xkb_compose_state_get_status)(self.accent) {
                0 => None,
                2 => {
                    let mut b = [0 as c_char; 64];
                    (self.lib.xkb_compose_state_get_utf8)(self.accent, b.as_mut_ptr(), b.len());
                    (self.lib.xkb_compose_state_reset)(self.accent);
                    let t = CStr::from_ptr(b.as_ptr()).to_string_lossy().into_owned();
                    Some(Some(t).filter(|t| !t.is_empty()))
                }
                _ => Some(None),
            }
        }
    }
}

/// Those of the number pad are the same as the others, and so is Tab with Shift.
fn plain(sym: u32) -> u32 {
    match sym {
        0xff8d => 0xff0d,
        0xff95..=0xff9a => sym - 0xff95 + 0xff50,
        0xff9b => 0xff56,
        0xff9c => 0xff57,
        0xff9e => 0xff63,
        0xff9f => 0xffff,
        0xfe20 => 0xff09,
        _ => sym,
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // SAFETY: each of them is given back once.
        unsafe {
            for (p, give_back) in [
                (self.accent, self.lib.xkb_compose_state_unref),
                (self.accents, self.lib.xkb_compose_table_unref),
                (self.state, self.lib.xkb_state_unref),
                (self.now, self.lib.xkb_state_unref),
                (self.keymap, self.lib.xkb_keymap_unref),
                (self.context, self.lib.xkb_context_unref),
            ] {
                if !p.is_null() {
                    give_back(p);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers that X11 has for keys, on every keyboard for PCs.
    const Q: u32 = 24;
    const A: u32 = 38;
    const C: u32 = 54;
    const SHIFT: u16 = 1;
    const CAPS: u16 = 2;
    const CTRL: u16 = 4;

    fn keyboard(layout: &str) -> Option<Keyboard> {
        // Without the library, or without layouts, there is nothing to try.
        Keyboard::of_layout(layout).ok()
    }

    #[test]
    fn a_key_is_what_its_layout_makes_of_it() {
        let Some(mut k) = keyboard("us,fr,ru") else { return };
        let text = |t: &str| Some(Stroke::Text(t.into()));
        assert_eq!(k.press(Q, 0), text("q"));
        assert_eq!(k.press(Q, SHIFT), text("Q"));
        assert_eq!(k.press(Q, CAPS), text("Q"));
        assert_eq!(k.press(Q, 1 << 13), text("a"));
        assert_eq!(k.press(Q, 2 << 13), text("й"));
        // Return, Escape and Page Down, the last one on the number pad.
        assert_eq!(k.press(36, 0), Some(Stroke::Key(0xff0d, 0)));
        assert_eq!(k.press(9, 0), Some(Stroke::Key(0xff1b, 0)));
        assert_eq!(k.press(133, 0), Some(Stroke::Logo));
        assert_eq!(k.press(89, 0), Some(Stroke::Key(0xff56, 0)));
        assert_eq!(k.press(23, SHIFT), Some(Stroke::Key(0xff09, 1)));
        // To copy and paste in any language.
        assert_eq!(k.press(C, CTRL), Some(Stroke::Key('c'.into(), 2)));
        assert_eq!(k.press(C, CTRL | SHIFT), Some(Stroke::Key('c'.into(), 3)));
        assert_eq!(k.press(C, CTRL | 2 << 13), Some(Stroke::Key('c'.into(), 2)));
        // Shift alone.
        assert_eq!(k.press(50, 0), None);
    }

    #[test]
    fn knows_by_itself_what_is_held() {
        let Some(mut k) = keyboard("us,fr") else { return };
        let text = |t: &str| Some(Stroke::Text(t.into()));
        k.start(0, 0);
        assert_eq!((k.key(Q, true), k.key(Q, false)), (text("q"), None));
        // Shift, and a letter that is held for a while.
        assert_eq!(k.key(50, true), None);
        assert_eq!((k.key(Q, true), k.key(Q, true), k.key(Q, false)), (text("Q"), text("Q"), None));
        assert_eq!(k.key(50, false), None);
        assert_eq!(k.key(Q, true), text("q"));
        // Ctrl was held as it began: then it goes up here, and nothing else happens.
        assert_eq!((k.key(37, false), k.held()), (None, 0));
        assert_eq!((k.key(37, true), k.held()), (None, CTRL));
        assert_eq!(k.key(C, true), Some(Stroke::Key('c'.into(), 2)));
        // Caps Lock and the second layout were on already.
        k.start(u32::from(CAPS), 1);
        assert_eq!((k.held(), k.key(Q, true)), (CAPS | 1 << 13, text("A")));
        // And off again.
        assert_eq!((k.key(66, true), k.key(66, false)), (None, None));
        assert_eq!(k.key(Q, true), text("a"));
    }

    #[test]
    fn takes_what_a_desktop_tells_of_it() {
        assert!(Keyboard::from_text(b"nothing like it").is_err());
        let text = b"xkb_keymap {\n xkb_keycodes { include \"evdev+aliases(qwerty)\" };\n xkb_types { include \"complete\" };\n xkb_compat { include \"complete\" };\n xkb_symbols { include \"pc+de+inet(evdev)\" };\n};\0 rest";
        if keyboard("de").is_none() {
            return;
        }
        let mut k = Keyboard::from_text(text).unwrap();
        // Where others have a Y.
        assert_eq!(k.key(29, true), Some(Stroke::Text("z".into())));
        // This one says itself what is held, so only that counts.
        k.start(0, 0);
        k.told(0, 0, 0, 0);
        assert_eq!((k.key(50, true), k.key(29, true)), (None, Some(Stroke::Text("z".into()))));
        k.told(u32::from(SHIFT), 0, 0, 0);
        assert_eq!((k.key(29, true), k.key(50, false), k.key(29, true)), (Some(Stroke::Text("Z".into())), None, Some(Stroke::Text("Z".into()))));
        k.told(0, 0, 0, 0);
        assert_eq!(k.key(29, true), Some(Stroke::Text("z".into())));
    }

    #[test]
    fn an_accent_waits_for_its_letter() {
        let Some(mut k) = keyboard("pt") else { return };
        if k.accent.is_null() {
            return;
        }
        // The second key right of Ç, once alone and once with Shift.
        assert_eq!(k.press(51, 0), None);
        assert_eq!(k.press(A, 0), Some(Stroke::Text("ã".into())));
        assert_eq!(k.press(51, SHIFT), None);
        assert_eq!(k.press(A, SHIFT), Some(Stroke::Text("Â".into())));
        assert_eq!(k.press(47, 0), Some(Stroke::Text("ç".into())));
        assert_eq!(k.press(A, 0), Some(Stroke::Text("a".into())));
        // Also while a desktop tells that Shift is let go.
        assert_eq!(k.key(51, true), None);
        k.told(0, 0, 0, 0);
        assert_eq!(k.key(A, true), Some(Stroke::Text("ã".into())));
    }

    #[test]
    fn default_keymap_serializes_and_tracks_modifiers() {
        let Ok(raw) = Keyboard::default_text() else { return };
        assert_eq!(raw.last(), Some(&0));
        let mut k = Keyboard::from_text(&raw).unwrap();
        // Left Shift (X11 keycode 50) updates depressed modifiers, then clears on release.
        let down = k.step(50, true);
        assert_ne!(down.0, 0);
        let up = k.step(50, false);
        assert_eq!(up.0, 0);
    }
}
