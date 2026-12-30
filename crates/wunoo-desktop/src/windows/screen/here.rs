//! Where the pointer of Windows is, and what it looks like.

use std::{ffi::c_void, sync::Arc, thread, time::{Duration, Instant}};

use anyhow::{Context, Result};
use parking_lot::Mutex;
use windows::Win32::{
    Foundation::POINT,
    Graphics::Gdi::{BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, ReleaseDC},
    UI::WindowsAndMessaging::{CURSOR_SHOWING, CURSORINFO, GetCursorInfo, GetIconInfo, HCURSOR, ICONINFO},
};

use crate::film::{Area, pointer::{Mouse, Shape, is_on}};

/// Windows does not say when it moves, but asking takes next to nothing.
const EVERY: Duration = Duration::from_millis(8);

pub struct Here {
    /// What is shown.
    area: Arc<Mutex<Area>>,
    now: Now,
    /// The one whose looks were asked for.
    known: Option<isize>,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Now {
    at: (i32, i32),
    /// 0 if it is hidden.
    looks: isize,
}

impl Now {
    /// `None` while a question for an administrator is on the screen, or it is locked.
    fn ask() -> Option<Self> {
        let mut i = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        // SAFETY: writes there.
        unsafe { GetCursorInfo(&mut i) }.ok()?;
        let POINT { x, y } = i.ptScreenPos;
        Some(Self { at: (x, y), looks: if i.flags.0 & CURSOR_SHOWING.0 != 0 { i.hCursor.0 as isize } else { 0 } })
    }
}

impl Here {
    pub fn new(area: Arc<Mutex<Area>>) -> Result<Self> {
        Ok(Self { area, now: Now::ask().unwrap_or_default(), known: None })
    }
}

impl Mouse for Here {
    fn shape(&mut self) -> Result<Option<Shape>> {
        if self.now.looks == 0 || self.known == Some(self.now.looks) {
            return Ok(None);
        }
        self.known = Some(self.now.looks);
        // Programs may take theirs back at any time. Then there soon is another one.
        Ok(looks(HCURSOR(self.now.looks as *mut c_void)).inspect_err(|e| tracing::debug!("what the pointer looks like: {e:#}")).ok())
    }

    fn at(&mut self) -> Result<Option<(f32, f32)>> {
        let (x, y, w, h) = *self.area.lock();
        let at = ((self.now.at.0 as f32 - f32::from(x)) / f32::from(w), (self.now.at.1 as f32 - f32::from(y)) / f32::from(h));
        Ok(Some(at).filter(|a| self.now.looks != 0 && is_on(a)))
    }

