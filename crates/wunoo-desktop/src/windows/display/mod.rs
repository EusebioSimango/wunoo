//! This computer as a wireless display, for a phone that shows its screen as it would on a
//! television: a Samsung with DeX, or any other that knows Miracast. Nothing is needed on the phone.
//! Windows is the display, and gives the picture and the sound to Wunoo.

mod aim;
mod hands;
pub mod link;
mod plugged;
mod window;

/// Here the mouse and the keyboard do not go through a window of the interface.
#[derive(Clone)]
pub enum Way {}

impl Way {
    pub fn key(&self, _: u8, _: bool) {
        match *self {}
    }

    pub fn no_keys(&self) {
        match *self {}
    }
}
