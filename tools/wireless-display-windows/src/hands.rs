//! What the mouse and the keyboard do in the window, as a phone hears it from devices that are
//! plugged in. How they are is said once, and after that what they do.

/// Eight keys to hold others with, and six more at once. Windows may have told the phone of a
/// keyboard of its own already. This one speaks as that does, so it does not matter which one the
/// phone keeps.
pub const KEYBOARD: &[u8] = &[
    5, 1, 9, 6, 0xa1, 1, 0x85, 1, 5, 7, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0, 0x25, 1, 0x75, 1, 0x95, 8, 0x81, 2, // the holding ones
    0x95, 1, 0x75, 8, 0x81, 3, // nothing
    0x95, 6, 0x75, 8, 0x15, 0, 0x26, 0xff, 0, 5, 7, 0x19, 0, 0x29, 0xff, 0x81, 0, 0xc0,
];

/// Three buttons, how far it went, and two wheels. The phone draws the pointer.
pub const MOUSE: &[u8] = &[
    5, 1, 9, 2, 0xa1, 1, 9, 1, 0xa1, 0, // a mouse
    5, 9, 0x19, 1, 0x29, 3, 0x15, 0, 0x25, 1, 0x75, 1, 0x95, 3, 0x81, 2, 0x75, 5, 0x95, 1, 0x81, 3, // its buttons
    5, 1, 9, 0x30, 9, 0x31, 0x16, 1, 0x80, 0x26, 0xff, 0x7f, 0x75, 16, 0x95, 2, 0x81, 6, // across and down
    9, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x75, 8, 0x95, 1, 0x81, 6, // the wheel
    5, 12, 0x0a, 0x38, 2, 0x95, 1, 0x81, 6, 0xc0, 0xc0, // the other wheel
];

/// A pen says the place on the picture, so the pointer of this computer is the right one.
pub const PEN: &[u8] = &[
    5, 13, 9, 2, 0xa1, 1, 9, 0x20, 0xa1, 0, // a pen
    9, 0x42, 9, 0x44, 9, 0x32, 0x15, 0, 0x25, 1, 0x75, 1, 0x95, 3, 0x81, 2, 0x95, 5, 0x81, 3, // down, its button, near
    5, 1, 9, 0x30, 9, 0x31, 0x26, 0xff, 0x7f, 0x35, 0, 0x46, 0xff, 0x7f, 0x75, 16, 0x95, 2, 0x81, 2, 0xc0, 0xc0, // where
];

/// The first of those that others are held with.
const HOLDS: u8 = 0xe0;

/// Which keys are down.
#[derive(Default)]
pub struct Keys {
    with: u8,
    down: Vec<u8>,
}

impl Keys {
    /// A key by its number in the tables of USB.
    pub fn key(&mut self, key: u8, down: bool) -> [u8; 9] {
        if key >= HOLDS {
            let bit = 1 << (key - HOLDS).min(7);
            self.with = if down { self.with | bit } else { self.with & !bit };
        } else {
            self.down.retain(|k| *k != key);
            if down {
                self.down.push(key);
                let more = self.down.len().saturating_sub(6);
                self.down.drain(..more);
            }
        }
        let mut r = [0; 9];
        (r[0], r[1]) = (1, self.with);
        r[3..3 + self.down.len()].copy_from_slice(&self.down);
        r
    }

    /// The window is no longer the one that is typed in.
    pub fn none(&mut self) -> [u8; 9] {
        *self = Self::default();
        [1, 0, 0, 0, 0, 0, 0, 0, 0]
    }
}

/// `buttons`: left, right and the middle one, from the lowest bit.
pub fn mouse(buttons: u8, by: (i32, i32), wheel: i8, side: i8) -> [u8; 7] {
    let part = |v: i32| (v.clamp(-32767, 32767) as i16).to_le_bytes();
    let (x, y) = (part(by.0), part(by.1));
    [buttons, x[0], x[1], y[0], y[1], wheel as u8, side as u8]
}

/// `at`: a part of the picture. `buttons` as with the mouse. Outside of it there is no pen.
pub fn pen(buttons: u8, at: (f32, f32)) -> [u8; 5] {
    let within = |v: f32| (0.0..=1.0).contains(&v);
    let part = |v: f32| ((v.clamp(0.0, 1.0) * 32767.0) as u16).to_le_bytes();
    let (x, y) = (part(at.0), part(at.1));
    let near = if within(at.0) && within(at.1) { 4 } else { 0 };
    // Its button counts only while it is down.
    let what = if buttons & 2 != 0 { 3 } else { buttons & 1 };
    [if near == 0 { 0 } else { near | what }, x[0], x[1], y[0], y[1]]
}

/// Whether they say what they are to say, for whoever builds it.
pub fn check() -> anyhow::Result<()> {
    use anyhow::ensure;
    let mut k = Keys::default();
    ensure!(k.key(0xe1, true) == [1, 2, 0, 0, 0, 0, 0, 0, 0] && k.key(4, true) == [1, 2, 0, 4, 0, 0, 0, 0, 0], "a held key is lost");
    ensure!(k.key(4, false) == [1, 2, 0, 0, 0, 0, 0, 0, 0] && k.none() == [1, 0, 0, 0, 0, 0, 0, 0, 0], "a key stays down");
    for n in 5..12 {
        k.key(n, true);
    }
    ensure!(k.key(11, true) == [1, 0, 0, 6, 7, 8, 9, 10, 11], "the first of seven keys has to give way");
    ensure!(mouse(1, (-2, 300), -1, 0) == [1, 0xfe, 0xff, 0x2c, 1, 0xff, 0], "the mouse goes elsewhere");
    ensure!(pen(0, (0.0, 1.0)) == [4, 0, 0, 0xff, 0x7f] && pen(2, (0.0, 0.0))[0] == 7 && pen(1, (1.1, 0.0))[0] == 0, "the pen is elsewhere");
    Ok(())
}
