//! Shows what there is to be seen on this computer to another device: its screen, or what a camera
//! sees. Where the pictures come from, and what a graphics chip does for them, is in the part for
//! each system, under `screen`.

#[cfg(not(target_os = "linux"))]
pub mod eyes;
mod grain;
mod plain;
pub mod pointer;
#[cfg(not(target_os = "linux"))]
pub mod trial;

use std::{
    ops::Range,
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use parking_lot::Mutex;
use wunoo_core::{Node, Picture, Room, Show, Voice, Watched, say};

use crate::system::screen::{Film, Taken};
#[cfg(all(test, target_os = "linux"))]
pub use grain::patches;
pub use grain::{Able, Grain, Look, Rest};
pub use plain::{Plain, Planes};

/// More does not make text clearer on the screens this is seen on, and takes time.
const LONGEST: u32 = 1920;
/// Pictures are not closer together than this. It is less than what screens have, so that they
/// set the beat.
const CLOSEST: Duration = Duration::from_millis(13);
/// How soon it is noticed that somebody wants something.
const GLANCE: Duration = Duration::from_millis(30);

/// How large the video of it is.
pub fn fit((w, h): (u32, u32)) -> (u32, u32) {
    let long = w.max(h);
    let to = |v: u32| if long > LONGEST { v * LONGEST / long } else { v };
    (to(w) & !1, to(h) & !1)
}

/// Where something is among the monitors, and how large.
pub type Area = (i16, i16, u16, u16);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum News {
    Nothing,
    Drawn,
    /// Nobody said so, but it is time to look.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "others always say so"))]
    Perhaps,
    /// The monitor has another size, and all has to begin again.
    Resized,
}

/// What to make video of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Part<'a> {
    All,
    /// Only this. The rest stays as it is over there, which takes next to nothing.
    Only(&'a [Patch]),
    /// The same, and up to three patches of it as fine as that. See [`Maker::mixes`].
    Finer(&'a [Patch], &'a [Patch], i32),
}

/// Some of the tiles of a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    pub cols: Range<usize>,
    pub rows: Range<usize>,
}

/// What becomes of whoever looks at this screen.
pub enum Looks {
    /// They are out of reach, or back again.
    Away(bool),
    /// No more, whoever ended it.
    Over,
}

pub struct Told {
    pub key: Arc<AtomicBool>,
    pub over: Arc<AtomicBool>,
    pub tell: Box<dyn Fn(Looks) + Send + Sync>,
}

impl Watched for Told {
    fn on_key_wanted(&self) {
        self.key.store(true, Relaxed);
    }
    fn on_away(&self, away: bool) {
        (self.tell)(Looks::Away(away));
    }
    fn on_end(&self) {
        self.over.store(true, Relaxed);
        (self.tell)(Looks::Over);
    }
}

/// Shows something to `peer`, who asked for it as `id`, until it is dropped.
pub struct Showing {
    show: Arc<Show>,
    over: Arc<AtomicBool>,
    area: Arc<Mutex<Area>>,
}

impl Showing {
    pub fn of<M: pointer::Mouse>(
        node: &Node,
        peer: &str,
        id: &str,
        (hevc, pointer): (bool, bool),
        source: impl Source + Send + 'static,
        mouse: impl FnOnce(Arc<Mutex<Area>>) -> Result<M> + Send + 'static,
        tell: impl Fn(Looks) + Send + Sync + 'static,
    ) -> Result<Self> {
        let (key, over) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let told = Told { key: key.clone(), over: over.clone(), tell: Box::new(tell) };
        let show = node.show_screen(peer.into(), id.into(), true, Arc::new(told)).with_context(|| say!("It is not reachable right now"))?;
        let area = Arc::new(Mutex::new(source.area()));
        if pointer {
            let (show, area, over) = (show.clone(), area.clone(), over.clone());
            thread::Builder::new().name("pointer".into()).spawn(move || {
                if let Err(e) = mouse(area).and_then(|m| pointer::follow(&show, m, &over)) {
                    tracing::warn!("cannot follow the pointer: {e:#}");
                }
            })?;
        }
        let taking = Taking { show: show.clone(), hevc, key, over: over.clone(), area: area.clone() };
        thread::Builder::new().name("screen".into()).spawn(move || {
            if let Err(e) = taking.run(source) {
                tracing::warn!("no more pictures from here: {e:#}");
            }
            taking.show.stop();
        })?;
        Ok(Self { show, over, area })
    }

    /// For what is heard here.
    pub fn voice(&self) -> Arc<Voice> {
        self.show.voice()
    }

    /// The part of the display that is shown, as it is at any time.
    pub fn area(&self) -> Arc<Mutex<Area>> {
        self.area.clone()
    }
}

impl Drop for Showing {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
    }
}

/// Where pictures come from.
pub trait Source: Sized {
    /// Which part of the display they show.
    fn area(&self) -> Area;
    /// How many dots they have, if that is more than programs know of.
    fn dots(&self) -> (u32, u32) {
        let area = self.area();
        (area.2.into(), area.3.into())
    }
    /// The same after it had another size.
    fn anew(self) -> Result<Self>;
    /// Whose pictures they are going to be, all of this size.
    fn work_for(&mut self, film: &Film, size: (u32, u32)) -> Result<()>;
    fn changed(&mut self, wait: Duration) -> Result<News>;
    /// Nobody takes the next one for a while.
    fn rest(&mut self) {}
    /// None if they have another size by now.
    fn take(&mut self) -> Result<Option<Taken<'_>>>;
    /// The last one is on its way.
    fn sent(&mut self, _: &Grain, _bytes: usize, _: Room) {}
}