    fn wait(&mut self, at_most: Duration) -> Result<()> {
        let until = Instant::now() + at_most;
        loop {
            let now = Now::ask().unwrap_or(Now { looks: 0, ..self.now });
            let left = until.saturating_duration_since(Instant::now());
            if now != self.now || left.is_zero() {
                self.now = now;
                return Ok(());
            }
            thread::sleep(left.min(EVERY));
        }
    }
}

fn looks(c: HCURSOR) -> Result<Shape> {
    let mut i = ICONINFO::default();
    // SAFETY: writes there. Both of its pictures are ours then, and given back below.
    unsafe {
        GetIconInfo(c.into(), &mut i)?;
        let r = shape(&i);
        let _ = DeleteObject(i.hbmMask.into());
        if !i.hbmColor.is_invalid() {
            let _ = DeleteObject(i.hbmColor.into());
        }
        r
    }
}

fn shape(i: &ICONINFO) -> Result<Shape> {
    let (w, h, mask) = dots(i.hbmMask)?;
    let hot = (i.xHotspot as u16, i.yHotspot as u16);
    if i.hbmColor.is_invalid() {
        // Both of its halves are in one, the first one above the other.
        let (cut, turn) = mask.split_at(mask.len() / 2);
        return Ok(Shape { size: (w as u16, (h / 2) as u16), hot, dots: two_colours(w, cut, turn) });
    }
    let (w, h, colours) = dots(i.hbmColor)?;
    Ok(Shape { size: (w as u16, h as u16), hot, dots: with_mask(&colours, &mask) })
}

/// Four bytes for each dot, from the top to the bottom: blue, green, red, and what covers.
fn dots(b: HBITMAP) -> Result<(usize, usize, Vec<u8>)> {
    let mut about = BITMAP::default();
    // SAFETY: writes there, as much as there is room for.
    unsafe {
        GetObjectW(b.into(), size_of::<BITMAP>() as i32, Some((&raw mut about).cast()));
        let (w, h) = (about.bmWidth, about.bmHeight);
        let mut to = vec![0; (w.max(0) * h.max(0) * 4) as usize];
        let mut how = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let screen = GetDC(None);
        let lines = GetDIBits(screen, b, 0, h as u32, Some(to.as_mut_ptr().cast()), &mut how, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        (lines > 0 && !to.is_empty()).then_some((w as usize, h as usize, to)).context("it has no picture")
    }
}

/// `cut` is white where it covers nothing. Older ones say how much each dot covers only there.
fn with_mask(colours: &[u8], cut: &[u8]) -> Vec<u8> {
    let says = colours.chunks_exact(4).any(|d| d[3] != 0);
    let each = |(d, c): (&[u8], &[u8])| {
        let a = if says { d[3] } else if c[0] == 0 { 255 } else { 0 };
        // Not all of them are multiplied with it, as they should be.
        [d[2].min(a), d[1].min(a), d[0].min(a), a]
    };
    colours.chunks_exact(4).zip(cut.chunks_exact(4)).flat_map(each).collect()
}

/// Black and white, and some dots turn whatever is behind them, as the one for text does. Nobody
/// can do that on another device, so they are black there, with white around them.
fn two_colours(w: usize, cut: &[u8], turn: &[u8]) -> Vec<u8> {
    let on = |of: &[u8], i: usize| of[i * 4] != 0;
    let all = cut.len() / 4;
    let turns = |i: usize| on(cut, i) && on(turn, i);
    let beside = |i: usize| {
        let (x, y) = ((i % w) as i32, (i / w) as i32);
        (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (x + dx, y + dy))).any(|(x, y)| (0..w as i32).contains(&x) && y >= 0 && (y as usize * w + x as usize) < all && turns(y as usize * w + x as usize))
    };
    (0..all).flat_map(|i| match (on(cut, i), on(turn, i)) {
        (false, false) | (true, true) => [0, 0, 0, 255],
        (false, true) => [255; 4],
        (true, false) if beside(i) => [255; 4],
        _ => [0; 4],
    }).collect()
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{IDC_ARROW, IDC_HAND, IDC_IBEAM, LoadCursorW};

    use super::*;

    #[test]
    fn those_of_windows_can_be_seen() {
        for (name, which) in [("arrow", IDC_ARROW), ("text", IDC_IBEAM), ("hand", IDC_HAND)] {
            // SAFETY: one of its own.
            let s = looks(unsafe { LoadCursorW(None, which) }.unwrap()).unwrap();
            let (w, h) = (usize::from(s.size.0), usize::from(s.size.1));
            assert_eq!(s.dots.len(), w * h * 4, "{name}");
            let covers = s.dots.chunks_exact(4).filter(|d| d[3] == 255).count();
            assert!(covers > 10 && covers < w * h / 2, "{name}: {covers} of {w}x{h}");
            assert!(s.dots.chunks_exact(4).any(|d| d == [255; 4]), "{name} is nowhere white");
            assert!(s.dots.chunks_exact(4).all(|d| d[..3].iter().all(|c| *c <= d[3])), "{name}");
            assert!(usize::from(s.hot.0) < w && usize::from(s.hot.1) < h, "{name}");
        }
    }

    #[test]
    fn what_turns_its_background_is_black_with_white_around() {
        let of = |s: &str| s.bytes().flat_map(|b| [if b == b'1' { 255 } else { 0 }; 4]).collect::<Vec<u8>>();
        let made = two_colours(5, &of("11111"), &of("00100"));
        assert_eq!(made, [[0; 4], [255; 4], [0, 0, 0, 255], [255; 4], [0; 4]].concat());
    }
}
