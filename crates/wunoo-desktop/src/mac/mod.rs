//! Integration with a Mac.
//!
//! What Wunoo cannot do here yet is in `later.rs` above, and what others than Linux can do already
//! in `later.rs` here. It says so to whoever asks for it, and nothing else in Wunoo has to know.

pub mod bin;
pub mod clipboard;
pub mod driver;
pub mod frame;
pub mod hurry;
pub mod input;
pub mod install;
mod keyboard;
mod keys;
pub mod lan;
mod later;
pub mod media;
pub mod motion;
pub mod mount;
pub mod news;
pub mod notify;
/// What was copied on another device is put up here for whoever pastes it, as on Linux.
#[path = "../linux/paste.rs"]
pub mod paste;
pub mod power;
pub mod programs;
pub mod reach;
pub mod screen;
mod services;
pub mod session;
pub mod shortcut;
pub mod sound;
pub mod thumbs;
pub mod tray;
#[path = "../windows/together.rs"]
pub mod together;
pub mod volume;

pub use crate::later::{elsewhere, microphone, near, pinch, portal, radio, relay, webcam};
pub use later::{display, drag, handsfree};

/// What people call it.
pub const NAME: &str = "a Mac";
/// The Mac knows programs by such a name.
pub const ID: &str = "app.wunoo";

/// Held by tests that copy something. There is only one clipboard.
#[cfg(test)]
static COPIES: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// And by those that move the mouse.
#[cfg(test)]
static MOUSE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

mod offer {
    /// Says where they are, as soon as somebody wants to know.
    pub type Files = std::sync::Arc<dyn Fn() -> anyhow::Result<Vec<std::path::PathBuf>> + Send + Sync>;
}

/// A Mac lets only one thread touch what is on the screen. It does so in its own time.
fn on_main(what: impl FnOnce(objc2::MainThreadMarker) + Send + 'static) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        if let Some(m) = objc2::MainThreadMarker::new() {
            what(m);
        }
    });
}
