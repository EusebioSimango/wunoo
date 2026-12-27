//! Where the pointer is and what it looks like, for whoever draws it on another device.

use std::{
    collections::HashSet,
    os::fd::AsRawFd,
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use image::ImageEncoder;
use parking_lot::Mutex;
use wunoo_core::{PointerShape, Show};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xfixes::{ConnectionExt as _, CursorNotifyMask},
        xinput::{ConnectionExt as _, Device, EventMask, XIEventMask},
        xproto::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use super::grab::Area;

/// As often as anyone sees it move.
const EVERY: Duration = Duration::from_millis(8);
/// Where that would take a good part of what the link carries.
const EVERY_IF_THIN: Duration = Duration::from_millis(33);
const THIN: u32 = 1_000_000;
/// Said again after it stopped, as it may have got lost.
const AGAIN: [Duration; 3] = [Duration::from_millis(60), Duration::from_millis(250), Duration::from_secs(1)];
/// Some programs move it without any device saying so.
const LOOK_ANYWAY: Duration = Duration::from_millis(100);

/// What it looks like.
#[derive(Debug, Clone, Default)]
pub struct Shape {
    pub size: (u16, u16),
    /// The dot that points.
    pub hot: (u16, u16),
    /// Red, green, blue and how much of it covers what is behind, which the others are multiplied with.
    pub dots: Vec<u8>,
}

/// Whoever knows where it is.
pub trait Mouse {
    /// What it looks like, if it was not asked for this one yet.
    fn shape(&mut self) -> Result<Option<Shape>>;
    /// Where it is on what is shown, from 0 to 1, if it is there at all.
    fn at(&mut self) -> Result<Option<(f32, f32)>>;
    /// Waits until something may have happened to it, but not longer than that.
    fn wait(&mut self, at_most: Duration) -> Result<()>;
}

/// Says it to those who see the screen, until `stop`.
pub fn follow(show: &Show, mut mouse: impl Mouse, stop: &AtomicBool) -> Result<()> {
    let (mut known, mut shape) = (HashSet::new(), 0);
    // What was said last, when, and how often again since.
    let mut said: Option<((f32, f32, u32), Instant, usize)> = None;
    while !stop.load(Relaxed) {
        if let Some(s) = mouse.shape()? {
            shape = number(&s);
            // There they remember all that they have seen.
            if known.insert(shape) {
                show.shape(PointerShape { id: shape, hot_x: s.hot.0, hot_y: s.hot.1, png: png(&s)? });
            }
        }
        let now = mouse.at()?.map_or((0.0, 0.0, 0), |(x, y)| (x, y, shape));
        let every = if show.rate() < THIN { EVERY_IF_THIN } else { EVERY };
        let mut wait = LOOK_ANYWAY;
        match &mut said {
            Some((what, when, again)) if *what == now => {
                let due = AGAIN[(*again).min(AGAIN.len() - 1)];
                if when.elapsed() >= due {
                    show.point(now.0, now.1, now.2);
                    (*when, *again) = (Instant::now(), *again + 1);
                } else {
                    wait = wait.min(due - when.elapsed());
                }
            }
            _ => {
                show.point(now.0, now.1, now.2);
                said = Some((now, Instant::now(), 0));
                // Whatever comes until then is one step.
                std::thread::sleep(every);
                wait = Duration::ZERO;
            }
        }
        mouse.wait(wait)?;
    }
    Ok(())
}

/// The one of X11.
pub struct Here {
    conn: RustConnection,
    root: u32,
    /// What is shown.
    area: Arc<Mutex<Area>>,
    /// It has another shape since it was asked for.
    other: bool,
}

impl Here {
    pub fn new(area: Arc<Mutex<Area>>) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
        let root = conn.setup().roots[screen].root;
        conn.xfixes_query_version(5, 0)?.reply()?;
        conn.xfixes_select_cursor_input(root, CursorNotifyMask::DISPLAY_CURSOR)?.check()?;
        conn.xinput_xi_query_version(2, 2)?.reply()?;
        let moves = EventMask { deviceid: Device::ALL_MASTER.into(), mask: vec![XIEventMask::RAW_MOTION] };
        conn.xinput_xi_select_events(root, &[moves])?.check()?;
        Ok(Self { conn, root, area, other: true })
    }
}

