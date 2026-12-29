//! How others use the mouse and the keyboard of this computer. The user has to allow that in the
//! settings of the Mac first.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect};
use objc2_core_graphics::*;
use objc2_foundation::{NSDictionary, NSNumber, NSObject, NSString};
use wunoo_core::{MouseButton, say};

use super::{keys::{self, OPTION, SHIFT, named, on_keyboard}, portal::Allowed};
use crate::{film::Area, input::{Fake, Lend, PULL_STEP, Steps}};

/// Nobody wants to be told the same again and again.
const NOT_AGAIN: Duration = Duration::from_secs(20);
/// Two clicks within that time, and as close as that, are one that is double.
const DOUBLE: (Duration, f64) = (Duration::from_millis(500), 5.0);

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: *const NSString;
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(how: *const NSDictionary<NSString, NSObject>) -> u8;
}

pub fn everybody() -> Result<Box<dyn Fake>> {
    keys::learn();
    Ok(Box::new(Hands { wheel: Steps::default(), at: None, held: vec![], with: CGEventFlags(0), click: None, refused: None, told: None }))
}

/// A Mac gives nothing away for one screen alone.
pub fn given(_: Arc<Allowed>, _: Lend) -> Box<dyn Fake> {
    unreachable!("there is no such thing on a Mac")
}

fn all() -> Vec<CGDirectDisplayID> {
    let (mut all, mut n) = ([0; 16], 0);
    // SAFETY: writes no more than there is room for.
    unsafe { CGGetActiveDisplayList(all.len() as u32, all.as_mut_ptr(), &mut n) };
    all[..n as usize].to_vec()
}

fn monitors() -> Vec<CGRect> {
    all().into_iter().map(|d| CGDisplayBounds(d)).collect()
}

/// The one with the pointer.
pub(super) fn monitor() -> Result<CGDirectDisplayID> {
    let (all, at) = (all(), pointer());
    all.iter().find(|d| at.is_some_and(|p| within(&CGDisplayBounds(**d), p))).or(all.first()).copied().with_context(|| say!("This computer has no monitor"))
}

/// Where the pointer is.
pub(super) fn pointer() -> Option<CGPoint> {
    Some(CGEvent::location(Some(&*CGEvent::new(None)?)))
}

fn within(r: &CGRect, p: CGPoint) -> bool {
    p.x >= r.origin.x && p.y >= r.origin.y && p.x < r.origin.x + r.size.width && p.y < r.origin.y + r.size.height
}

/// The monitor with the pointer, and how large it is for those who use it.
pub(super) fn desk() -> Result<(Area, (f32, f32))> {
    let r = CGDisplayBounds(monitor()?);
    let (w, h) = (r.size.width, r.size.height);
    Ok(((r.origin.x as i16, r.origin.y as i16, w as u16, h as u16), (w as f32, h as f32)))
}

struct Hands {
    wheel: Steps,
    /// Where the pointer goes, until it is known to be there.
    at: Option<CGPoint>,
    held: Vec<MouseButton>,
    /// Shift and such, which every event has to tell again.
    with: CGEventFlags,
    /// When and where the last click was, and how many there were by then.
    click: Option<(Instant, CGPoint, i64)>,
    refused: Option<String>,
    told: Option<Instant>,
}

fn flag(key: u16) -> CGEventFlags {
    match key {
        56 | 60 => CGEventFlags::MaskShift,
        59 | 62 => CGEventFlags::MaskControl,
        58 | 61 => CGEventFlags::MaskAlternate,
        54 | 55 => CGEventFlags::MaskCommand,
        _ => CGEventFlags(0),
    }
}

fn character(sym: u32) -> Option<char> {
    match sym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(sym),
        0x0100_0000..=0x0110_ffff => char::from_u32(sym - 0x0100_0000),
        _ => None,
    }
}

impl Hands {
    /// Whether the user lets Wunoo do this. If not, the Mac asks them, and whoever tried hears of it.
    fn may(&mut self) -> bool {
        // SAFETY: only asks.
        if unsafe { AXIsProcessTrusted() } != 0 {
            return true;
        }
        if self.told.is_none_or(|t| t.elapsed() > NOT_AGAIN) {
            self.told = Some(Instant::now());
            self.refused = Some(say!("That Mac has to allow it first: Wunoo in System Settings, Privacy & Security, Accessibility"));
            // SAFETY: a name of the Mac, and one that says yes.
            unsafe {
                let yes: &NSObject = &NSNumber::new_bool(true);
                AXIsProcessTrustedWithOptions(&*NSDictionary::from_slices(&[&*kAXTrustedCheckOptionPrompt], &[yes]));
            }
        }
        false
    }

