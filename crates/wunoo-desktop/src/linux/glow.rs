//! The mark at the edge of the screen: it grows out of it while somebody pushes the pointer over
//! there, and stays for as long as the pointer is away. No other window notices it.

use anyhow::{Context, Result};
use x11rb::{
    connection::Connection,
    protocol::{
        shape::{self, ConnectionExt as _},
        xproto::{ColormapAlloc, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, ImageFormat, StackMode, VisualClass, WindowClass},
    },
    rust_connection::RustConnection,
};

use crate::{mark::{draw, place}, side::Side};

pub struct Glow {
    win: u32,
    gc: u32,
    /// It can be seen through where nothing is drawn.
    clear: bool,
    is_seen: bool,
    drawn: Option<(Side, u16, u16, i32)>,
}

impl Glow {
    pub fn new(conn: &RustConnection, screen: usize) -> Result<Self> {
        let s = &conn.setup().roots[screen];
        let see_through = s.allowed_depths.iter().filter(|d| d.depth == 32).flat_map(|d| &d.visuals).find(|v| v.class == VisualClass::TRUE_COLOR);
        // Without a compositor nothing can be seen through, and black would be where nothing is.
        let composes = conn.get_selection_owner(conn.intern_atom(false, format!("_NET_WM_CM_S{screen}").as_bytes())?.reply()?.atom)?.reply()?.owner != 0;
        let see_through = see_through.filter(|_| composes);
        let (depth, visual) = see_through.map_or((s.root_depth, s.root_visual), |v| (32, v.visual_id));
        let (colors, win, gc) = (conn.generate_id()?, conn.generate_id()?, conn.generate_id()?);
        conn.create_colormap(ColormapAlloc::NONE, colors, s.root, visual)?;
        let how = CreateWindowAux::new().override_redirect(1).border_pixel(0).background_pixel(0).colormap(colors);
        conn.create_window(depth, win, s.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, visual, &how)?.check().context("no mark at the edge")?;
        conn.create_gc(gc, win, &CreateGCAux::new())?;
        // Clicks go through it.
        conn.shape_rectangles(shape::SO::SET, shape::SK::INPUT, x11rb::protocol::xproto::ClipOrdering::UNSORTED, win, 0, 0, &[])?;
        Ok(Self { win, gc, clear: see_through.is_some(), is_seen: false, drawn: None })
    }

    /// `at`: the place at the edge. `dots` in a millimetre. `part`: how much of it, up to 1.
    pub fn show(&mut self, conn: &RustConnection, side: Side, at: (i32, i32), dots: f32, part: f32) -> Result<()> {
        let ([x, y, w, h], out) = place(side, at, dots, part);
        let there = ConfigureWindowAux::new().x(x).y(y).width(w as u32).height(h as u32).stack_mode(StackMode::ABOVE);
        conn.configure_window(self.win, &there)?;
        if !self.is_seen {
            conn.map_window(self.win)?;
            self.is_seen = true;
        }
        let now = (side, w as u16, h as u16, out);
        if self.drawn != Some(now) {
            self.drawn = Some(now);
            let dots = draw(side, w, h, out, self.clear);
            let depth = if self.clear { 32 } else { conn.setup().roots[0].root_depth };
            conn.put_image(ImageFormat::Z_PIXMAP, self.win, self.gc, w as u16, h as u16, 0, 0, 0, depth, &dots)?;
        }
        Ok(())
    }

    pub fn hide(&mut self, conn: &RustConnection) -> Result<()> {
        if std::mem::take(&mut self.is_seen) {
            conn.unmap_window(self.win)?;
            self.drawn = None;
        }
        Ok(())
    }
}
