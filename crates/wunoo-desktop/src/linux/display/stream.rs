//! What a phone sends of its screen and its sound: RTP, and in it an MPEG transport stream.

/// Less would be no packet, and each is made of these.
const RTP: usize = 12;
const PART: usize = 188;
/// No picture is so large, and no sound.
const MOST: usize = 8 << 20;

#[derive(Debug, PartialEq)]
pub enum Came {
    /// H.264, all of one picture.
    Picture(Vec<u8>),
    /// AAC with its headers, or plain numbers: 48000 a second, left and right, 16 bits, big-endian.
    Aac(Vec<u8>),
    Plain(Vec<u8>),
    /// Something before this never got here.
    Lost,
}

#[derive(Default)]
pub struct Stream {
    seq: Option<u16>,
    /// In which parts it says what is in which.
    table: Option<u16>,
    video: Option<u16>,
    audio: Option<(u16, bool)>,
    picture: Vec<u8>,
    /// So long it will be, if it says so.
    need: Option<usize>,
    sound: Vec<u8>,
    pub lost: u32,
}

impl Stream {
    /// A picture has begun, and nobody knows how long it is. It is over if nothing else comes.
    pub fn waits(&self) -> bool {
        !self.picture.is_empty() && self.need.is_none()
    }

    /// Nothing else came.
    pub fn rest(&mut self) -> Option<Came> {
        self.waits().then(|| Came::Picture(std::mem::take(&mut self.picture)))
    }

    pub fn take(&mut self, p: &[u8], out: &mut Vec<Came>) {
        if p.len() < RTP || p[0] >> 6 != 2 {
            return;
        }
        let seq = u16::from_be_bytes([p[2], p[3]]);
        if let Some(last) = self.seq {
            let gap = seq.wrapping_sub(last).wrapping_sub(1);
            if gap > 0x8000 {
                // It comes too late, or twice.
                return;
            }
            if gap > 0 {
                self.lost += u32::from(gap);
                self.picture.clear();
                self.need = None;
                out.push(Came::Lost);
            }
        }
        self.seq = Some(seq);
        let begins = RTP + 4 * usize::from(p[0] & 15);
        p.get(begins..).unwrap_or_default().chunks_exact(PART).for_each(|t| self.part(t, out));
    }

    fn part(&mut self, t: &[u8], out: &mut Vec<Came>) {
        let (pid, starts, filled) = (u16::from_be_bytes([t[1] & 31, t[2]]), t[1] & 0x40 != 0, t[3] & 0x20 != 0);
        let at = if filled { 5 + usize::from(t[4]) } else { 4 };
        if t[0] != 0x47 || t[3] & 0x10 == 0 || at >= PART {
            return;
        }
        let d = &t[at..];
        if Some(pid) == self.video {
            // The last part of a picture is filled up. So there is no need to wait for the next.
            let filled = filled && !starts && (t[4] == 0 || t[5] == 0);
            self.see(d, starts, filled, out);
        } else if let Some((_, aac)) = self.audio.filter(|a| a.0 == pid) {
            self.hear(d, starts, aac, out);
        } else if starts && pid == 0 {
            self.table = section(d).and_then(|s| Some(u16::from_be_bytes([s.get(10)? & 31, *s.get(11)?])));
        } else if starts && Some(pid) == self.table {
            self.kinds(d);
        }
    }

    fn kinds(&mut self, d: &[u8]) -> Option<()> {
        let s = section(d)?;
        let two = |at: usize, mask: u8| Some(u16::from_be_bytes([s.get(at)? & mask, *s.get(at + 1)?]));
        let mut at = 12 + usize::from(two(10, 15)?);
        while at + 5 <= s.len() {
            let (kind, pid) = (s[at], two(at + 1, 31)?);
            match kind {
                0x1b => self.video = Some(pid),
                0x0f | 0x83 => self.audio = Some((pid, kind == 0x0f)),
                _ => {}
            }
            at += 5 + usize::from(two(at + 3, 15)?);
        }
        Some(())
    }

