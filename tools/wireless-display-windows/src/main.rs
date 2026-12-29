//! Finds out how a Windows computer can be a wireless display for a phone, such as a Samsung with
//! DeX. There are two ways, and only a real computer with a real phone can tell which one works:
//!
//! 1. Windows does it all, and gives the picture away ([`theirs`]).
//! 2. Windows only makes the link, and the rest is what Wunoo does on Linux ([`link`], [`ours`]).
//!
//! What came of it is written to a text file, without names and addresses.

#[cfg(not(windows))]
fn main() {
    eprintln!("This is for Windows. On Linux, Wunoo itself is a wireless display.");
    std::process::exit(1);
}

// What Wunoo has on Linux already, as it is. It knows these names from the core, of which nothing
// else is needed here.
#[cfg(windows)]
extern crate self as wunoo_core;
#[cfg(windows)]
#[path = "../../../crates/wunoo-desktop/src/linux/display/hands.rs"]
mod hands;
#[cfg(windows)]
#[path = "../../../crates/wunoo-desktop/src/linux/display/stream.rs"]
mod stream;
#[cfg(windows)]
#[path = "../../../crates/wunoo-desktop/src/linux/display/talk.rs"]
mod talk;

#[cfg(windows)]
mod check;
#[cfg(windows)]
mod link;
#[cfg(windows)]
mod ours;
#[cfg(windows)]
mod report;
#[cfg(windows)]
mod theirs;
#[cfg(windows)]
mod window;

#[cfg(windows)]
pub use wanted::*;

/// Of the core, what `hands` asks for.
#[cfg(windows)]
mod wanted {
    use proto::MouseButton;

    #[derive(Debug, Clone, Copy)]
    pub enum Msg {
        ScreenMove { x: f32, y: f32 },
        ScreenTouch { x: f32, y: f32, button: MouseButton, down: bool },
        ScreenWheel { dx: f32, dy: f32 },
        #[allow(dead_code, reason = "the core has many more")]
        Other,
    }

    pub mod proto {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum MouseButton {
            Left,
            Right,
            Middle,
        }
    }
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::process::{Command, ExitCode};

    use report::{ask, say, write};

    report::begin();
    // SAFETY: the first thing that this thread does with Windows.
    let _ = unsafe { windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED) };
    if let Ok(v) = Command::new("cmd").args(["/c", "ver"]).output() {
        write(String::from_utf8_lossy(&v.stdout).trim());
    }
    let window = match window::Window::open() {
        Ok(w) => w,
        Err(e) => {
            say(&format!("There is no window for the picture: {e:#}"));
            ask("Press Enter to close this.");
            return ExitCode::FAILURE;
        }
    };
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--check") {
        return check::run(&window, args.next().as_deref());
    }

    say("This finds out how Wunoo can show DeX on Windows. There are two tests, of a few minutes each.");
    say("Nothing is installed, and nothing is sent anywhere.");
    say("");
    say("Before you begin:");
    say("  - Wi-Fi is on, on this computer and on the phone. They need not be in the same network.");
    say("  - The mobile hotspot of this computer is off: it cannot go together with this.");
    say("  - The 'Wireless Display' app of Windows is closed.");
    say("  - If Windows asks whether this program may use the network, choose Allow.");
    say("");
    ask("Press Enter to begin.");

    say("");
    say("TEST 1: Windows does it all");
    if let Err(e) = theirs::run(&window) {
        say(&format!("Test 1 does not work here: {e:#}"));
    }
    window.clear();

    say("");
    say("TEST 2: Windows makes the link, and Wunoo does the rest");
    // As a display that waits to be asked, and as one that has a network of its own.
    for own in [false, true] {
        match link::run(&window, own) {
            Ok(true) => break,
            Ok(false) => {}
            Err(e) => say(&format!("That does not work here: {e:#}")),
        }
        window.clear();
        if !own {
            say("");
            say("Once more, in a slightly different way:");
        }
    }

    say("");
    say("If you have changed 'Projecting to this PC', you can put it back now.");
    say(&format!("That was all. Thank you! Please send this file: {}", report::path().display()));
    ask("Press Enter to close this.");
    ExitCode::SUCCESS
}
