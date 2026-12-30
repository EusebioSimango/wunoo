//! While another device hears this computer, it is silent itself.

use parking_lot::Mutex;
use wunoo_core::{Choir, Voice};

use crate::system::volume;

/// Where the sound of this computer goes: to one device, or to several at the same moment.
pub trait Says: Send + Sync {
    /// See [`Voice::say`].
    fn say(&self, samples: Vec<u8>) -> bool;
    fn is_heard(&self) -> bool;
}

impl Says for Voice {
    fn say(&self, samples: Vec<u8>) -> bool {
        self.say(samples)
    }
    fn is_heard(&self) -> bool {
        self.is_heard()
    }
}

impl Says for Choir {
    fn say(&self, samples: Vec<u8>) -> bool {
        self.say(samples)
    }
    fn is_heard(&self) -> bool {
        self.is_heard()
    }
}

/// The loudspeaker that was silenced, and how many want that.
static HUSH: Mutex<(usize, Option<volume::Silenced>)> = Mutex::new((0, None));

/// This computer is silent for as long as there is one of these. Whoever wants to hear it here
/// turns it on again, as always.
pub struct Hush;

impl Hush {
    pub fn new() -> Self {
        let mut h = HUSH.lock();
        h.0 += 1;
        if h.0 == 1 {
            h.1 = volume::silence();
        }
        Self
    }
}

impl Drop for Hush {
    fn drop(&mut self) {
        let mut h = HUSH.lock();
        h.0 -= 1;
        if h.0 == 0 && let Some(s) = h.1.take() {
            s.undo();
        }
    }
}