    fn see(&mut self, d: &[u8], starts: bool, filled: bool, out: &mut Vec<Came>) {
        let mut d = d;
        if starts {
            out.extend(self.rest());
            self.picture.clear();
            let Some((long, rest)) = opened(d) else { return };
            (self.need, d) = (long, rest);
        } else if self.picture.is_empty() {
            return;
        }
        if self.picture.len() + d.len() > MOST {
            self.picture.clear();
            return;
        }
        self.picture.extend_from_slice(d);
        match self.need {
            Some(n) if self.picture.len() >= n => {
                let mut p = std::mem::take(&mut self.picture);
                p.truncate(n);
                self.need = None;
                out.push(Came::Picture(p));
            }
            None if filled => out.extend(self.rest()),
            _ => {}
        }
    }

    fn hear(&mut self, d: &[u8], starts: bool, aac: bool, out: &mut Vec<Came>) {
        let mut d = d;
        if starts {
            let s = std::mem::take(&mut self.sound);
            if !s.is_empty() {
                // Plain numbers have four bytes in front that say what this computer asked for.
                out.push(if aac { Came::Aac(s) } else { Came::Plain(s.get(4..).unwrap_or_default().to_vec()) });
            }
            let Some((_, rest)) = opened(d) else { return };
            d = rest;
        }
        if self.sound.len() + d.len() <= MOST {
            self.sound.extend_from_slice(d);
        }
    }
}

/// How long what it holds will be, if it says so, and as much of it as is here.
fn opened(d: &[u8]) -> Option<(Option<usize>, &[u8])> {
    if d.get(..3)? != [0, 0, 1] {
        return None;
    }
    let long = usize::from(u16::from_be_bytes([*d.get(4)?, *d.get(5)?]));
    let head = usize::from(*d.get(8)?);
    Some((long.checked_sub(3 + head).filter(|_| long != 0), d.get(9 + head..)?))
}

/// One of its tables, without the sum at its end.
fn section(d: &[u8]) -> Option<&[u8]> {
    let s = d.get(1 + usize::from(*d.first()?)..)?;
    let long = 3 + usize::from(u16::from_be_bytes([s.get(1)? & 15, *s.get(2)?]));
    s.get(..long.checked_sub(4)?)
}

