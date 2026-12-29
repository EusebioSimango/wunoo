//! Tries all that can be tried without a phone, for whoever builds it.

use std::{process::ExitCode, sync::mpsc, time::Duration};

use anyhow::{Context, Result, ensure};
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE},
};

use crate::{
    hands, plugged,
    report::{path, say},
    theirs,
    window::{Did, Window, number},
};

pub fn run(window: &Window) -> ExitCode {
    // Whoever builds it has no Wi-Fi, so this only must not break.
    say(&format!("listens: {:?}", theirs::try_listen()));
    let r = keys().and_then(|()| hands::check()).and_then(|()| plugged::check()).and_then(|()| does(window));
    say(&format!("the mouse and the keys: {r:?}"));
    println!("{}", std::fs::read_to_string(path()).unwrap_or_default());
    if r.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Escape, 1, Q, Enter, left Ctrl, A, left Shift, Z, Space, and up among the others.
fn keys() -> Result<()> {
    for (key, further, is) in [
        (0x01, false, 0x29), (0x02, false, 0x1e), (0x10, false, 0x14), (0x1c, false, 0x28), (0x1d, false, 0xe0), (0x1e, false, 0x04),
        (0x2a, false, 0xe1), (0x2c, false, 0x1d), (0x39, false, 0x2c), (0x48, true, 0x52),
    ] {
        ensure!(number(key, further) == Some(is), "the key {key:#x} has another number");
    }
    ensure!(number(0, false).is_none() && number(0x60, false).is_none(), "there are no such keys");
    Ok(())
}

/// What is done in the window arrives, in its order.
fn does(window: &Window) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    window.hands(tx);
    let at = 300 << 16 | 400;
    for (what, w, l) in [
        (WM_MOUSEMOVE, 0, at), (WM_LBUTTONDOWN, 1, at), (WM_LBUTTONUP, 0, at), (WM_KEYDOWN, 0x41, 0x1e << 16), (WM_KEYUP, 0x41, 3 << 30 | 0x1e << 16),
    ] {
        // SAFETY: only numbers, to a window of this program.
        unsafe { PostMessageW(Some(window.at()), what, WPARAM(w), LPARAM(l))? };
    }
    let mut seen = vec![];
    while seen.len() < 4 {
        match rx.recv_timeout(Duration::from_secs(5)).context("the window does not say what is done in it")? {
            Did::Button(n, down) => seen.push((n, down)),
            Did::Key(k, down) => seen.push((k, down)),
            Did::Move(x, y) => ensure!((0.0..1.0).contains(&x) && (0.0..1.0).contains(&y), "the mouse is elsewhere: {x}, {y}"),
            Did::Wheel(..) | Did::Left => {}
        }
    }
    window.no_hands();
    ensure!(seen == [(0, true), (0, false), (4, true), (4, false)], "it says something else: {seen:?}");
    Ok(())
}