pub struct Taking {
    pub show: Arc<Show>,
    /// It can be seen on the other side, and is better.
    pub hevc: bool,
    pub key: Arc<AtomicBool>,
    pub over: Arc<AtomicBool>,
    /// What is shown, for those who follow the pointer.
    pub area: Arc<Mutex<Area>>,
}

impl Taking {
    pub fn run(&self, mut source: impl Source) -> Result<()> {
        let mut on_chip = true;
        while !self.over.load(Relaxed) {
            let area = source.area();
            *self.area.lock() = area;
            let size = source.dots();
            let film = Film::open(size, self.hevc, on_chip)?;
            on_chip = film.is_on_chip();
            match self.take(&mut source, film, size) {
                Ok(()) => {}
                Err(e) if on_chip => {
                    tracing::warn!("the graphics chip does not do it: {e:#}");
                    on_chip = false;
                }
                Err(e) => return Err(e),
            }
            if !self.over.load(Relaxed) {
                source = source.anew()?;
            }
        }
        Ok(())
    }

    /// Until it is over, or the monitor has another size.
    pub fn take(&self, from: &mut impl Source, mut film: Film, size: (u32, u32)) -> Result<()> {
        from.work_for(&film, size)?;
        let (width, height) = fit(size);
        let able = film.able((width, height));
        let mut grain = Grain::new(able);
        let mut last = Instant::now() - CLOSEST;
        let mut begun = false;
        let mut told = Told60::default();
        while !self.over.load(Relaxed) {
            let pause = self.show.pause().max(CLOSEST.saturating_sub(last.elapsed()));
            if !pause.is_zero() {
                from.rest();
                thread::sleep(pause.min(GLANCE));
                continue;
            }
            let fresh = self.key.swap(false, Relaxed) || !begun;
            let room = self.show.room();
            let rest = grain.rest(Instant::now());
            let wait = match rest {
                Rest::Wait(t) if !fresh => t.min(GLANCE),
                Rest::Done if !fresh => GLANCE,
                _ => Duration::ZERO,
            };
            let news = match from.changed(wait)? {
                News::Resized => return Ok(()),
                n => n,
            };
            let began = Instant::now();
            let (mut taken, mut tries) = (Duration::ZERO, 0);
            let data = if news == News::Nothing && !fresh {
                let Rest::Better(to, time) = rest else { continue };
                grain.still(to, room.of(time), &mut |qp: i32, part: Part| {
                    tries += 1;
                    film.make(false, qp, part)
                })?
            } else {
                let Some(picture) = from.take()? else { return Ok(()) };
                film.look_at(picture)?;
                let look = film.look()?;
                last = began;
                taken = began.elapsed();
                grain.moving(began, look, fresh, room, &mut |qp: i32, part: Part| {
                    tries += 1;
                    film.make(fresh, qp, part)
                })?
            };
            // Nothing that could be seen.
            let Some(data) = data else {
                if news != News::Nothing {
                    tracing::trace!("screen: nothing new in it");
                }
                continue;
            };
            film.keep();
            if fresh {
                grain.learn(&mut |qp: i32, part: Part| film.make(false, qp, part))?;
            }
            begun = true;
            from.sent(&grain, data.len(), room);
            told.add(taken, began.elapsed() - taken, tries, grain.worst(), data.len());
            let p = Picture { width: width as u16, height: height as u16, key: fresh, hevc: film.is_hevc(), half: false, data };
            if !self.show.send(p) {
                break;
            }
        }
        Ok(())
    }
}

/// What to know about the last pictures, for the log.
#[derive(Default)]
struct Told60 {
    n: u32,
    take: Duration,
    make: Duration,
    tries: u32,
    qp: i32,
    bytes: usize,
}

impl Told60 {
    fn add(&mut self, take: Duration, make: Duration, tries: u32, qp: i32, bytes: usize) {
        self.n += 1;
        self.take += take;
        self.make += make;
        self.tries += tries;
        self.qp += qp;
        self.bytes += bytes;
        if self.n == 60 {
            let n = self.n;
            tracing::debug!(
                take = ?self.take / n, make = ?self.make / n, tries = self.tries, qp = self.qp / n as i32,
                bytes = self.bytes / n as usize, "screen: 60 pictures"
            );
            *self = Self::default();
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Pixels of four bytes each: blue, green, red and one that does not count.
    pub fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| { let [r, g, b] = f(x, y); [b, g, r, 255] }).collect()
    }

    #[test]
    fn large_screens_are_shown_smaller() {
        assert_eq!(fit((1920, 1080)), (1920, 1080));
        assert_eq!(fit((1367, 769)), (1366, 768));
        assert_eq!(fit((3840, 2160)), (1920, 1080));
        assert_eq!(fit((1440, 2560)), (1080, 1920));
    }
}
