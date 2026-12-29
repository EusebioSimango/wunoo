//! The camera of a phone for the programs of this computer, as far as it is the same on all of them:
//! what there is to see, and in which form. See the `webcam` of each system for the rest.

use std::{
    io,
    sync::{Arc, OnceLock, Weak, atomic::{AtomicBool, Ordering::Relaxed}},
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use wunoo_core::{Picture, PointerShape, Viewer};

use crate::system::screen::{Eyes, Seen, Shot};

/// What other programs call it.
pub const NAME: &str = "Wunoo camera";

/// What calls have. A program has to take what there is.
pub const WIDE: usize = 1280;
pub const HIGH: usize = 720;
pub const LINE: usize = WIDE * 2;
/// A picture is written again if nothing new comes for so long. Some programs give up on a camera
/// that has nothing to say for seconds.
pub const AGAIN: Duration = Duration::from_millis(200);
/// A camera always has something new to say. So the link is broken after this long, though it
/// takes much longer until that is certain.
const LOST: Duration = Duration::from_secs(3);

/// What there is to see while no phone shows anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    /// Somebody has to say yes there.
    Asks,
    /// None is within reach.
    Away,
    /// It was refused, or has ended.
    Over,
    /// The phone has not been heard of for a while.
    Lost,
}

impl Card {
    pub fn picture(self) -> &'static [u8] {
        static ALL: [OnceLock<Vec<u8>>; 4] = [const { OnceLock::new() }; 4];
        let (i, png): (_, &[u8]) = match self {
            Self::Asks => (0, include_bytes!("../ui/webcam/asks.png")),
            Self::Away => (1, include_bytes!("../ui/webcam/away.png")),
            Self::Over => (2, include_bytes!("../ui/webcam/over.png")),
            Self::Lost => (3, include_bytes!("../ui/webcam/lost.png")),
        };
        ALL[i].get_or_init(|| {
            let p = image::load_from_memory(png).expect("they come with Wunoo").to_rgb8();
            drawn(&p)
        })
    }
}

/// What programs see, and where it goes.
pub struct Stage {
    now: Mutex<Now>,
    put: Box<dyn Fn(&[u8]) -> io::Result<()> + Send + Sync>,
}

struct Now {
    picture: Vec<u8>,
    written: Instant,
    /// When it came from a phone.
    came: Option<Instant>,
    /// Somebody looks.
    seen: bool,
}

impl Now {
    fn show(&mut self, card: Card) {
        self.picture.copy_from_slice(card.picture());
        self.came = None;
    }
}

impl Stage {
    /// Each picture is `put` where programs find it. The first one at once.
    pub fn new(put: impl Fn(&[u8]) -> io::Result<()> + Send + Sync + 'static) -> io::Result<Arc<Self>> {
        let now = Now { picture: Card::Away.picture().to_vec(), written: Instant::now(), came: None, seen: false };
        let s = Self { now: Mutex::new(now), put: Box::new(put) };
        s.write(&mut s.now.lock())?;
        Ok(Arc::new(s))
    }

    fn write(&self, now: &mut Now) -> io::Result<()> {
        now.written = Instant::now();
        (self.put)(&now.picture)
    }

    pub fn say(&self, card: Card) {
        let mut now = self.now.lock();
        now.show(card);
        now.written = Instant::now();
        if now.seen {
            let _ = self.write(&mut now);
        }
    }

    /// To be called whenever somebody begins to look or no longer does, and while somebody does each
    /// time that [`AGAIN`] has gone by.
    pub fn tick(&self, seen: bool) {
        let mut now = self.now.lock();
        let before = std::mem::replace(&mut now.seen, seen);
        if now.came.is_some_and(|t| t.elapsed() > LOST) {
            now.show(Card::Lost);
        }
        if seen && (!before || now.written.elapsed() >= AGAIN)
            && let Err(e) = self.write(&mut now)
        {
            tracing::debug!("cannot write to the camera: {e}");
        }
    }

    /// Puts the pictures of a phone there. `begun` is told of the first one, and `over` when no
    /// more will come.
    pub fn feed(self: &Arc<Self>, begun: impl Fn() + Send + Sync + 'static, over: impl Fn() + Send + Sync + 'static, still: impl Fn(bool) + Send + Sync + 'static) -> Arc<dyn Viewer> {
        Arc::new(Feed { to: Arc::downgrade(self), eyes: Default::default(), any: false.into(), begun: Box::new(begun), over: Box::new(over), still: Box::new(still) })
    }
}

