//! The sound of a wireless display, in the parts in which it waits for its turn.

use wunoo_core::Ear;

use super::stream::Came;
use crate::linux::screen::Tones;

/// A fiftieth of a second: left and right, 16 bits each.
const PART: usize = Ear::HZ as usize / 50 * 4;
const HEAD: usize = 7;

#[derive(Default)]
pub struct Tone {
    aac: Option<Tones>,
    /// Not enough for a part yet.
    rest: Vec<u8>,
    n: u32,
}

impl Tone {
    /// `each` gets the parts, with their numbers.
    pub fn take(&mut self, c: &Came, mut each: impl FnMut(u32, Vec<u8>)) {
        match c {
            Came::Plain(d) => self.rest.extend(d.chunks_exact(4).flat_map(|s| [s[1], s[0], s[3], s[2]])),
            Came::Aac(d) => {
                for f in frames(d) {
                    if self.aac.is_none() {
                        self.aac = Tones::aac().inspect_err(|e| tracing::warn!("no sound from a display: {e:#}")).ok();
                    }
                    let Some(t) = &mut self.aac else { return };
                    if t.hear(f, &mut self.rest).is_err() {
                        // The next one may make sense again.
                        self.aac = None;
                    }
                }
            }
            _ => return,
        }
        let whole = self.rest.len() / PART * PART;
        for p in self.rest.drain(..whole).collect::<Vec<_>>().chunks_exact(PART) {
            each(self.n, p.to_vec());
            self.n = self.n.wrapping_add(1);
        }
    }
}

/// Each has a head that says how long it is. Only those with 48000 samples a second are taken,
/// as nothing else was asked for.
fn frames(mut d: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        while d.len() > HEAD && d[0] == 0xff && d[1] & 0xf0 == 0xf0 {
            let long = usize::from(d[3] & 3) << 11 | usize::from(d[4]) << 3 | usize::from(d[5] >> 5);
            if long <= HEAD || long > d.len() {
                return None;
            }
            let (f, rest) = d.split_at(long);
            d = rest;
            if f[2] >> 2 & 15 == 3 {
                return Some(f);
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(rate: u8, long: usize) -> Vec<u8> {
        let mut f = vec![7; long];
        f[..7].copy_from_slice(&[0xff, 0xf1, 0x40 | rate << 2, 0x80 | (long >> 11) as u8, (long >> 3) as u8, (long << 5) as u8, 0]);
        f
    }

    #[test]
    fn frames_follow_each_other() {
        let d = [frame(3, 300), frame(4, 20), frame(3, 9), frame(3, 50)[..30].to_vec()].concat();
        assert_eq!(frames(&d).map(<[u8]>::len).collect::<Vec<_>>(), [300, 9]);
        assert_eq!(frames(&[0xff, 0xf1, 0x4c, 0, 0, 0, 0, 0]).count(), 0);
    }

    #[test]
    fn plain_sound_becomes_whole_parts() {
        let (mut t, mut got) = (Tone::default(), vec![]);
        // 1280 samples at a time, as it may come. The first byte is the higher one there.
        for _ in 0..3 {
            t.take(&Came::Plain([1, 2, 3, 4].repeat(1280)), |n, p| got.push((n, p)));
        }
        assert_eq!(got.iter().map(|p| p.0).collect::<Vec<_>>(), [0, 1, 2, 3]);
        assert!(got.iter().all(|p| p.1 == [2, 1, 4, 3].repeat(960)));
        assert!(t.rest.is_empty());
    }
}
