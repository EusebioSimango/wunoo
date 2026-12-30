//! The mark at the edge of the screen, where the pointer goes over: where it is, and its dots.

use crate::side::Side;

/// In millimetres: how far it reaches into the screen, and how long it is.
const DEEP: f32 = 2.2;
const LONG: f32 = 30.0;
/// The colour of everything that belongs to another device, as red, green and blue.
const THERE: [f32; 3] = [255.0, 181.0, 36.0];

/// Where it is, how large, and how far out of the edge it reaches. `at`: the place at the edge. `dots` in
/// a millimetre. `part`: how much of it, up to 1.
pub fn place(side: Side, at: (i32, i32), dots: f32, part: f32) -> ([i32; 4], i32) {
    let part = part.clamp(0.0, 1.0);
    let (deep, long) = ((DEEP * dots).round().max(4.0) as i32, (LONG * dots * (0.55 + 0.45 * part)).round() as i32);
    let out = ((deep as f32 * part).round() as i32).max(1);
    let (w, h, x, y) = match side {
        Side::Left => (deep, long, at.0, at.1 - long / 2),
        Side::Right => (deep, long, at.0 - deep + 1, at.1 - long / 2),
        Side::Above => (long, deep, at.0 - long / 2, at.1),
        Side::Below => (long, deep, at.0 - long / 2, at.1 - deep + 1),
    };
    ([x, y, w, h], out)
}

/// Four bytes for each dot: blue, green, red, and how much of it there is. It is as deep as `out`,
/// and round where it ends.
pub fn draw(side: Side, w: i32, h: i32, out: i32, clear: bool) -> Vec<u8> {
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
