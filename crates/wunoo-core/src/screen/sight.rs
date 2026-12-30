//! How a screen differs from what it showed before: by how much it has moved, and how much of it
//! is new.
//!
//! Encoders find that out as well, but they do not tell, and it is needed before they begin: it
//! decides how large a picture gets. A few numbers are enough for it. They say how bright each
//! pair of lines is, in eight strips from the left to the right, and then the same for each pair
//! of columns, in eight strips from the top to the bottom.

/// So many numbers for each pair of lines, or of columns.
pub const STRIPS: usize = 8;
/// So far it looks, in pairs. What has moved further is as good as new for every encoder.
const FAR: usize = 64;
/// So many pairs of a strip are known again together, or not.
const CELL: usize = 16;
/// More than this is different in any case, however much it is.
const DIFFERENT: u8 = 40;
const SUM: usize = 1024;

/// What has happened on a screen from one picture to the next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moved {
    /// By how many lines, or columns if it went sideways.
    pub by: i32,
    /// What share of it was not there before.
    pub new: f64,
    /// And what share is where it was.
    pub still: f64,
}

impl Moved {
    /// Nothing is known about it.
    pub const ALL: Moved = Moved { by: 0, new: 1.0, still: 0.0 };
}

/// What `now` shows, and what it showed `before`. Both begin with `lines` pairs of lines.
pub fn compare(before: &[u8], now: &[u8], lines: usize) -> Moved {
    let all = lines * STRIPS;
    if before.len() != now.len() || now.len() < all || now.is_empty() {
        return Moved::ALL;
    }
    let ways = [(&before[..all], &now[..all]), (&before[all..], &now[all..])];
    let ways = ways.map(|(a, b)| along(a, b));
    // How much stands still, both know equally well.
    if ways[1].new < ways[0].new { ways[1] } else { ways[0] }
}

/// The same for one of both ways.
fn along(before: &[u8], now: &[u8]) -> Moved {
    let pairs = now.len() / STRIPS;
    if pairs < 2 * CELL {
        return Moved::ALL;
    }
    let far = FAR.min(pairs / 2) as i32;
    // What stands still says nothing, so the smallest one wins if there are several.
    let (mut by, mut least) = (0, f64::MAX);
    for d in (0..=far).flat_map(|d| [d, -d]) {
        let off = off(before, now, d);
        if off < least {
            (by, least) = (d, off);
        }
        if least == 0.0 {
            break;
        }
    }
    let (mut new, mut still, mut cells) = (0, 0, 0);
    for first in (0..pairs).step_by(CELL) {
        let last = (first + CELL).min(pairs);
        for strip in 0..STRIPS {
            cells += 1;
            let here = is_known(before, now, first..last, strip, 0);
            still += u32::from(here);
            new += u32::from(!here && (by == 0 || !is_known(before, now, first..last, strip, by)));
        }
    }
    let share = |n: u32| f64::from(n) / f64::from(cells);
    Moved { by: by * 2, new: share(new), still: share(still) }
}

/// How much they differ if what is shown now was so many pairs further down.
fn off(before: &[u8], now: &[u8], by: i32) -> f64 {
    let d = by.unsigned_abs() as usize * STRIPS;
    let n = now.len() - d;
    let (a, b) = if by >= 0 { (&before[d..], &now[..n]) } else { (&before[..n], &now[d..]) };
    // In sums that fit into 16 bits, so that a processor does many of them at once.
    let one = |(a, b): (&[u8], &[u8])| a.iter().zip(b).map(|(a, b)| u16::from(a.abs_diff(*b).min(DIFFERENT))).sum::<u16>();
    let sum: u32 = a.chunks(SUM).zip(b.chunks(SUM)).map(|c| u32::from(one(c))).sum();
    f64::from(sum) / n as f64
}