struct Feed {
    /// As long as anybody has the device open it cannot be taken away.
    to: Weak<Stage>,
    eyes: Mutex<Eyes>,
    any: AtomicBool,
    begun: Box<dyn Fn() + Send + Sync>,
    over: Box<dyn Fn() + Send + Sync>,
    still: Box<dyn Fn(bool) + Send + Sync>,
}

impl Viewer for Feed {
    fn on_picture(&self, p: Picture, last: bool) -> bool {
        let Some(seen) = self.eyes.lock().see(&p, last) else { return false };
        let Some(shot) = seen else { return true };
        let Some(to) = self.to.upgrade() else { return true };
        let mut now = to.now.lock();
        fill(&shot, &mut now.picture);
        now.came = Some(Instant::now());
        if now.seen {
            let _ = to.write(&mut now);
        }
        drop(now);
        if !self.any.swap(true, Relaxed) {
            (self.begun)();
        }
        true
    }

    fn on_shape(&self, _: PointerShape) {}
    fn on_pointer(&self, _: f32, _: f32, _: u32) {}
    fn on_quiet(&self, quiet: bool) {
        (self.still)(quiet);
    }

    fn on_end(&self) {
        (self.over)();
    }
}

// Colours. Phones send those of BT.709, but of a camera all programs expect those of BT.601.

/// What becomes of a pair of colours: what is added to the brightness, and the new pair.
fn older(u: u8, v: u8) -> (i32, u8, u8) {
    let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
    let round = |n: i32| (n + (1 << 15)) >> 16;
    let kept = |n: i32| (round(n) + 128).clamp(16, 240) as u8;
    (round(6508 * u + 12563 * v), kept(64871 * u - 7252 * v), kept(64448 * v - 4748 * u))
}

fn fill(shot: &Shot, to: &mut [u8]) {
    let (w, h) = shot.seen();
    let (w, h) = (w as usize, h as usize);
    match shot.planes() {
        Seen::Three(p) => place(w, h, to, p.y_plane, p.y_stride as usize, |x, y| {
            let (u, v) = (y * p.u_stride as usize + x, y * p.v_stride as usize + x);
            (p.u_plane[u], p.v_plane[v])
        }),
        Seen::Two(p) => place(w, h, to, p.y_plane, p.y_stride as usize, |x, y| {
            let at = y * p.uv_stride as usize + x * 2;
            (p.uv_plane[at], p.uv_plane[at + 1])
        }),
    }
}

/// Where each of so many points is in a row that has more or fewer: the one before it, the one
/// after, and how much of that, of 128.
fn between(points: usize, of: usize) -> Vec<(usize, usize, u32)> {
    let step = of as f32 / points as f32;
    let at = |i: usize| ((i as f32 + 0.5) * step - 0.5).clamp(0.0, (of - 1) as f32);
    (0..points).map(at).map(|a| (a as usize, (a as usize + 1).min(of - 1), (a.fract() * 128.0) as u32)).collect()
}

/// Puts a picture there, larger or smaller if it has another size. `colour` tells the one of each
/// pair of columns and pair of lines.
fn place(w: usize, h: usize, to: &mut [u8], light: &[u8], stride: usize, colour: impl Fn(usize, usize) -> (u8, u8)) {
    let same = (w, h) == (WIDE, HIGH);
    let (columns, rows) = if same { Default::default() } else { (between(WIDE, w), between(HIGH, h)) };
    let (mut two, mut row) = (vec![0u8; w], vec![0u8; WIDE]);
    let mix = |a: u8, b: u8, part: u32| ((u32::from(a) * (128 - part) + u32::from(b) * part + 64) >> 7) as u8;
    for (y, out) in to.chunks_exact_mut(LINE).enumerate() {
        let line = |y: usize| &light[y * stride..][..w];
        let bright: &[u8] = if same {
            line(y)
        } else {
            let (a, b, part) = rows[y];
            two.iter_mut().zip(line(a)).zip(line(b)).for_each(|((t, a), b)| *t = mix(*a, *b, part));
            row.iter_mut().zip(&columns).for_each(|(r, c)| *r = mix(two[c.0], two[c.1], c.2));
            &row
        };
        for (x, (out, l)) in out.as_chunks_mut::<4>().0.iter_mut().zip(bright.as_chunks::<2>().0).enumerate() {
            let (u, v) = if same { colour(x, y / 2) } else { colour(x * w / WIDE, y * h / HIGH / 2) };
            let (more, u, v) = older(u, v);
            let light = |l: u8| (i32::from(l) + more).clamp(16, 235) as u8;
            *out = [light(l[0]), u, light(l[1]), v];
        }
    }
}