    fn post(&self, e: Option<CFRetained<CGEvent>>) {
        if let Some(e) = e {
            CGEvent::set_flags(Some(&e), self.with);
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&e));
        }
    }

    fn here(&self) -> CGPoint {
        self.at.or_else(pointer).unwrap_or(CGPoint { x: 0.0, y: 0.0 })
    }

    fn go(&mut self, to: CGPoint) {
        if !self.may() {
            return;
        }
        // Between monitors of different sizes there may be nothing.
        let all = monitors();
        let to = if all.iter().any(|r| within(r, to)) {
            to
        } else {
            let from = self.here();
            let r = all.iter().find(|r| within(r, from)).or(all.first());
            r.map_or(to, |r| CGPoint { x: to.x.clamp(r.origin.x, r.origin.x + r.size.width - 1.0), y: to.y.clamp(r.origin.y, r.origin.y + r.size.height - 1.0) })
        };
        self.at = Some(to);
        // Programs want to know that something is pulled.
        let (what, button) = match self.held.last() {
            None => (CGEventType::MouseMoved, CGMouseButton::Left),
            Some(MouseButton::Left) => (CGEventType::LeftMouseDragged, CGMouseButton::Left),
            Some(MouseButton::Right) => (CGEventType::RightMouseDragged, CGMouseButton::Right),
            Some(MouseButton::Middle) => (CGEventType::OtherMouseDragged, CGMouseButton::Center),
        };
        self.post(CGEvent::new_mouse_event(None, what, to, button));
    }

    fn key(&mut self, key: u16, down: bool) {
        let f = flag(key);
        if down { self.with |= f } else { self.with &= !f }
        self.post(CGEvent::new_keyboard_event(None, key, down));
    }

    /// One that has no key here.
    fn letter(&mut self, c: char) {
        let mut b = [0; 2];
        let units = c.encode_utf16(&mut b);
        for down in [true, false] {
            let e = CGEvent::new_keyboard_event(None, 0, down);
            // SAFETY: as many as there are.
            unsafe { CGEvent::keyboard_set_unicode_string(e.as_deref(), units.len() as _, units.as_ptr()) };
            self.post(e);
        }
    }
}

impl Fake for Hands {
    fn begin(&mut self) {
        self.at = None;
    }

    fn to(&mut self, (left, top, wide, high): Area, x: f32, y: f32) -> Result<()> {
        let at = |v: f32, from: i16, size: u16| f64::from(from) + f64::from((v.clamp(0.0, 1.0) * f32::from(size)).min(f32::from(size) - 1.0));
        self.go(CGPoint { x: at(x, left, wide), y: at(y, top, high) });
        Ok(())
    }

    fn by(&mut self, dx: f32, dy: f32) -> Result<()> {
        let from = self.here();
        self.go(CGPoint { x: from.x + f64::from(dx), y: from.y + f64::from(dy) });
        Ok(())
    }

    fn button(&mut self, button: MouseButton, down: bool) -> Result<()> {
        if !self.may() {
            return Ok(());
        }
        let at = self.here();
        self.held.retain(|b| *b != button);
        if down {
            self.held.push(button);
            let n = self.click.filter(|c| c.0.elapsed() < DOUBLE.0 && (c.1.x - at.x).hypot(c.1.y - at.y) < DOUBLE.1).map_or(1, |c| c.2 + 1);
            self.click = Some((Instant::now(), at, n));
        }
        let (what, button) = match (button, down) {
            (MouseButton::Left, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left),
            (MouseButton::Left, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left),
            (MouseButton::Right, true) => (CGEventType::RightMouseDown, CGMouseButton::Right),
            (MouseButton::Right, false) => (CGEventType::RightMouseUp, CGMouseButton::Right),
            (MouseButton::Middle, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center),
            (MouseButton::Middle, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center),
        };
        let e = CGEvent::new_mouse_event(None, what, at, button);
        // A Mac does not count them itself.
        CGEvent::set_integer_value_field(e.as_deref(), CGEventField::MouseEventClickState, self.click.map_or(1, |c| c.2));
        self.post(e);
        Ok(())
    }

    fn wheel(&mut self, right: f32, down: f32, _: bool) -> Result<()> {
        if !self.may() {
            return Ok(());
        }
        let (x, y) = self.wheel.add(right * PULL_STEP, down * PULL_STEP);
        if (x, y) != (0, 0) {
            self.post(CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, -y, -x, 0));
        }
        Ok(())
    }

    fn hold(&mut self, sym: u32, down: bool) -> Result<()> {
        if let Some(k) = named(sym).filter(|_| self.may()) {
            self.key(k, down);
        }
        Ok(())
    }

    fn stroke(&mut self, sym: u32, with: &[u32]) -> Result<()> {
        if !self.may() {
            return Ok(());
        }
        let mut held: Vec<u16> = with.iter().filter_map(|s| named(*s)).collect();
        // With Command and such it is the key that counts, and without them what comes of it.
        let alone = held.iter().all(|k| *k == SHIFT);
        let key = named(sym).map(|k| (k, 0)).or_else(|| on_keyboard(character(sym)?));
        let Some((key, needs)) = key else {
            if let Some(c) = character(sym).filter(|_| alone) {
                self.letter(c);
            }
            return Ok(());
        };
        if character(sym).is_some() && alone {
            // It is that character already, whatever was held to make it.
            held.clear();
        }
        for (bit, k) in [(1, SHIFT), (2, OPTION)] {
            if needs & bit != 0 && !held.contains(&k) {
                held.push(k);
            }
        }
        held.iter().for_each(|k| self.key(*k, true));
        self.key(key, true);
        self.key(key, false);
        held.iter().rev().for_each(|k| self.key(*k, false));
        Ok(())
    }

    fn refused(&mut self) -> Option<String> {
        self.refused.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the machine that this runs on allows it is up to its user.
    #[test]
    fn the_pointer_goes_where_it_is_told() {
        let mut h = everybody().unwrap();
        let (area, _) = desk().unwrap();
        println!("the monitor is {area:?}");
        h.to(area, 0.5, 0.25).unwrap();
        h.done().unwrap();
        if let Some(why) = h.refused() {
            return println!("not allowed here: {why}");
        }
        std::thread::sleep(Duration::from_millis(200));
        let p = pointer().unwrap();
        let want = (f64::from(area.0) + f64::from(area.2) / 2.0, f64::from(area.1) + f64::from(area.3) / 4.0);
        assert!((p.x - want.0).abs() <= 1.0 && (p.y - want.1).abs() <= 1.0, "{p:?} and not {want:?}");
    }
}
