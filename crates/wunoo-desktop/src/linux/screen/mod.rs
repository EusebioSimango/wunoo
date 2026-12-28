//! The screen of this computer for other devices, and the video of their screens.

#[cfg(test)]
mod bench;
mod cast;
mod eyes;
mod glass;
mod grab;
mod grain;
mod lens;
mod plain;
mod pointer;
mod va;

use std::{
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use parking_lot::Mutex;
use wunoo_core::{Node, Picture, Room, Show, Voice, Watched};

pub use cast::Cast;
pub use eyes::{Eyes, Planes, Shot, Tones};
pub use glass::Glass;
pub use grab::Area;
pub use lens::{Found, Lens, Next, perhaps as has_camera, watch as watch_cameras};
use grab::{Grabber, News, Taken};
use grain::{Able, Grain, Look, Rest};
use plain::Plain;
use va::{Chip, Kind, Maker, Part, Surface};

/// More does not make text clearer on the screens this is seen on, and takes time.
const LONGEST: u32 = 1920;
/// Pictures are not closer together than this. It is less than what screens have, so that they
/// set the beat.
const CLOSEST: Duration = Duration::from_millis(13);
/// How soon it is noticed that somebody wants something.
const GLANCE: Duration = Duration::from_millis(30);

fn fit((w, h): (u32, u32)) -> (u32, u32) {
    let long = w.max(h);
    let to = |v: u32| if long > LONGEST { v * LONGEST / long } else { v };
    (to(w) & !1, to(h) & !1)
}

/// Makes video of pictures.
enum Film {
    /// `canvas` is for pictures that have to be brought to the chip.
    Chip { maker: Box<Maker>, canvas: Option<Surface>, from: (u32, u32) },
    Plain(Box<Plain>),
}

impl Film {
    /// `kinds` are the ones that can be seen on the other side, the best one first.
    fn new(from: (u32, u32), kinds: &[Kind], on_chip: bool) -> Result<Self> {
        let to = fit(from);
        if on_chip {
            match Maker::new(to, kinds) {
                Ok(m) => return Ok(Self::Chip { maker: Box::new(m), canvas: None, from }),
                Err(e) => tracing::info!("no video from the graphics chip: {e:#}"),
            }
        }
        Ok(Self::Plain(Box::new(Plain::new(from, to)?)))
    }

    fn chip(&self) -> Option<&Arc<Chip>> {
        match self {
            Self::Chip { maker, .. } => Some(maker.chip()),
            Self::Plain(_) => None,
        }
    }

    fn is_hevc(&self) -> bool {
        matches!(self, Self::Chip { maker, .. } if maker.kind == Kind::Hevc)
    }

    fn able(&self, size: (u32, u32)) -> Able {
        match self {
            Self::Chip { maker, .. } => Able { tiles: maker.tiles(), mixes: maker.mixes(), again: true, size },
            Self::Plain(_) => Able { tiles: (1, 1), mixes: false, again: false, size },
        }
    }

    fn look_at(&mut self, p: Taken) -> Result<()> {
        match (self, p) {
            (Self::Chip { maker, .. }, Taken::Card(s)) => maker.look_at(s),
            (Self::Chip { maker, canvas, from }, Taken::Memory(px)) => {
                if canvas.is_none() {
                    *canvas = Some(maker.chip().canvas(*from)?);
                }
                let c = canvas.as_ref().unwrap();
                c.fill(px)?;
                maker.look_at(c)
            }
            (Self::Plain(p), Taken::Memory(px)) => p.look_at(px),
            (Self::Plain(_), Taken::Card(_)) => unreachable!("only a chip can use it"),
        }
    }

    /// What there is to see on it, and what of that is new.
    fn look(&mut self) -> Result<Look> {
        match self {
            Self::Chip { maker, .. } => Ok(Look { changed: maker.changed()?, detail: maker.detail() }),
            Self::Plain(_) => Ok(Look { changed: vec![true], detail: vec![] }),
        }
    }

    fn make(&mut self, key: bool, qp: i32, part: Part) -> Result<Vec<u8>> {
        match self {
            Self::Chip { maker, .. } => maker.make(key, qp, part),
            Self::Plain(p) => p.make(key, qp),
        }
    }

    fn keep(&mut self) {
        if let Self::Chip { maker, .. } = self {
            maker.keep();
        }
    }
}

/// What becomes of whoever looks at this screen.
pub enum Looks {
    /// They are out of reach, or back again.
    Away(bool),
    /// No more, whoever ended it.
    Over,
}

struct Told {
    key: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
    tell: Box<dyn Fn(Looks) + Send + Sync>,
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

/// Shows this screen to `peer`, who asked for it as `id`, until it is dropped.
pub struct Showing {
    show: Arc<Show>,
    over: Arc<AtomicBool>,
    area: Arc<Mutex<Area>>,
}

impl Showing {
    /// `hevc`, `pointer`: what the other side can do with, see `Msg::ScreenAsk`. `cast` is what
    /// the desktop gave away. Without it, the pictures come from X11.
    pub fn start(
        node: &Node,
        peer: &str,
        id: &str,
        sight: (bool, bool),
        cast: Option<Cast>,
        tell: impl Fn(Looks) + Send + Sync + 'static,
    ) -> Result<Self> {
        match cast {
            Some(c) => {
                let mouse = c.mouse();
                Self::of(node, peer, id, sight, c, |_| Ok(mouse), tell)
            }
            None => Self::of(node, peer, id, sight, Grabber::new()?, pointer::Here::new, tell),
        }
    }

    /// The same with what a camera of this computer sees.
    pub fn camera(
        node: &Node,
        peer: &str,
        id: &str,
        hevc: bool,
        lens: Lens,
        tell: impl Fn(Looks) + Send + Sync + 'static,
    ) -> Result<Self> {
        // There is no pointer in it.
        Self::of(node, peer, id, (hevc, false), lens, pointer::Here::new, tell)
    }

    fn of<M: pointer::Mouse>(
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
        let show = node.show_screen(peer.into(), id.into(), true, Arc::new(told)).context("It is not reachable right now")?;
        let area = Arc::new(Mutex::new(source.area()));
        if pointer {
            let (show, area, over) = (show.clone(), area.clone(), over.clone());
            thread::Builder::new().name("pointer".into()).spawn(move || {
                if let Err(e) = mouse(area).and_then(|m| pointer::follow(&show, m, &over)) {
                    tracing::warn!("cannot follow the pointer: {e:#}");
                }
            })?;
        }
        let kinds = if hevc { vec![Kind::Hevc, Kind::H264] } else { vec![Kind::H264] };
        let taking = Taking { show: show.clone(), kinds, key, over: over.clone(), area: area.clone() };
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
trait Source: Sized {
    /// Which part of the display they show.
    fn area(&self) -> Area;
    /// The same after it had another size.
    fn anew(self) -> Result<Self>;
    /// Whose pictures they are going to be, all of this size.
    fn work_for(&mut self, chip: Option<&Arc<Chip>>, size: (u32, u32)) -> Result<()>;
    fn changed(&mut self, wait: Duration) -> Result<News>;
    /// None if they have another size by now.
    fn take(&mut self) -> Result<Option<Taken<'_>>>;
    /// The last one is on its way.
    fn sent(&mut self, _: &Grain, _bytes: usize, _: Room) {}
}

struct Taking {
    show: Arc<Show>,
    kinds: Vec<Kind>,
    key: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
    /// What is shown, for those who follow the pointer.
    area: Arc<Mutex<Area>>,
}

impl Taking {
    fn run(&self, mut source: impl Source) -> Result<()> {
        let mut on_chip = true;
        while !self.over.load(Relaxed) {
            let area = source.area();
            *self.area.lock() = area;
            let size = (area.2.into(), area.3.into());
            let film = Film::new(size, &self.kinds, on_chip)?;
            on_chip = film.chip().is_some();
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
    fn take(&self, from: &mut impl Source, mut film: Film, size: (u32, u32)) -> Result<()> {
        from.work_for(film.chip(), size)?;
        let (width, height) = fit(size);
        let able = film.able((width, height));
        let mut grain = Grain::new(able);
        let mut last = Instant::now() - CLOSEST;
        let mut begun = false;
        let mut told = Told60::default();
        while !self.over.load(Relaxed) {
            let pause = self.show.pause().max(CLOSEST.saturating_sub(last.elapsed()));
            if !pause.is_zero() {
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
            let Some(data) = data else { continue };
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
mod tests {
    use super::*;

    pub fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| { let [r, g, b] = f(x, y); [b, g, r, 255] }).collect()
    }

    const COLOURS: [[u8; 3]; 6] = [[255, 255, 255], [0, 0, 0], [43, 71, 217], [255, 181, 36], [184, 36, 63], [30, 160, 90]];

    /// Next to each other.
    fn colours((w, h): (usize, usize)) -> Vec<u8> {
        image(w, h, |x, _| COLOURS[x * 6 / w])
    }

    fn are_seen(eyes: &mut Eyes, (w, h): (usize, usize), hevc: bool, data: Vec<u8>) {
        let p = Picture { width: w as u16, height: h as u16, key: true, hevc, half: false, data };
        let shot = eyes.see(&p, true).unwrap().expect("not at once");
        assert_eq!((shot.width as usize, shot.height as usize), (w, h));
        let mut seen = vec![0; w * h * 4];
        shot.to_rgba(&mut seen).unwrap();
        for (i, c) in COLOURS.iter().enumerate() {
            let at = (h / 2 * w + i * w / 6 + w / 12) * 4;
            for j in 0..3 {
                assert!(seen[at + j].abs_diff(c[j]) <= 6, "{c:?} became {:?}", &seen[at..at + 3]);
            }
        }
    }

    /// Made into video and seen again.
    fn colours_come_through(mut film: Film, hevc: bool, size: (usize, usize)) {
        film.look_at(Taken::Memory(&colours(size))).unwrap();
        let data = film.make(true, 20, Part::All).unwrap();
        let p = Picture { width: size.0 as u16, height: size.1 as u16, key: false, hevc, half: false, data: data.clone() };
        assert!(Eyes::default().see(&p, true).is_none(), "nothing to go on from yet");
        are_seen(&mut Eyes::default(), size, hevc, data.clone());
        if !hevc {
            are_seen(&mut Eyes::plain(), size, false, data);
        }
    }

    // A size that no power of two divides, as screens have them.
    const ODD: (usize, usize) = (1366, 60);

    #[test]
    fn colours_arrive_as_they_were() {
        let size = (ODD.0 as u32, ODD.1 as u32);
        colours_come_through(Film::Plain(Box::new(Plain::new(size, size).unwrap())), false, ODD);
    }

    #[test]
    #[ignore = "needs a graphics chip that makes video"]
    fn colours_arrive_as_they_were_from_the_chip() {
        let size = (1366, 768);
        for kind in [Kind::H264, Kind::Hevc] {
            let film = Film::new(size, &[kind], true).unwrap();
            assert!(film.chip().is_some());
            colours_come_through(film, kind == Kind::Hevc, (1366, 768));
        }
    }

    /// Phones do not all do as they are asked, but say what they did.
    #[test]
    #[ignore = "needs ffmpeg"]
    fn colours_are_what_the_video_says() {
        use std::{io::Write, process::{Command, Stdio}};
        let size = (640, 64);
        for hevc in [false, true] {
            for (space, name, range, all) in [("bt709", "bt709", "tv", false), ("bt601", "smpte170m", "tv", false), ("bt601", "smpte170m", "pc", true)] {
                let (library, form) = if hevc { ("libx265", "hevc") } else { ("libx264", "h264") };
                let turn = format!("scale=out_color_matrix={space}:out_range={range},format={}", if all { "yuvj420p" } else { "yuv420p" });
                let mut c = Command::new("ffmpeg")
                    .args(["-v", "error", "-f", "rawvideo", "-pix_fmt", "bgra", "-s", "640x64", "-i", "-", "-vf", &turn])
                    .args(["-colorspace", name, "-color_range", range, "-c:v", library, "-tune", "zerolatency", "-qp", "12", "-f", form, "-"])
                    .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
                c.stdin.take().unwrap().write_all(&colours(size)).unwrap();
                let data = c.wait_with_output().unwrap().stdout;
                assert!(!data.is_empty(), "{form} {space} {range}");
                are_seen(&mut Eyes::default(), size, hevc, data);
            }
        }
    }

    #[test]
    fn large_screens_are_shown_smaller() {
        assert_eq!(fit((1920, 1080)), (1920, 1080));
        assert_eq!(fit((1367, 769)), (1366, 768));
        assert_eq!(fit((3840, 2160)), (1920, 1080));
        assert_eq!(fit((1440, 2560)), (1080, 1920));
    }

    /// `cargo test --release -- --ignored --nocapture how_fast` with a display.
    #[test]
    #[ignore]
    fn how_fast() {
        for (chip, kind) in [(true, Kind::Hevc), (true, Kind::H264), (false, Kind::H264)] {
            let mut g = Grabber::new().unwrap();
            let size = (g.area().2.into(), g.area().3.into());
            let mut film = Film::new(size, &[kind], chip).unwrap();
            g.work_for(film.chip(), size).unwrap();
            let (mut t, mut worst) = ([Duration::ZERO; 3], Duration::ZERO);
            const N: u32 = 100;
            for n in 0..N {
                let a = Instant::now();
                let p = g.take().unwrap().unwrap();
                let b = Instant::now();
                film.look_at(p).unwrap();
                let c = Instant::now();
                film.make(n == 0, 28, Part::All).unwrap();
                film.keep();
                for (t, v) in t.iter_mut().zip([b - a, c - b, c.elapsed()]) {
                    *t += v;
                }
                worst = worst.max(a.elapsed());
                thread::sleep(Duration::from_millis(5));
            }
            let ms = t.map(|t| (t.as_secs_f64() * 1e4 / N as f64).round() / 10.0);
            println!("chip {} {kind:?}: ms to take {}, convert {}, make {}; the slowest {worst:?}", film.chip().is_some(), ms[0], ms[1], ms[2]);
        }
    }
}
