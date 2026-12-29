//! The screen of this computer for other devices, and the video of their screens. Cameras of a Mac cannot
//! be lent yet.

mod grab;
mod here;
pub mod stream;

use std::sync::Arc;

use anyhow::{Result, bail};
use parking_lot::Mutex;
use wunoo_core::{Node, say};

use grab::Grabber;
pub use grab::Taken;
use here::Here;

use crate::film::{Able, Look, Part, Plain, Planes, fit};
pub use crate::film::{Area, Looks, Showing, eyes::{Eyes, Glass, Shot}};

/// Makes video of pictures.
pub struct Film {
    now: Planes,
    by: Plain,
}

impl Film {
    /// Always H.264, which every device can see.
    pub fn open(from: (u32, u32), _hevc: bool, _on_chip: bool) -> Result<Self> {
        Ok(Self { now: Planes::new(fit(from)), by: Plain::new()? })
    }

    pub fn is_on_chip(&self) -> bool {
        false
    }

    pub fn is_hevc(&self) -> bool {
        false
    }

    /// It cannot make a picture again, or only a part of it.
    pub fn able(&self, size: (u32, u32)) -> Able {
        Able { tiles: (1, 1), mixes: false, again: false, size }
    }

    /// The Mac has made it as it has to be, but with both colours in one.
    pub fn look_at(&mut self, p: Taken) -> Result<()> {
        let ((w, h), [(y, y_line), (uv, uv_line)]) = (self.now.size, p.0.planes());
        if y.len() < y_line * h || uv.len() < uv_line * (h / 2) || y_line < w || uv_line < w {
            bail!("a picture of another size");
        }
        for (to, from) in self.now.y.chunks_exact_mut(w).zip(y.chunks_exact(y_line)) {
            to.copy_from_slice(&from[..w]);
        }
        let (us, vs) = (self.now.u.chunks_exact_mut(w / 2), self.now.v.chunks_exact_mut(w / 2));
        for ((u, v), from) in us.zip(vs).zip(uv.chunks_exact(uv_line)) {
            for ((u, v), two) in u.iter_mut().zip(v).zip(from.chunks_exact(2)) {
                (*u, *v) = (two[0], two[1]);
            }
        }
        Ok(())
    }

    pub fn look(&mut self) -> Result<Look> {
        Ok(Look { changed: vec![true], detail: vec![] })
    }

    pub fn make(&mut self, key: bool, qp: i32, _: Part) -> Result<Vec<u8>> {
        self.by.make(&self.now, key, qp)
    }

    pub fn keep(&mut self) {}
}

impl Showing {
    /// `sight`: what the other side can do with, see `Msg::ScreenAsk`.
    pub fn start(node: &Node, peer: &str, id: &str, sight: (bool, bool), _: Option<Cast>, tell: impl Fn(Looks) + Send + Sync + 'static) -> Result<Self> {
        Self::of(node, peer, id, sight, Grabber::new()?, Here::new, tell)
    }

    pub fn camera(_: &Node, _: &str, _: &str, _: bool, _: Lens, _: impl Fn(Looks) + Send + Sync + 'static) -> Result<Self> {
        bail!(say!("The camera of a Mac cannot be lent yet"))
    }
}

/// What Wayland gives away. A Mac has nothing like it.
pub struct Cast;

impl Cast {
    pub fn new(_: (), _: u32) -> Result<Self> {
        bail!("there is no such thing on a Mac")
    }
}

/// A camera of this computer.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// By which it is asked for.
    pub node: String,
    /// For people.
    pub name: String,
}

pub fn has_camera() -> bool {
    false
}

pub fn watch_cameras(_: impl Fn(Vec<Found>) + Send + 'static) {}

pub struct Lens {
    pub node: String,
}

pub type Next = Arc<Mutex<Option<Box<Lens>>>>;

impl Lens {
    pub fn new(_: &Found) -> Result<Self> {
        bail!(say!("The camera of a Mac cannot be lent yet"))
    }

    pub fn next_one(&self) -> Next {
        Next::default()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::film::{News, Source};

    /// Whether the machine that this runs on allows it is up to its user.
    #[test]
    fn the_screen_becomes_video() {
        let mut from = match Grabber::new() {
            Ok(g) => g,
            Err(e) => return println!("no pictures of the screen here: {e:#}"),
        };
        println!("the screen: {:?}, dots: {:?}", from.area(), from.dots());
        let mut film = Film::open(from.dots(), false, true).unwrap();
        let (begun, mut new, mut bytes) = (Instant::now(), 0, 0);
        for i in 0..20 {
            new += u32::from(from.changed(Duration::from_millis(40)).unwrap() == News::Drawn);
            let p = from.take().unwrap().expect("a picture");
            film.look_at(p).unwrap();
            bytes += film.make(i == 0, 30, Part::All).unwrap().len();
        }
        println!("20 pictures in {:?}, new: {new}, bytes: {bytes}", begun.elapsed());
        assert!(film.now.y.iter().any(|y| *y != film.now.y[0]), "nothing is to be seen");
    }
}
