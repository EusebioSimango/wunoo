//! While another device hears this computer, it is silent itself.

use parking_lot::Mutex;

use crate::system::volume;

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
