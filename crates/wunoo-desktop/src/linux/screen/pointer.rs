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
        xfixes::{ConnectionExt as _, CursorNotifyMask, GetCursorImageReply},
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

/// Until `stop`. `area` is what is shown.
pub fn follow(show: &Show, area: &Mutex<Area>, stop: &Arc<AtomicBool>) -> Result<()> {
    let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
    let root = conn.setup().roots[screen].root;
    conn.xfixes_query_version(5, 0)?.reply()?;
    conn.xfixes_select_cursor_input(root, CursorNotifyMask::DISPLAY_CURSOR)?.check()?;
    conn.xinput_xi_query_version(2, 2)?.reply()?;
    let moves = EventMask { deviceid: Device::ALL_MASTER.into(), mask: vec![XIEventMask::RAW_MOTION] };
    conn.xinput_xi_select_events(root, &[moves])?.check()?;

    let mut shape = look(&conn, show, &mut HashSet::new())?;
    let mut known = HashSet::from([shape]);
    // What was said last, when, and how often again since.
    let mut said: Option<((f32, f32, u32), Instant, usize)> = None;
    while !stop.load(Relaxed) {
        let p = conn.query_pointer(root)?.reply()?;
        let (x, y, w, h) = *area.lock();
        let at = ((p.root_x as f32 - x as f32) / w as f32, (p.root_y as f32 - y as f32) / h as f32);
        let on = (0.0..1.0).contains(&at.0) && (0.0..1.0).contains(&at.1);
        let now = if on { (at.0, at.1, shape) } else { (0.0, 0.0, 0) };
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
        conn.flush()?;
        let mut p = libc::pollfd { fd: conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        let mut event = conn.poll_for_event()?;
        if event.is_none() {
            // SAFETY: one of them.
            unsafe { libc::poll(&mut p, 1, wait.as_micros().div_ceil(1000) as i32) };
            event = conn.poll_for_event()?;
        }
        let mut other = false;
        while let Some(e) = event {
            other |= matches!(e, Event::XfixesCursorNotify(_));
            event = conn.poll_for_event()?;
        }
        if other {
            shape = look(&conn, show, &mut known)?;
        }
    }
    Ok(())
}

/// What it looks like now, which is sent if it is not `known` there yet.
fn look(conn: &RustConnection, show: &Show, known: &mut HashSet<u32>) -> Result<u32> {
    let c = conn.xfixes_get_cursor_image()?.reply()?;
    let id = number(&c);
    if known.insert(id) {
        show.shape(PointerShape { id, hot_x: c.xhot, hot_y: c.yhot, png: png(&c)? });
    }
    Ok(id)
}

/// The same for all that look the same, and never 0.
fn number(c: &GetCursorImageReply) -> u32 {
    let all = [c.width.into(), c.height.into(), c.xhot.into(), c.yhot.into()].into_iter().chain(c.cursor_image.iter().copied());
    all.fold(0x811c_9dc5u32, |h, v| v.to_le_bytes().iter().fold(h, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193))).max(1)
}

fn png(c: &GetCursorImageReply) -> Result<Vec<u8>> {
    // Its colours are multiplied with their opacity.
    let px: Vec<u8> = c.cursor_image.iter().flat_map(|p| {
        let [b, g, r, a] = p.to_le_bytes();
        let of = |v: u8| if a == 0 { 0 } else { (v as u32 * 255 / a as u32).min(255) as u8 };
        [of(r), of(g), of(b), a]
    }).collect();
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out).write_image(&px, c.width.into(), c.height.into(), image::ExtendedColorType::Rgba8)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor(px: Vec<u32>) -> GetCursorImageReply {
        GetCursorImageReply { width: 2, height: (px.len() / 2) as u16, xhot: 1, yhot: 0, cursor_image: px, ..Default::default() }
    }

    #[test]
    fn a_pointer_keeps_its_colours() {
        // Half transparent red, already multiplied, and nothing.
        let c = cursor(vec![0x8080_0000, 0, 0xff12_3456, 0xffff_ffff]);
        let p = image::load_from_memory(&png(&c).unwrap()).unwrap().to_rgba8();
        assert_eq!(p.dimensions(), (2, 2));
        assert_eq!(p.as_raw()[..], [255, 0, 0, 128, 0, 0, 0, 0, 0x12, 0x34, 0x56, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn what_looks_the_same_is_the_same() {
        let (a, b) = (cursor(vec![0xff00_0000; 4]), cursor(vec![0xff00_0001; 4]));
        assert_eq!(number(&a), number(&cursor(vec![0xff00_0000; 4])));
        assert_ne!(number(&a), number(&b));
        assert_ne!(number(&a), 0);
    }
}
