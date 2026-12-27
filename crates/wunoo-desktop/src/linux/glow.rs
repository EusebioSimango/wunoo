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

use super::reach::Side;

/// In millimetres: how far it reaches into the screen, and how long it is.
const DEEP: f32 = 2.2;
const LONG: f32 = 30.0;
/// The colour of everything that belongs to another device, as red, green and blue.
const THERE: [f32; 3] = [255.0, 181.0, 36.0];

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
        let part = part.clamp(0.0, 1.0);
        let (deep, long) = ((DEEP * dots).round().max(4.0) as i32, (LONG * dots * (0.55 + 0.45 * part)).round() as i32);
        let out = ((deep as f32 * part).round() as i32).max(1);
        let (w, h, x, y) = match side {
            Side::Left => (deep, long, at.0, at.1 - long / 2),
            Side::Right => (deep, long, at.0 - deep + 1, at.1 - long / 2),
            Side::Above => (long, deep, at.0 - long / 2, at.1),
            Side::Below => (long, deep, at.0 - long / 2, at.1 - deep + 1),
        };
        let place = ConfigureWindowAux::new().x(x).y(y).width(w as u32).height(h as u32).stack_mode(StackMode::ABOVE);
        conn.configure_window(self.win, &place)?;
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

/// Four bytes for each dot: blue, green, red, and how much of it there is. It is as deep as `out`,
/// and round where it ends.
fn draw(side: Side, w: i32, h: i32, out: i32, clear: bool) -> Vec<u8> {
    let (out, long) = (out as f32, if side.is_upright() { h } else { w } as f32);
    let round = out.min(long / 2.0);
    let mut all = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (deep, along) = match side {
                Side::Left => (x, y),
                Side::Right => (w - 1 - x, y),
                Side::Above => (y, x),
                Side::Below => (h - 1 - y, x),
            };
            // How far outside of it the middle of the dot is. It goes on beyond the edge.
            let (deep, along) = (deep as f32 + 0.5, (along as f32 + 0.5 - long / 2.0).abs());
            let (dx, dy) = ((deep - (out - round)).max(0.0), (along - (long / 2.0 - round)).max(0.0));
            let there = (round - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
            let there = if clear { there } else { there.round() };
            all.extend([THERE[2], THERE[1], THERE[0], 255.0].map(|c| (c * there).round() as u8));
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_out_of_the_edge_and_is_round() {
        let (w, h) = (8, 100);
        let dot = |all: &[u8], x: i32, y: i32| all[((y * w + x) * 4 + 3) as usize];
        let full = draw(Side::Right, w, h, 8, true);
        assert_eq!(full.len(), 3200);
        // Whole in the middle and at the edge, nothing in the corners that look into the screen.
        assert_eq!((dot(&full, 7, 50), dot(&full, 0, 50)), (255, 255));
        assert_eq!((dot(&full, 0, 0), dot(&full, 0, 99)), (0, 0));
        // Half as far out.
        let half = draw(Side::Right, w, h, 4, true);
        assert_eq!((dot(&half, 7, 50), dot(&half, 4, 50), dot(&half, 2, 50)), (255, 255, 0));
        let left = draw(Side::Left, w, h, 4, true);
        assert_eq!((dot(&left, 0, 50), dot(&left, 5, 50)), (255, 0));
    }
}
