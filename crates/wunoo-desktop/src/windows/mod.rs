//! Integration with a Windows session.
//!
//! What Wunoo cannot do here yet is in `later.rs` above, all in one place. It says so to whoever asks for
//! it, and nothing else in Wunoo has to know.

pub mod bin;
pub mod clipboard;
pub mod display;
pub mod drag;
pub mod driver;
pub mod elsewhere;
pub mod frame;
pub mod handsfree;
pub mod hurry;
pub mod input;
pub mod install;
mod keyboard;
pub mod lan;
pub mod media;
pub mod motion;
pub mod mount;
pub mod news;
pub mod notify;
pub mod paste;
mod post;
pub mod power;
pub mod programs;
pub mod reach;
pub mod screen;
pub mod session;
pub mod shortcut;
pub mod sound;
pub mod thumbs;
pub mod tray;
pub mod volume;
pub mod webcam;

pub use crate::later::{microphone, near, pinch, portal, radio, relay};

use std::{
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use windows::core::{HSTRING, RuntimeType};
use windows_future::{AsyncStatus, IAsyncOperation};

/// What people call it, and where they look for files.
pub const NAME: &str = "Windows";
pub const FILES: &str = "the Explorer";

/// Windows does some things only for programs with a name, and shows it with their messages.
pub const ID: &str = "app.wunoo";

/// Held by tests that move the mouse. There is only one.
#[cfg(test)]
static MOUSE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Whose window is there, for a test that finds another one than its own.
#[cfg(test)]
fn whose(x: i32, y: i32) -> (u32, String) {
    use windows::Win32::{
        Foundation::POINT,
        UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, WindowFromPoint},
    };
    let (mut whose, mut class, mut title) = (0, [0; 100], [0; 100]);
    // SAFETY: only numbers, and it writes there.
    let (c, t) = unsafe {
        let w = GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT);
        GetWindowThreadProcessId(w, Some(&mut whose));
        (GetClassNameW(w, &mut class) as usize, GetWindowTextW(w, &mut title) as usize)
    };
    (whose, format!("{} \"{}\" of program {whose}", String::from_utf16_lossy(&class[..c]), String::from_utf16_lossy(&title[..t])))
}

/// Held by tests that copy something. There is only one clipboard.
#[cfg(test)]
static COPIES: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// What Windows does in its own time. It may never come back, so nobody waits for longer than so
/// many seconds.
fn soon<T: RuntimeType + 'static>(what: &str, does: windows::core::Result<IAsyncOperation<T>>, most: u64) -> Result<T> {
    let does = does.with_context(|| format!("Windows does not do this: {what}"))?;
    let begun = Instant::now();
    while does.Status()? == AsyncStatus::Started {
        if begun.elapsed() > Duration::from_secs(most) {
            let _ = does.Cancel();
            bail!("Windows does not answer: {what}");
        }
        thread::sleep(Duration::from_millis(20));
    }
    does.GetResults().with_context(|| format!("Windows could not do this: {what}"))
}

/// Text as Windows takes it.
fn wide(s: impl AsRef<std::ffi::OsStr>) -> HSTRING {
    HSTRING::from(s.as_ref())
}
