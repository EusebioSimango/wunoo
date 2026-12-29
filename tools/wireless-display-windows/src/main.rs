//! Finds out how a Windows computer can be a wireless display for a phone, such as a Samsung with
//! DeX, and be its mouse and keyboard. Windows is the display, and gives the picture away
//! ([`theirs`]). What the mouse and the keyboard do goes back on the same way ([`plugged`]).
//!
//! What came of it is written to a text file, without names and addresses.

#[cfg(not(windows))]
fn main() {
    eprintln!("This is for Windows. On Linux, Wunoo itself is a wireless display.");
    std::process::exit(1);
}

#[cfg(windows)]
mod check;
#[cfg(windows)]
mod hands;
#[cfg(windows)]
mod plugged;
#[cfg(windows)]
mod report;
#[cfg(windows)]
mod theirs;
#[cfg(windows)]
mod window;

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
        return check::run(&window);
    }

    say("This finds out how Wunoo can show DeX on Windows. It takes a few minutes.");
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
    if let Err(e) = theirs::run(&window) {
        say(&format!("It does not work here: {e:#}"));
    }
    window.clear();

    say("");
    say("If you have changed 'Projecting to this PC', you can put it back now.");
    say(&format!("That was all. Thank you! Please send this file: {}", report::path().display()));
    ask("Press Enter to close this.");
    ExitCode::SUCCESS
}
