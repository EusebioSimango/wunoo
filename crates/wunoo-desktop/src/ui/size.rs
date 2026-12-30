//! How large everything is: as large as this computer has its text, and as somebody has chosen for
//! Wunoo. A window then takes a point to be so much larger. What is in it has less room for itself, as in
//! a small window, and finds its place there in the same way.

use slint::{
    ComponentHandle, PhysicalSize, Timer, Window, platform,
    winit_030::{
        WinitWindowAccessor,
        winit::{
            event::{KeyEvent, WindowEvent},
            keyboard::{Key, ModifiersState},
        },
    },
};
use std::{cell::Cell, time::Duration};

/// In percent. In between are those that browsers have, too.
const STEPS: [u16; 8] = [80, 90, 100, 110, 125, 150, 175, 200];
/// What a window needs, in points, whatever their size, see `ui/main.slint`.
const LEAST: (f32, f32) = (360.0, 480.0);
/// The bar of the desktop, and the frame.
const AROUND: f32 = 0.88;

thread_local! {
    static TEXT: Cell<f32> = const { Cell::new(1.0) };
    static OWN: Cell<u16> = const { Cell::new(100) };
}

/// This computer has its text so large. Whether that is new.
pub(super) fn text(by: f32) -> bool {
    let by = if by.is_finite() { by.clamp(0.5, 3.0) } else { 1.0 };
    TEXT.replace(by) != by
}

/// Somebody has chosen it for Wunoo, in percent. Whether that is new.
pub(super) fn own(percent: u16) -> bool {
    let percent = if percent == 0 { 100 } else { percent.clamp(STEPS[0], STEPS[STEPS.len() - 1]) };
    OWN.replace(percent) != percent
}

pub(super) fn now() -> u16 {
    OWN.get()
}

/// The next one, larger or smaller.
pub(super) fn step(now: u16, larger: bool) -> u16 {
    let now = if now == 0 { 100 } else { now };
    if larger { STEPS.into_iter().find(|s| *s > now) } else { STEPS.into_iter().rev().find(|s| *s < now) }.unwrap_or(now)
}

/// Never so large that the window would not fit on a monitor of `room` dots, where a point has `one`.
fn by(text: f32, own: u16, one: f32, room: (f32, f32)) -> f32 {
    let most = (room.0 * AROUND / LEAST.0).min(room.1 * AROUND / LEAST.1) / one;
    (text * f32::from(own) / 100.0).min(most.max(1.0))
}

/// Ctrl with + or -, or with 0 for as it was, as in browsers. On a Mac it is another key.
pub(super) fn wanted(e: &KeyEvent, held: ModifiersState) -> Option<u16> {
    let key = if cfg!(target_os = "macos") { ModifiersState::SUPER } else { ModifiersState::CONTROL };
    // On many keyboards the plus needs the other one.
    if !e.state.is_pressed() || held - ModifiersState::SHIFT != key {
        return None;
    }
    let Key::Character(c) = &e.logical_key else { return None };
    asked(c, OWN.get())
}

fn asked(key: &str, now: u16) -> Option<u16> {
    match key {
        "+" | "=" => Some(step(now, true)),
        "-" | "_" => Some(step(now, false)),
        "0" => Some(100),
        _ => None,
    }
}

/// By how much this window is larger than the system has it, after making it so. The window itself
/// stays as large as it is, unless that is too small now.
pub(super) fn settle(w: &Window) -> f32 {
    // Somebody tries something else.
    if std::env::var_os("SLINT_SCALE_FACTOR").is_some() {
        return 1.0;
    }
    let of = w.with_winit_window(|w| {
        let room = w.current_monitor().or_else(|| w.primary_monitor()).map(|m| m.size());
        (w.scale_factor() as f32, room.map_or((f32::MAX, f32::MAX), |r| (r.width as f32, r.height as f32)))
    });
    let Some((one, room)) = of.filter(|(one, _)| *one > 0.0) else { return 1.0 };
    let by = by(TEXT.get(), OWN.get(), one, room);
    let to = one * by;
    if (w.scale_factor() - to).abs() > 0.001 {
        let size = w.size();
        let _ = w.dispatch_event_with_result(platform::WindowEvent::ScaleFactorChanged { scale_factor: to });
        let _ = w.dispatch_event_with_result(platform::WindowEvent::Resized { size: size.to_logical(to) });
        w.request_redraw();
    }
    by
}

/// The same for the one that has all pages, which must not become too small for them.
pub(super) fn settle_main(w: &Window) {
    settle(w);
    let (size, one) = (w.size(), w.scale_factor());
    let least = PhysicalSize::new((LEAST.0 * one).ceil() as u32, (LEAST.1 * one).ceil() as u32);
    if size.width > 0 && (size.width < least.width || size.height < least.height) {
        w.set_size(PhysicalSize::new(size.width.max(least.width), size.height.max(least.height)));
    }
}

/// The same for a small one that is as large as what is in it.
pub(super) fn settle_small(w: &Window) {
    let size = w.size().to_logical(w.scale_factor());
    let was = w.scale_factor();
    settle(w);
    if (w.scale_factor() - was).abs() > 0.001 {
        w.set_size(dots(size.width, size.height, w.scale_factor()));
    }
}

/// A size in points as a window has to be told: what it makes of points itself, it makes as if nothing
/// had been made larger.
pub(super) fn dots(width: f32, height: f32, one: f32) -> PhysicalSize {
    PhysicalSize::new((width * one).round() as u32, (height * one).round() as u32)
}

/// Whatever the system says about the size, it says it without knowing of this.
pub(super) fn heard<T: ComponentHandle + 'static>(w: &slint::Weak<T>, e: &WindowEvent) {
    if matches!(e, WindowEvent::ScaleFactorChanged { .. } | WindowEvent::Resized(_) | WindowEvent::Focused(true)) {
        let w = w.clone();
        // Once the window itself has heard it.
        Timer::single_shot(Duration::ZERO, move || if let Some(w) = w.upgrade() { settle_main(w.window()) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_up_and_down_and_ends() {
        assert_eq!([step(100, true), step(100, false), step(200, true), step(80, false)], [110, 90, 200, 80]);
        // From an older or a newer Wunoo.
        assert_eq!([step(0, true), step(130, true), step(130, false)], [110, 150, 125]);
        assert_eq!(["+", "=", "-", "0", "k"].map(|k| asked(k, 125)), [Some(150), Some(150), Some(110), Some(100), None]);
    }

    #[test]
    fn a_window_always_fits() {
        assert!((by(1.25, 100, 1.0, (1920.0, 1080.0)) - 1.25).abs() < 0.001);
        assert!((by(1.0, 80, 1.0, (1920.0, 1080.0)) - 0.8).abs() < 0.001);
        // All that a small screen has room for, and no smaller than usual because of that.
        let small = by(2.25, 200, 1.0, (1366.0, 768.0));
        assert!(small > 1.3 && LEAST.1 * small < 768.0 * 0.9);
        assert!((by(2.0, 100, 2.0, (1366.0, 768.0)) - 1.0).abs() < 0.001);
        assert!((by(2.0, 100, 1.0, (f32::MAX, f32::MAX)) - 2.0).abs() < 0.001);
    }
}
