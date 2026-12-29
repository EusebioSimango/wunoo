//! The bar above a window, in the colours of what is below it. Windows 10 has no way for that, and leaves
//! it as it is.

use std::ffi::c_void;

use slint::winit_030::winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute},
};

/// Red, green and blue.
pub fn colour(w: &Window, bar: [u8; 3], words: [u8; 3]) {
    let Ok(RawWindowHandle::Win32(h)) = w.window_handle().map(|h| h.as_raw()) else { return };
    let at = HWND(h.hwnd.get() as *mut c_void);
    for (what, [r, g, b]) in [(DWMWA_CAPTION_COLOR, bar), (DWMWA_TEXT_COLOR, words)] {
        let c = u32::from_le_bytes([r, g, b, 0]);
        // SAFETY: a window of this thread, and four bytes, as Windows wants it.
        if let Err(e) = unsafe { DwmSetWindowAttribute(at, what, (&raw const c).cast(), 4) } {
            return tracing::trace!("the bar of the window keeps its colour: {e}");
        }
    }
}
