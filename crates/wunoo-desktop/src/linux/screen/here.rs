//! Where the pointer of X11 is, and what it looks like.

use std::{os::fd::AsRawFd, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use parking_lot::Mutex;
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

use crate::film::{Area, pointer::{Mouse, Shape, is_on}};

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
