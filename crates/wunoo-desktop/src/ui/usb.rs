//! The keys of this keyboard by the numbers that USB has for them, whatever is printed on them.

use slint::winit_030::winit::keyboard::{KeyCode, PhysicalKey};

pub const F11: u8 = 0x44;

pub fn number(key: PhysicalKey) -> Option<u8> {
    use KeyCode::*;
    let PhysicalKey::Code(k) = key else { return None };
    /// In the order in which they are numbered.
    const FROM_A: [KeyCode; 94] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW,
        KeyX, KeyY, KeyZ, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Digit0, Enter, Escape, Backspace, Tab, Space,
        Minus, Equal, BracketLeft, BracketRight, Backslash, Backslash, Semicolon, Quote, Backquote, Comma, Period, Slash, CapsLock, F1, F2, F3, F4,
        F5, F6, F7, F8, F9, F10, KeyCode::F11, F12, PrintScreen, ScrollLock, Pause, Insert, Home, PageUp, Delete, End, PageDown, ArrowRight,
        ArrowLeft, ArrowDown, ArrowUp, NumLock, NumpadDivide, NumpadMultiply, NumpadSubtract, NumpadAdd, NumpadEnter, Numpad1, Numpad2, Numpad3,
        Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9,
    ];
    const HOLDS: [KeyCode; 8] = [ControlLeft, ShiftLeft, AltLeft, SuperLeft, ControlRight, ShiftRight, AltRight, SuperRight];
    let at = |all: &[KeyCode], first: u8| all.iter().position(|c| *c == k).map(|i| first + i as u8);
    at(&FROM_A, 4).or_else(|| at(&HOLDS, 0xe0)).or(match k {
        Numpad0 => Some(0x62),
        NumpadDecimal => Some(0x63),
        IntlBackslash => Some(0x64),
        ContextMenu => Some(0x65),
        NumpadEqual => Some(0x67),
        IntlRo => Some(0x87),
        KanaMode => Some(0x88),
        IntlYen => Some(0x89),
        Convert => Some(0x8a),
        NonConvert => Some(0x8b),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_numbers_of_usb() {
        let n = |k| number(PhysicalKey::Code(k));
        for (key, is) in [
            (KeyCode::KeyA, 4), (KeyCode::Digit1, 0x1e), (KeyCode::Enter, 0x28), (KeyCode::Backslash, 0x31), (KeyCode::Semicolon, 0x33),
            (KeyCode::CapsLock, 0x39), (KeyCode::F11, F11), (KeyCode::PrintScreen, 0x46), (KeyCode::ArrowUp, 0x52), (KeyCode::NumLock, 0x53),
            (KeyCode::Numpad9, 0x61), (KeyCode::Numpad0, 0x62), (KeyCode::AltRight, 0xe6),
        ] {
            assert_eq!(n(key), Some(is), "{key:?}");
        }
        assert_eq!(n(KeyCode::Fn), None);
    }
}