/// The same for a picture that was drawn.
fn drawn(p: &image::RgbImage) -> Vec<u8> {
    assert_eq!((p.width() as usize, p.height() as usize), (WIDE, HIGH));
    let mut to = Vec::with_capacity(LINE * HIGH);
    for two in p.as_raw().as_chunks::<6>().0 {
        let at = |i: usize| f32::from(two[i]) / 255.0;
        let light = |i: usize| 0.299 * at(i) + 0.587 * at(i + 1) + 0.114 * at(i + 2);
        let (a, b) = (light(0), light(3));
        let (red, blue, all) = ((at(0) + at(3)) / 2.0, (at(2) + at(5)) / 2.0, (a + b) / 2.0);
        let y = |l: f32| (16.0 + 219.0 * l).round() as u8;
        let c = |c: f32| (128.0 + 224.0 * c).round() as u8;
        to.extend([y(a), c((blue - all) / 1.772), y(b), c((red - all) / 1.402)]);
    }
    to
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a program makes of it.
    fn rgb([y, u, v]: [u8; 3], kr: f32, kb: f32) -> [f32; 3] {
        let (y, u, v) = ((f32::from(y) - 16.0) / 219.0, (f32::from(u) - 128.0) / 224.0, (f32::from(v) - 128.0) / 224.0);
        let (r, b) = (y + 2.0 * (1.0 - kr) * v, y + 2.0 * (1.0 - kb) * u);
        [r, (y - kr * r - kb * b) / (1.0 - kr - kb), b].map(|c| c * 255.0)
    }

    #[test]
    fn colours_stay_what_they_are() {
        // Skin, sky, leaves, wood, white, grey.
        for (y, u, v) in [(160, 108, 146), (150, 150, 108), (90, 112, 116), (80, 116, 140), (235, 128, 128), (126, 128, 128)] {
            let (more, nu, nv) = older(u, v);
            let ny = (i32::from(y) + more).clamp(16, 235) as u8;
            let (a, b) = (rgb([y, u, v], 0.2126, 0.0722), rgb([ny, nu, nv], 0.299, 0.114));
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2.5), "{a:?} became {b:?}");
        }
    }

    #[test]
    fn a_picture_goes_where_it_belongs() {
        // A light upper half and a red right one, in both forms and in half the size.
        for (w, h) in [(WIDE, HIGH), (WIDE / 2, HIGH / 2)] {
            let stride = w + 32;
            let light: Vec<_> = (0..stride * h).map(|i| if i / stride < h / 2 { 200 } else { 60 }).collect();
            let mut to = vec![0; LINE * HIGH];
            place(w, h, &mut to, &light, stride, |x, _| if x < w / 4 { (128, 128) } else { (100, 200) });
            let at = |x: usize, y: usize| { let i = y * LINE + x / 2 * 4; [to[i], to[i + 1], to[i + 3]] };
            assert_eq!(at(10, 10), [200, 128, 128]);
            assert_eq!(at(10, HIGH - 10), [60, 128, 128]);
            assert_eq!(at(WIDE - 10, 10)[1..], { let (_, u, v) = older(100, 200); [u, v] });
            // The lines in between are a little of both if it is made larger.
            assert_eq!(at(WIDE / 2 - 2, HIGH / 2 - 3)[0], 200);
            assert_eq!(at(WIDE / 2 - 2, HIGH / 2 + 2)[0], 60);
        }
    }

    /// It runs thirty times a second beside a call.
    #[test]
    fn it_takes_little_time() {
        for (w, h) in [(WIDE, HIGH), (WIDE / 2, HIGH / 2)] {
            let light: Vec<_> = (0..w * h).map(|i| (i * 7 % 200) as u8).collect();
            let mut to = vec![0; LINE * HIGH];
            let begin = Instant::now();
            (0..20).for_each(|n| place(w, h, &mut to, &light, w, |x, y| ((x + n) as u8, y as u8)));
            println!("{w}x{h}: {:?} each", begin.elapsed() / 20);
        }
    }

    #[test]
    fn cards_are_there() {
        for c in [Card::Asks, Card::Away, Card::Over] {
            assert_eq!(c.picture().len(), LINE * HIGH);
        }
    }
}
