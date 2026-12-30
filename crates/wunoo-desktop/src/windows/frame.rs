//! The bar above a window, in the colours of what is below it, and the corners of one without a bar. Windows 10
//! has no way for that, and leaves them as they are.

use std::{ffi::c_void, ptr};

use slint::winit_030::winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute},
};

fn set(w: &Window, all: &[(DWMWINDOWATTRIBUTE, u32)]) {
    let Ok(RawWindowHandle::Win32(h)) = w.window_handle().map(|h| h.as_raw()) else { return };
    let at = HWND(h.hwnd.get() as *mut c_void);
    for (what, v) in all {
        // SAFETY: a window of this thread, and four bytes, as Windows wants it.
        if let Err(e) = unsafe { DwmSetWindowAttribute(at, *what, ptr::from_ref(v).cast(), 4) } {
            return tracing::trace!("the window stays as Windows has it: {e}");
        }
    }
}

/// Red, green and blue.
pub fn colour(w: &Window, bar: [u8; 3], words: [u8; 3]) {
    let [bar, words] = [bar, words].map(|[r, g, b]| u32::from_le_bytes([r, g, b, 0]));
    set(w, &[(DWMWA_CAPTION_COLOR, bar), (DWMWA_TEXT_COLOR, words)]);
}

/// Windows does that by itself only for windows with a bar.
pub fn round(w: &Window) {
    set(w, &[(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32)]);
}
