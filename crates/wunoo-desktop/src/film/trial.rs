//! What makes video in a graphics chip does not always do as it is told. So it has to show first what it
//! can, and whatever comes out is looked at as the other side would do it.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use openh264::{decoder::Decoder, formats::YUVSource};

use super::Planes;

/// The processor would be as quick.
const SLOW: Duration = Duration::from_millis(30);

/// Four pictures, as whoever is at the other end sees them. Says how many bytes each took.
pub fn run(size: (usize, usize), mut make: impl FnMut(&Planes, bool, i32) -> Result<Vec<u8>>) -> Result<Vec<usize>> {
    let mut eyes = Decoder::new()?;
    let mut sizes = vec![];
    for (n, (key, qp)) in [(true, 24), (false, 42), (false, 24), (true, 24)].into_iter().enumerate() {
        let now = picture(size, n);
        let began = Instant::now();
        let data = make(&now, key, qp)?;
        // The first one may take its time.
        ensure!(n == 0 || began.elapsed() <= SLOW * if n == 1 { 2 } else { 1 }, "it takes {:?}", began.elapsed());
        let seen = eyes.decode(&data)?.context("it is not seen at once")?;
        let off = differs(&now, &seen).context("another size came out")?;
        let most = if qp > 30 { 20.0 } else { 8.0 };
        ensure!(off < most, "picture {n} differs by {off:.1}");
        tracing::trace!(n, off, "tried");
        sizes.push(data.len());
    }
    // How coarse it is has to do as it was told, or it would never fit a slow link.
    ensure!(sizes[1] * 3 < sizes[2] * 2, "it does not get coarser: {sizes:?}");
    Ok(sizes)
}

/// Something with edges, colours and small things, that moves on with each `n`.
fn picture((w, h): (usize, usize), n: usize) -> Planes {
    let mut p = Planes::new((w as u32, h as u32));
    for (y, line) in p.y.chunks_exact_mut(w).enumerate() {
        for (x, d) in line.iter_mut().enumerate() {
            let (x, y) = (x + n * 6, y + n * 2);
            *d = if (y / 64) % 2 == 0 { 40 + ((x * 160 / w) % 176) as u8 } else if (x / 3 * 7 + y / 5 * 11) % 4 == 0 { 30 } else { 200 };
        }
    }
    let half = w / 2;
    for (at, (u, v)) in p.u.iter_mut().zip(&mut p.v).enumerate() {
        let (x, y) = (at % half, at / half);
        (*u, *v) = (64 + (x * 128 / half) as u8, 64 + (y * 256 / h) as u8);
    }
    p
}

/// How far they are from each other on average. `None` if they have not the same size.
fn differs(a: &Planes, b: &impl YUVSource) -> Option<f64> {
    let (w, h) = a.size;
    if b.dimensions() != (w, h) {
        return None;
    }
    let of = |a: &[u8], b: &[u8], stride: usize, w: usize| {
        let sum: u64 = a.chunks_exact(w).zip(b.chunks(stride)).map(|(a, b)| a.iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>()).sum();
        sum as f64 / a.len() as f64
    };
    let (y, u, v) = b.strides();
    Some(of(&a.y, b.y(), y, w).max(of(&a.u, b.u(), u, w / 2)).max(of(&a.v, b.v(), v, w / 2)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_the_same_is_noticed() {
        let mut by = super::super::Plain::new().unwrap();
        let (one, two) = (picture((640, 480), 0), picture((640, 480), 1));
        let mut eyes = Decoder::new().unwrap();
        let data = by.make(&one, true, 24).unwrap();
        let seen = eyes.decode(&data).unwrap().unwrap();
        let (same, other) = (differs(&one, &seen).unwrap(), differs(&two, &seen).unwrap());
        assert!(same < 8.0 && other > 20.0, "{same} {other}");
        assert!(differs(&picture((320, 240), 0), &seen).is_none());
    }
}
