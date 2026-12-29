//! What brings a screen over gets its turn first, also when this computer is busy with much else.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use windows::Win32::System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, NORMAL_PRIORITY_CLASS, PROCESS_CREATION_FLAGS, SetPriorityClass};

static HURRIES: AtomicUsize = AtomicUsize::new(0);

/// Lasts for as long as there is one of these.
pub struct Hurry(());

fn set(to: PROCESS_CREATION_FLAGS) {
    // SAFETY: changes nothing but when this program gets its turn.
    let _ = unsafe { SetPriorityClass(GetCurrentProcess(), to) };
}

impl Hurry {
    pub fn begin() -> Self {
        if HURRIES.fetch_add(1, Relaxed) == 0 {
            set(ABOVE_NORMAL_PRIORITY_CLASS);
        }
        Self(())
    }
}

impl Drop for Hurry {
    fn drop(&mut self) {
        if HURRIES.fetch_sub(1, Relaxed) == 1 {
            set(NORMAL_PRIORITY_CLASS);
        }
    }
}