impl Mouse for Here {
    fn shape(&mut self) -> Result<Option<Shape>> {
        if !std::mem::take(&mut self.other) {
            return Ok(None);
        }
        let c = self.conn.xfixes_get_cursor_image()?.reply()?;
        let dots = c.cursor_image.iter().flat_map(|p| {
            let [b, g, r, a] = p.to_le_bytes();
            [r, g, b, a]
        });
        Ok(Some(Shape { size: (c.width, c.height), hot: (c.xhot, c.yhot), dots: dots.collect() }))
    }

    fn at(&mut self) -> Result<Option<(f32, f32)>> {
        let p = self.conn.query_pointer(self.root)?.reply()?;
        let (x, y, w, h) = *self.area.lock();
        let at = ((p.root_x as f32 - x as f32) / w as f32, (p.root_y as f32 - y as f32) / h as f32);
        Ok(Some(at).filter(is_on))
    }

    fn wait(&mut self, at_most: Duration) -> Result<()> {
        self.conn.flush()?;
        let mut event = self.conn.poll_for_event()?;
        if event.is_none() {
            let mut p = libc::pollfd { fd: self.conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one of them.
            unsafe { libc::poll(&mut p, 1, at_most.as_micros().div_ceil(1000) as i32) };
            event = self.conn.poll_for_event()?;
        }
        while let Some(e) = event {
            self.other |= matches!(e, Event::XfixesCursorNotify(_));
            event = self.conn.poll_for_event()?;
        }
        Ok(())
    }
}

pub fn is_on(at: &(f32, f32)) -> bool {
    (0.0..1.0).contains(&at.0) && (0.0..1.0).contains(&at.1)
}

/// The same for all that look the same, and never 0.
fn number(s: &Shape) -> u32 {
    let head = [s.size.0, s.size.1, s.hot.0, s.hot.1].into_iter().flat_map(u16::to_le_bytes);
    head.chain(s.dots.iter().copied()).fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193)).max(1)
}

fn png(s: &Shape) -> Result<Vec<u8>> {
    let px: Vec<u8> = s.dots.chunks_exact(4).flat_map(|d| {
        let of = |v: u8| if d[3] == 0 { 0 } else { (v as u32 * 255 / d[3] as u32).min(255) as u8 };
        [of(d[0]), of(d[1]), of(d[2]), d[3]]
    }).collect();
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out).write_image(&px, s.size.0.into(), s.size.1.into(), image::ExtendedColorType::Rgba8)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(dots: &[[u8; 4]]) -> Shape {
        Shape { size: (2, (dots.len() / 2) as u16), hot: (1, 0), dots: dots.concat() }
    }

    #[test]
    fn a_pointer_keeps_its_colours() {
        // Half transparent red, already multiplied, and nothing.
        let s = shape(&[[0x80, 0, 0, 0x80], [0; 4], [0x12, 0x34, 0x56, 255], [255; 4]]);
        let p = image::load_from_memory(&png(&s).unwrap()).unwrap().to_rgba8();
        assert_eq!(p.dimensions(), (2, 2));
        assert_eq!(p.as_raw()[..], [255, 0, 0, 128, 0, 0, 0, 0, 0x12, 0x34, 0x56, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn what_looks_the_same_is_the_same() {
        let (a, b) = (shape(&[[0, 0, 0, 255]; 4]), shape(&[[0, 0, 1, 255]; 4]));
        assert_eq!(number(&a), number(&shape(&[[0, 0, 0, 255]; 4])));
        assert_ne!(number(&a), number(&b));
        assert_ne!(number(&a), 0);
    }
}
