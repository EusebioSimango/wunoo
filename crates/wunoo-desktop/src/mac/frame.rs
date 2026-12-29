//! The bar above a window, in the colour of what is below it.

use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSColor, NSView};
use slint::winit_030::winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};

/// Red, green and blue. The words on it a Mac chooses itself.
pub fn colour(w: &Window, bar: [u8; 3], _words: [u8; 3]) {
    let Ok(RawWindowHandle::AppKit(h)) = w.window_handle().map(|h| h.as_raw()) else { return };
    if MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: it is there as long as the window is, and this is its thread.
    let Some(view) = (unsafe { Retained::retain(h.ns_view.as_ptr().cast::<NSView>()) }) else { return };
    let Some(window) = view.window() else { return };
    let [r, g, b] = bar.map(|c| f64::from(c) / 255.);
    window.setTitlebarAppearsTransparent(true);
    window.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.)));
}