/// It stands alone, so that one can begin with it.
pub fn is_key(picture: &[u8]) -> bool {
    picture.windows(4).any(|w| w[..3] == [0, 0, 1] && w[3] & 31 == 5)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const VIDEO: u16 = 0x1011;
    pub const AUDIO: u16 = 0x1100;

    fn part(pid: u16, starts: bool, d: &[u8]) -> Vec<u8> {
        let room = PART - 4 - d.len();
        let mut t = vec![0x47, (pid >> 8) as u8 | if starts { 0x40 } else { 0 }, pid as u8, if room > 0 { 0x30 } else { 0x10 }];
        match room {
            0 => {}
            1 => t.push(0),
            n => {
                t.extend([(n - 1) as u8, 0]);
                t.resize(4 + n, 0xff);
            }
        }
        t.extend_from_slice(d);
        t
    }

    pub fn tables(sound: u8) -> Vec<u8> {
        let pat = [0, 0, 0xb0, 13, 0, 1, 0xc1, 0, 0, 0, 1, 0xe1, 0, 9, 9, 9, 9];
        let pmt = [0, 2, 0xb0, 23, 0, 1, 0xc1, 0, 0, 0xf0, 0, 0xf0, 0, 0x1b, 0xf0, 0x11, 0xf0, 0, sound, 0xf1, 0, 0xf0, 0, 9, 9, 9, 9];
        [part(0, true, &pat), part(0x100, true, &pmt)].concat()
    }

    pub fn said(kind: u8, d: &[u8], long: bool) -> Vec<u8> {
        let n = if long { (d.len() + 8) as u16 } else { 0 }.to_be_bytes();
        [&[0, 0, 1, kind, n[0], n[1], 0x80, 0x80, 5, 0x21, 0, 1, 0, 1], d].concat()
    }

    pub fn parts(pid: u16, d: &[u8]) -> Vec<u8> {
        d.chunks(184).enumerate().flat_map(|(i, c)| part(pid, i == 0, c)).collect()
    }

    /// In packets as they go over the network, from the number `seq` on.
    pub fn packets(seq: u16, ts: &[u8]) -> Vec<Vec<u8>> {
        ts.chunks(7 * PART).enumerate().map(|(i, c)| {
            let n = seq.wrapping_add(i as u16).to_be_bytes();
            [&[0x80, 33, n[0], n[1], 0, 0, 0, 0, 0, 0, 0, 7], c].concat()
        }).collect()
    }

    fn all(s: &mut Stream, p: &[Vec<u8>]) -> Vec<Came> {
        let mut out = vec![];
        p.iter().for_each(|p| s.take(p, &mut out));
        out
    }

    pub fn picture(n: usize) -> Vec<u8> {
        [vec![0, 0, 0, 1, 0x65], (0..n).map(|i| (i % 251) as u8 | 4).collect()].concat()
    }

    #[test]
    fn pictures_and_sound_come_out_whole() {
        for long in [true, false] {
            let (one, two) = (picture(5000), picture(40));
            let ts = [tables(0x0f), parts(VIDEO, &said(0xe0, &one, long)), parts(AUDIO, &said(0xc0, b"first", true)), parts(VIDEO, &said(0xe0, &two, long)), parts(AUDIO, &said(0xc0, b"second", true))].concat();
            let mut s = Stream::default();
            let mut out = all(&mut s, &packets(65533, &ts));
            out.extend(s.rest());
            // The small one is filled up in its first part, which happens to any.
            let sound = out.iter().position(|c| matches!(c, Came::Aac(_))).unwrap();
            assert_eq!(out.remove(sound), Came::Aac(b"first".to_vec()));
            assert_eq!(out, [Came::Picture(one), Came::Picture(two)]);
            assert_eq!(s.lost, 0);
        }
    }

    #[test]
    fn a_picture_with_a_hole_is_none() {
        let ts = [tables(0x83), parts(VIDEO, &said(0xe0, &picture(5000), true)), parts(VIDEO, &said(0xe0, &picture(900), true))].concat();
        let mut p = packets(7, &ts);
        let late = p.remove(1);
        let mut s = Stream::default();
        let out = all(&mut s, &p);
        assert_eq!(out, [Came::Lost, Came::Picture(picture(900))]);
        assert_eq!(s.lost, 1);
        // What comes too late changes nothing.
        assert_eq!(all(&mut s, &[late]), []);
    }

    #[test]
    fn plain_sound_has_a_head() {
        let ts = [tables(0x83), parts(AUDIO, &said(0xbd, &[0xa0, 6, 0, 9, 1, 2, 3, 4], true)), parts(AUDIO, &said(0xbd, &[0; 8], true))].concat();
        assert_eq!(all(&mut Stream::default(), &packets(0, &ts)), [Came::Plain(vec![1, 2, 3, 4])]);
    }

    /// Whatever somebody sends, it neither fails nor grows without end.
    #[test]
    fn nonsense_does_no_harm() {
        let mut s = Stream::default();
        let mut x = 1u32;
        let mut noise = || { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x as u8 };
        all(&mut s, &packets(0, &tables(0x0f)));
        for n in 0..4000u16 {
            let mut p: Vec<u8> = (0..RTP + 2 * PART).map(|_| noise()).collect();
            p[0] = 0x80;
            p[2..4].copy_from_slice(&n.to_be_bytes());
            for t in 0..2 {
                let at = RTP + t * PART;
                let pid = [0, 0x100, VIDEO, AUDIO][usize::from(noise() % 4)];
                p[at..at + 3].copy_from_slice(&[0x47, (pid >> 8) as u8 | noise() & 0x40, pid as u8]);
            }
            p.truncate(p.len() - usize::from(noise()));
            s.take(&p, &mut vec![]);
        }
        assert!(s.picture.len() <= MOST && s.sound.len() <= MOST);
    }

    #[test]
    fn one_can_begin_with_a_whole_picture() {
        assert!(is_key(&[0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x65, 2]));
        assert!(!is_key(&[0, 0, 0, 1, 0x41, 1, 2, 3]));
    }
}
