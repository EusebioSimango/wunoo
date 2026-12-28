//! What the mouse and the keyboard do on the picture, as a phone wants to hear it: the way back
//! of Wi-Fi Display, UIBC.
//!
//! The mouse is said as places on the picture. So the pointer is drawn here at once, and does not
//! have to come back with a picture first. The keyboard is one that the phone sees as plugged
//! in, so that it does with the keys whatever it does with any other.

use wunoo_core::{Msg, proto::MouseButton};

/// How a keyboard describes itself: eight keys to hold others with, and six more at once.
const KEYBOARD: [u8; 46] = [
    5, 1, 9, 6, 0xa1, 1, 5, 7, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0, 0x25, 1, 0x75, 1, 0x95, 8, 0x81, 2, 0x95, 1, 0x75, 8, 0x81, 3, 0x95, 6, 0x75,
    8, 0x15, 0, 0x26, 0xff, 0, 5, 7, 0x19, 0, 0x29, 0xff, 0x81, 0, 0xc0,
];
const PLACES: u8 = 0;
const DEVICES: u8 = 1;
/// The first of those that others are held with.
const HOLDS: u8 = 0xe0;

pub struct Hands {
    /// Of the pictures.
    size: (u32, u32),
    /// The one that is down.
    held: Option<MouseButton>,
    /// What the wheel has turned, until it is a whole click.
    turned: (f32, f32),
    with: u8,
    down: Vec<u8>,
}

#[derive(Clone, Copy)]
enum What {
    Down = 0,
    Up = 1,
    Move = 2,
    WheelUp = 6,
    WheelRight = 7,
}

impl Default for Hands {
    fn default() -> Self {
        Self { size: (1920, 1080), held: None, turned: (0.0, 0.0), with: 0, down: vec![] }
    }
}

impl Hands {
    pub fn set_size(&mut self, size: (u32, u32)) {
        self.size = size;
    }

    /// To be said before anything else.
    pub fn begin() -> Vec<u8> {
        device(1, &KEYBOARD)
    }

    /// Something was done in the window.
    pub fn on(&mut self, m: &Msg) -> Vec<u8> {
        match *m {
            Msg::ScreenMove { x, y, .. } => self.place(What::Move, (x, y), false),
            Msg::ScreenTouch { x, y, button, down, .. } => {
                // There are only these two, and one at a time.
                let taken = if down { self.held.is_some() } else { self.held != Some(button) };
                if taken || button == MouseButton::Middle {
                    return vec![];
                }
                self.held = down.then_some(button);
                self.place(if down { What::Down } else { What::Up }, (x, y), button == MouseButton::Right)
            }
            Msg::ScreenWheel { dx, dy, .. } => {
                self.turned = (self.turned.0 - dx, self.turned.1 + dy);
                let whole = (self.turned.0.trunc(), self.turned.1.trunc());
                self.turned = (self.turned.0 - whole.0, self.turned.1 - whole.1);
                [(What::WheelUp, whole.1), (What::WheelRight, whole.0)].into_iter().filter(|w| w.1 != 0.0).flat_map(|(what, by)| {
                    let n = 1 << 14 | u16::from(by > 0.0) << 13 | (by.abs() as u16).min(100);
                    say(what, &n.to_be_bytes())
                }).collect()
            }
            _ => vec![],
        }
    }

    /// Two places at once are the right button there.
    fn place(&self, what: What, at: (f32, f32), right: bool) -> Vec<u8> {
        let part = |v: f32, all: u32| ((v.clamp(0.0, 1.0) * all as f32) as u32).min(all.saturating_sub(1)) as u16;
        let (x, y) = (part(at.0, self.size.0).to_be_bytes(), part(at.1, self.size.1).to_be_bytes());
        let mut d = vec![1 + u8::from(right)];
        (0..=u8::from(right)).for_each(|n| d.extend([n, x[0], x[1], y[0], y[1]]));
        say(what, &d)
    }

    /// A key by its number in the tables of USB.
    pub fn key(&mut self, key: u8, down: bool) -> Vec<u8> {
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
        let mut r = [0; 8];
        r[0] = self.with;
        r[2..2 + self.down.len()].copy_from_slice(&self.down);
        device(0, &r)
    }

    /// The window is no longer the one that is typed in.
    pub fn no_keys(&mut self) -> Vec<u8> {
        if self.with == 0 && self.down.is_empty() {
            return vec![];
        }
        (self.with, self.down) = (0, vec![]);
        device(0, &[0; 8])
    }
}