/// Whether these pairs of a strip were there before, so many pairs further down.
fn is_known(before: &[u8], now: &[u8], pairs: std::ops::Range<usize>, strip: usize, by: i32) -> bool {
    let n = pairs.len() as i32;
    let at = |p: usize| i32::from(now[p * STRIPS + strip]);
    let middle = pairs.clone().map(at).sum::<i32>() / n;
    let mut limit = 2 * n;
    let mut off = 0;
    for p in pairs {
        let Some(was) = p.checked_add_signed(by as isize).and_then(|q| before.get(q * STRIPS + strip)) else { return false };
        off += (at(p) - i32::from(*was)).abs();
        // It may lie between two lines. What has more in it differs more then.
        limit += (at(p) - middle).abs() * 3 / 10;
    }
    off <= limit
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: usize = 800;
    const COLUMNS: usize = 360;

    /// Lines of text and pictures, of which nobody has seen two that are alike.
    fn bright(x: usize, y: f64) -> f64 {
        let hash = |n: usize| (n as u64 ^ 0x9e37).wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33;
        let one = |y: usize| {
            let (card, line) = (y / 211, y % 36);
            if hash(card).is_multiple_of(3) {
                return (hash(card * 7919 + (y % 211) / 23 * 31 + x / 37) % 200) as f64 + 20.0;
            }
            let word = !hash(y / 36 * 977 + x / 19).is_multiple_of(4);
            if (8..26).contains(&line) && word { 60.0 + (hash(y / 36 * 977 + x / 3) % 120) as f64 } else { 250.0 }
        };
        let (a, part) = (y.floor() as usize, y.fract());
        one(a) * (1.0 - part) + one(a + 1) * part
    }

    fn sight(what: impl Fn(usize, usize) -> f64) -> Vec<u8> {
        let mean = |v: &mut dyn Iterator<Item = f64>| { let v: Vec<_> = v.collect(); (v.iter().sum::<f64>() / v.len() as f64).round() as u8 };
        let mut s = vec![];
        for y in 0..LINES {
            s.extend((0..STRIPS).map(|k| mean(&mut (0..24).map(|i| what(k * 90 + i / 2 * 7 + 3, y * 2 + i % 2)))));
        }
        for x in 0..COLUMNS {
            s.extend((0..STRIPS).map(|k| mean(&mut (0..48).map(|i| what(x * 2 + i % 2, k * 200 + i / 2 * 8 + 4)))));
        }
        s
    }

    fn page(top: f64) -> Vec<u8> {
        sight(|x, y| bright(x, top + y as f64))
    }

    #[test]
    fn what_is_scrolled_is_found_again() {
        let was = page(3000.0);
        // The display of a phone has one and a half times as many lines.
        for by in [2.0, 10.0 / 1.5, 20.0, 50.0 / 1.5, 74.0, 100.0 / 1.5, 126.0] {
            for by in [by, -by] {
                let m = compare(&was, &page(3000.0 + by), LINES);
                assert!((f64::from(m.by) - by).abs() <= 1.4, "{by}: {m:?}");
                assert!(m.new < by.abs() / 1600.0 + 0.06, "{by}: {m:?}");
            }
        }
    }

    #[test]
    fn what_is_new_is_new() {
        let was = page(500.0);
        assert_eq!(compare(&was, &was, LINES), Moved { by: 0, new: 0.0, still: 1.0 });
        let m = compare(&was, &page(4000.0), LINES);
        assert!(m.new > 0.6 && m.still < 0.1, "{m:?}");
        assert_eq!(compare(&[], &was, LINES), Moved::ALL);
        assert_eq!(compare(&was, &was[..100], LINES), Moved::ALL);
        assert_eq!(compare(&[], &[], 0), Moved::ALL);
    }

    #[test]
    fn what_stays_where_it_is_does_not_confuse_it() {
        let shown = |top: f64| sight(|x, y| if y < 160 { bright(x, 9000.0 + y as f64) } else { bright(x, top + y as f64) });
        let m = compare(&shown(1000.0), &shown(1040.0), LINES);
        assert!(m.by == 40 && m.new < 0.09 && (0.08..0.25).contains(&m.still), "{m:?}");
    }

    #[test]
    fn a_letter_and_a_film_are_what_they_are() {
        let still = |x: usize, y: usize| bright(x, 700.0 + y as f64);
        let was = sight(still);
        let m = compare(&was, &sight(|x, y| if (100..120).contains(&x) && (700..730).contains(&y) { 0.0 } else { still(x, y) }), LINES);
        assert!(m.by == 0 && m.new < 0.02, "{m:?}");
        let m = compare(&was, &sight(|x, y| if (400..800).contains(&y) { bright(x, 6000.0 + y as f64) } else { still(x, y) }), LINES);
        assert!(m.by == 0 && (0.15..0.35).contains(&m.new), "{m:?}");
    }

    #[test]
    fn sideways_is_a_way_too() {
        let shown = |left: usize| sight(|x, y| bright(y, (x + left) as f64 + 2000.0));
        let m = compare(&shown(0), &shown(30), LINES);
        assert!(m.by == 30 && m.new < 0.12, "{m:?}");
    }

    #[test]
    fn it_takes_next_to_no_time() {
        let (a, b) = (page(0.0), page(1000.0));
        let begun = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(compare(&a, &b, LINES));
        }
        println!("{:?} each", begun.elapsed() / 20);
    }
}