fn say(what: What, data: &[u8]) -> Vec<u8> {
    let n = (data.len() as u16).to_be_bytes();
    packet(PLACES, &[&[what as u8, n[0], n[1]], data].concat())
}

/// `usage`: 1 for how it describes itself, 0 for what it says.
fn device(usage: u8, data: &[u8]) -> Vec<u8> {
    const USB: u8 = 1;
    const KEYS: u8 = 0;
    let n = (data.len() as u16).to_be_bytes();
    packet(DEVICES, &[&[USB, KEYS, usage, n[0], n[1]], data].concat())
}

fn packet(kind: u8, body: &[u8]) -> Vec<u8> {
    // It has to be even.
    let odd = body.len() % 2;
    let n = ((4 + body.len() + odd) as u16).to_be_bytes();
    let mut p = [&[0, kind, n[0], n[1]], body].concat();
    p.resize(p.len() + odd, 0);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(button: MouseButton, down: bool, x: f32) -> Msg {
        Msg::ScreenTouch { id: String::new(), n: 0, x, y: 0.5, button, down, vx: 0.0, vy: 0.0, with: 0 }
    }

    #[test]
    fn a_click_is_a_place() {
        let mut h = Hands::default();
        assert_eq!(h.on(&touch(MouseButton::Left, true, 0.5)), [0, 0, 0, 14, 0, 0, 6, 1, 0, 3, 0xc0, 2, 0x1c, 0]);
        // Nothing else goes down meanwhile, and it goes up only once.
        assert!(h.on(&touch(MouseButton::Right, true, 0.5)).is_empty());
        assert!(h.on(&touch(MouseButton::Right, false, 0.5)).is_empty());
        assert_eq!(h.on(&touch(MouseButton::Left, false, 1.0)), [0, 0, 0, 14, 1, 0, 6, 1, 0, 7, 0x7f, 2, 0x1c, 0]);
        assert!(h.on(&touch(MouseButton::Left, false, 1.0)).is_empty());
        assert!(h.on(&touch(MouseButton::Middle, true, 0.5)).is_empty());
        // The right one is two at once.
        assert_eq!(h.on(&touch(MouseButton::Right, true, 0.0)), [0, 0, 0, 18, 0, 0, 11, 2, 0, 0, 0, 2, 0x1c, 1, 0, 0, 2, 0x1c]);
        h.on(&touch(MouseButton::Right, false, 0.0));
        h.set_size((1280, 720));
        assert_eq!(h.on(&Msg::ScreenMove { id: String::new(), n: 0, x: 0.5, y: 0.5 }), [0, 0, 0, 14, 2, 0, 6, 1, 0, 2, 0x80, 1, 0x68, 0]);
    }

    #[test]
    fn a_wheel_turns_by_whole_clicks() {
        let turn = |dx, dy| Msg::ScreenWheel { id: String::new(), x: 0.0, y: 0.0, dx, dy, with: 0 };
        let mut h = Hands::default();
        assert!(h.on(&turn(0.0, 0.5)).is_empty());
        assert_eq!(h.on(&turn(0.0, 0.5)), [0, 0, 0, 10, 6, 0, 2, 0x60, 1, 0]);
        assert_eq!(h.on(&turn(0.0, -3.0)), [0, 0, 0, 10, 6, 0, 2, 0x40, 3, 0]);
        // More than 0 is to the left here, and to the right there.
        assert_eq!(h.on(&turn(1.0, 0.0)), [0, 0, 0, 10, 7, 0, 2, 0x40, 1, 0]);
    }

    #[test]
    fn keys_are_held_until_they_go_up() {
        let mut h = Hands::default();
        let what = |p: Vec<u8>| {
            assert_eq!(p[..9], [0, 1, 0, 18, 1, 0, 0, 0, 8]);
            p[9..17].to_vec()
        };
        assert_eq!(what(h.key(0xe1, true)), [2, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(what(h.key(4, true)), [2, 0, 4, 0, 0, 0, 0, 0]);
        assert_eq!(what(h.key(4, true)), [2, 0, 4, 0, 0, 0, 0, 0]);
        assert_eq!(what(h.key(4, false)), [2, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(what(h.no_keys()), [0; 8]);
        assert!(h.no_keys().is_empty());
        // The first of seven has to give way.
        (5..12).for_each(|k| drop(h.key(k, true)));
        assert_eq!(what(h.key(11, true)), [0, 0, 6, 7, 8, 9, 10, 11]);
        assert_eq!(Hands::begin()[..9], [0, 1, 0, 56, 1, 0, 1, 0, 46]);
    }
}
