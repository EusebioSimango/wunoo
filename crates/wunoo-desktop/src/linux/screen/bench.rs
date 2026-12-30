//! What is seen of a screen over links of all kinds. All of it is real but the screen, which is
//! a recording, and the link.
//!
//! `SCENE=recording.mkv LINK=thin cargo test --profile fast -p wunoo-desktop -- --ignored --nocapture over_links`

use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    io::Read,
    net::{SocketAddr, UdpSocket},
    process::{Command, Stdio},
    sync::mpsc,
};

use wunoo_core::{DeviceKind, Event, EventSink, NodeConfig, PointerShape, Viewer};

use parking_lot::Mutex;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::film::{Rest, Taking, Told};

/// In each direction.
#[derive(Clone, Copy)]
struct Link {
    name: &'static str,
    mbit: f64,
    ms: f64,
    /// Up to that many more, at random.
    jitter: f64,
    /// Parts of a hundred that never arrive.
    loss: f64,
    /// Milliseconds awake, on average, before it sleeps for one of these.
    naps: Option<(f64, &'static [u64])>,
}

const LINKS: &[Link] = &[
    Link { name: "good", mbit: 150.0, ms: 2.0, jitter: 1.0, loss: 0.0, naps: None },
    // A hotspot on 2.4 GHz with Bluetooth next to it, as measured.
    Link { name: "naps", mbit: 12.0, ms: 3.0, jitter: 3.0, loss: 0.2, naps: Some((150.0, &[30, 50, 100, 100, 100, 200, 200, 300, 400, 1000])) },
    Link { name: "slow", mbit: 5.0, ms: 15.0, jitter: 5.0, loss: 0.5, naps: None },
    Link { name: "thin", mbit: 2.0, ms: 30.0, jitter: 10.0, loss: 0.2, naps: None },
    Link { name: "thinnest", mbit: 0.6, ms: 80.0, jitter: 20.0, loss: 1.0, naps: None },
    Link { name: "lossy", mbit: 8.0, ms: 20.0, jitter: 5.0, loss: 3.0, naps: None },
];

/// The same every time.
struct Dice(u64);
impl Dice {
    fn roll(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

type Naps = Arc<Mutex<Vec<(Instant, Instant)>>>;

/// Runs for as long as the test does. Returns where to send to.
fn run_link(l: Link, to: SocketAddr, naps: Naps) -> SocketAddr {
    let (a, b) = (UdpSocket::bind("127.0.0.1:0").unwrap(), UdpSocket::bind("127.0.0.1:0").unwrap());
    b.connect(to).unwrap();
    a.set_nonblocking(true).unwrap();
    b.set_nonblocking(true).unwrap();
    let here = a.local_addr().unwrap();
    thread::Builder::new().name("link".into()).spawn(move || {
        let start = Instant::now();
        let mut dice = Dice(88172645463325252);
        let mut peer = None;
        let mut on_way: BinaryHeap<Reverse<(Duration, u64, usize, Vec<u8>)>> = BinaryHeap::new();
        let (mut free, mut there, mut nap, mut n) = ([Duration::ZERO; 2], [Duration::ZERO; 2], (Duration::ZERO, Duration::ZERO), 0);
        let mut buf = vec![0; 65536];
        let ms = |v: f64| Duration::from_secs_f64(v / 1000.0);
        loop {
            let now = start.elapsed();
            while on_way.peek().is_some_and(|p| p.0.0 <= now) {
                let Reverse((_, _, way, data)) = on_way.pop().unwrap();
                let _ = match (way, peer) {
                    (0, _) => b.send(&data),
                    (_, Some(p)) => a.send_to(&data, p),
                    _ => Ok(0),
                };
            }
            let mut any = false;
            for (way, s) in [&a, &b].into_iter().enumerate() {
                while let Ok((len, from)) = s.recv_from(&mut buf) {
                    any = true;
                    if way == 0 {
                        peer = Some(from);
                    }
                    let now = start.elapsed();
                    if dice.roll() * 100.0 < l.loss {
                        continue;
                    }
                    let mut at = free[way].max(now);
                    // Its queue is full.
                    if at - now > ms(500.0) {
                        continue;
                    }
                    if let Some((awake, asleep)) = l.naps {
                        while at > nap.1 {
                            let from = nap.1 + ms(-awake * (1.0 - dice.roll()).ln());
                            nap = (from, from + ms(asleep[(dice.roll() * asleep.len() as f64) as usize] as f64));
                            naps.lock().push((start + nap.0, start + nap.1));
                        }
                        if at >= nap.0 {
                            at = nap.1;
                        }
                    }
                    at += Duration::from_secs_f64((len + 28) as f64 * 8.0 / (l.mbit * 1e6));
                    free[way] = at;
                    n += 1;
                    // They do not overtake each other.
                    there[way] = there[way].max(at + ms(l.ms + dice.roll().powi(4) * l.jitter));
                    on_way.push(Reverse((there[way], n, way, buf[..len].to_vec())));
                }
            }
            if !any {
                let next = on_way.peek().map_or(Duration::from_millis(1), |p| p.0.0.saturating_sub(start.elapsed()));
                thread::sleep(next.min(Duration::from_micros(300)));
            }
        }
    }).unwrap();
    here
}

/// A recording of a screen, 60 pictures a second.
struct Scene {
    pictures: Arc<Vec<Arc<Surface>>>,
    start: Instant,
    /// The one that was looked at last, and those that were sent.
    at: usize,
    when: Instant,
    sent: Arc<Mutex<Vec<Sent>>>,
}

#[derive(Clone, Copy)]
struct Sent {
    when: Instant,
    gone: Instant,
    picture: usize,
    /// How coarse the worst tile is, and all of them on average.
    worst: i32,
    qp: i32,
    bytes: usize,
    room: Room,
}

impl Scene {
    const SIZE: (u32, u32) = (1920, 1080);

    fn load(chip: &Arc<Chip>) -> Vec<Arc<Surface>> {
        let file = std::env::var("SCENE").expect("SCENE is a recording of a screen");
        let args = ["-loglevel", "error", "-i", &file, "-vf", "scale=1920:1080", "-r", "60", "-f", "rawvideo", "-pix_fmt", "bgr0", "-"];
        let mut p = Command::new("ffmpeg").args(args).stdout(Stdio::piped()).spawn().unwrap();
        let mut out = p.stdout.take().unwrap();
        let canvas = chip.canvas(Self::SIZE).unwrap();
        let (mut px, mut before) = (vec![0; 1920 * 1080 * 4], vec![]);
        let mut all: Vec<Arc<Surface>> = vec![];
        while out.read_exact(&mut px).is_ok() {
            if px == before {
                all.push(all.last().unwrap().clone());
                continue;
            }
            canvas.fill(&px).unwrap();
            let s = chip.small_canvas(Self::SIZE).unwrap();
            chip.copy(&canvas, &s).unwrap();
            all.push(Arc::new(s));
            before.clone_from(&px);
        }
        let _ = p.wait();
        all
    }

    fn now(&self) -> usize {
        (self.start.elapsed().as_secs_f64() * 60.0) as usize
    }
}

impl Source for Scene {
    fn area(&self) -> Area {
        (0, 0, Self::SIZE.0 as u16, Self::SIZE.1 as u16)
    }
    fn anew(self) -> Result<Self> {
        Ok(self)
    }
    fn work_for(&mut self, _: &Film, _: (u32, u32)) -> Result<()> {
        Ok(())
    }
    fn changed(&mut self, wait: Duration) -> Result<News> {
        let until = Instant::now() + wait;
        loop {
            let now = self.now();
            if now >= self.pictures.len() {
                return Ok(News::Resized);
            }
            if !Arc::ptr_eq(&self.pictures[now], &self.pictures[self.at]) {
                return Ok(News::Drawn);
            }
            let next = self.start + Duration::from_secs_f64((now + 1) as f64 / 60.0 + 1e-4);
            if next > until {
                thread::sleep(until.saturating_duration_since(Instant::now()));
                return Ok(News::Nothing);
            }
            thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    }
    fn take(&mut self) -> Result<Option<Taken<'_>>> {
        self.at = self.now().min(self.pictures.len() - 1);
        self.when = Instant::now();
        Ok(Some(Taken::Card(&self.pictures[self.at])))
    }
    fn sent(&mut self, grain: &Grain, bytes: usize, room: Room) {
        let (worst, qp) = (grain.worst(), grain.mean());
        self.sent.lock().push(Sent { when: self.when, gone: Instant::now(), picture: self.at, worst, qp, bytes, room });
    }
}

/// Notes when pictures arrive, and is done with them after some time.
struct Seen(Arc<Mutex<Vec<Instant>>>);
impl Viewer for Seen {
    fn on_picture(&self, _: Picture, _: bool) -> bool {
        thread::sleep(Duration::from_millis(5));
        self.0.lock().push(Instant::now());
        true
    }
    fn on_shape(&self, _: PointerShape) {}
    fn on_pointer(&self, _: f32, _: f32, _: u32) {}
    fn on_quiet(&self, _: bool) {}
    fn on_end(&self) {}
}

struct Sink(Mutex<mpsc::Sender<Event>>);
impl EventSink for Sink {
    fn on_event(&self, e: Event) {
        let _ = self.0.lock().send(e);
    }
}

pub(in crate::linux) fn node(name: &str, dir: &std::path::Path) -> (Arc<Node>, mpsc::Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let p = |s: &str| dir.join(name).join(s).display().to_string();
    let cfg = NodeConfig {
        data_dir: p("data"),
        download_dir: p("downloads"),
        name: name.into(),
        kind: DeviceKind::Desktop,
        os: "test".into(),
        port: UdpSocket::bind("[::]:0").unwrap().local_addr().unwrap().port(),
        discovery: false,
        on_battery: false,
        camera: false,
        microphone: false, along: true,
    };
    (Node::start(cfg, Arc::new(Sink(Mutex::new(tx)))).unwrap(), rx)
}

/// Parts of the recording that `codec/scene.py` makes, in pictures.
const PARTS: [(&str, usize, usize); 3] = [("scroll", 60, 240), ("typing", 240, 360), ("video", 420, 600)];
const SWITCH: usize = 360;
const BEFORE: Duration = Duration::from_secs(2);

#[test]
#[ignore = "needs a graphics chip and a recording"]
fn over_links() {
    let filter = tracing_subscriber::EnvFilter::from_default_env();
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_test_writer().try_init();
    let kind = if std::env::var("KIND").is_ok_and(|k| k == "h264") { Kind::H264 } else { Kind::Hevc };
    let only = std::env::var("LINK").ok();
    let chip = Chip::all().next().unwrap();
    let pictures = Arc::new(Scene::load(&chip));
    assert_eq!(pictures.len(), 660, "not the recording that this knows");
    for l in LINKS.iter().filter(|l| only.as_ref().is_none_or(|o| o.split(',').any(|o| o == l.name))) {
        let dir = std::env::temp_dir().join(format!("wunoo-bench-{}", std::process::id()));
        let ((a, on_a), (b, on_b)) = (node("a", &dir), node("b", &dir));
        // All that they say to each other goes over the link.
        let naps = Naps::default();
        let there = run_link(*l, format!("127.0.0.1:{}", b.port()).parse().unwrap(), naps.clone());
        a.pair_with_link(format!("{}&a={there}", b.create_pair_link().split("&a=").next().unwrap())).unwrap();
        for on in [&on_a, &on_b] {
            while !matches!(on.recv_timeout(Duration::from_secs(20)).expect("no connection"), Event::Connected { .. }) {}
        }
        thread::sleep(Duration::from_millis(500));
        if std::env::var_os("HURRY").is_some() {
            // Whatever is started from these is in a hurry, too.
            let all = crate::linux::hurry::all().map(|(t, _)| t).collect();
            tokio::runtime::Runtime::new().unwrap().block_on(crate::linux::hurry::ask(all)).unwrap();
        }
        let seen = Arc::new(Mutex::new(vec![]));
        b.watch_screen(a.id(), "s".into(), Arc::new(Seen(seen.clone())));
        let (key, over) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let told = Told { key: key.clone(), over: over.clone(), tell: Box::new(|_| {}) };
        let show = a.show_screen(b.id(), "s".into(), true, Arc::new(told)).unwrap();
        let taking = Taking { show, hevc: kind == Kind::Hevc, key, over, area: Default::default() };
        let maker = Maker::with(&chip, Scene::SIZE, &[kind]).unwrap();
        let film = Film::Chip { maker: Box::new(maker), canvas: None, from: Scene::SIZE };
        // It is there for a while before anything happens on it.
        let start = Instant::now() + BEFORE;
        let sent = Arc::new(Mutex::new(vec![]));
        let mut scene = Scene { pictures: pictures.clone(), start, at: 0, when: start, sent: sent.clone() };
        taking.take(&mut scene, film, Scene::SIZE).unwrap();
        thread::sleep(Duration::from_millis(1500));
        report(l, start, &pictures, &sent.lock(), &seen.lock(), &naps.lock());
        (a.shutdown(), b.shutdown());
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// What is made of the recording if the room is always the same: `ROOM` in Mbit/s, and one in
/// `EACH` pictures.
#[test]
#[ignore = "needs a graphics chip and a recording"]
fn in_a_room() {
    let var = |v: &str, or: f64| std::env::var(v).map_or(or, |v| v.parse().unwrap());
    let kind = if std::env::var("KIND").is_ok_and(|k| k == "h264") { Kind::H264 } else { Kind::Hevc };
    let room = Room { rate: var("ROOM", 2.0) * 125e3, most: usize::MAX, each: 0.0, byte: 0.0 };
    let chip = Chip::all().next().unwrap();
    let pictures = Scene::load(&chip);
    let maker = Maker::with(&chip, Scene::SIZE, &[kind]).unwrap();
    let mut film = Film::Chip { maker: Box::new(maker), canvas: None, from: Scene::SIZE };
    let mut grain = Grain::new(film.able(Scene::SIZE));
    let mut before: Option<&Arc<Surface>> = None;
    let start = Instant::now();
    let before_it = (0..BEFORE.as_secs() as i32 * 60).map(|i| (i - BEFORE.as_secs() as i32 * 60, &pictures[0]));
    let all = before_it.chain(pictures.iter().enumerate().map(|(i, p)| (i as i32, p)));
    for (i, p) in all.step_by(var("EACH", 2.0) as usize) {
        let first = before.is_none();
        let still = before.is_some_and(|b| Arc::ptr_eq(b, p));
        before = Some(p);
        let now = start + Duration::from_secs_f64(f64::from(i) / 60.0 + BEFORE.as_secs_f64());
        let look = if still { Look::default() } else {
            film.look_at(Taken::Card(p)).unwrap();
            film.look().unwrap()
        };
        let new = look.changed.iter().filter(|c| **c).count();
        let mut tried = String::new();
        let what = |o: &[crate::film::Patch]| o.iter().map(|p| format!("{:?}x{:?}", p.rows, p.cols)).collect::<Vec<_>>().join("+");
        let mut make = |qp: i32, part: Part| {
            let d = film.make(first, qp, part)?;
            let what = match part {
                Part::All => "all".into(),
                Part::Only(o) => what(o),
                Part::Finer(o, f, _) => format!("{} patches, finer {}", o.len(), what(f)),
            };
            tried += &format!(" | {qp} {what}: {}", d.len());
            Ok(d)
        };
        let d = if still {
            let Rest::Better(to, time) = grain.rest(now) else { continue };
            grain.still(to, room.of(time), &mut make)
        } else {
            grain.moving(now, look, first, room, &mut make)
        }.unwrap();
        println!("{i:3} {} {new:3} new, {} worst {} mean {}{tried}", if still { "still " } else { "moving" }, d.as_ref().map_or(0, Vec::len), grain.worst(), grain.mean());
        if d.is_some() {
            film.keep();
        }
        if first {
            grain.learn(&mut |qp: i32, part: Part| film.make(false, qp, part)).unwrap();
        }
    }
}

fn report(l: &Link, start: Instant, pictures: &[Arc<Surface>], sent: &[Sent], seen: &[Instant], naps: &[(Instant, Instant)]) {
    let made = |p: usize| start + Duration::from_secs_f64(p as f64 / 60.0);
    let ms = |t: Instant, p: usize| t.saturating_duration_since(made(p)).as_secs_f64() * 1e3;
    let all: Vec<_> = sent.iter().copied().zip(seen.iter().copied()).collect();
    let total: usize = sent.iter().map(|s| s.bytes).sum();
    println!("== {}: {} Mbit/s, {} ms; {} of {} pictures there, {} K", l.name, l.mbit, l.ms, seen.len(), sent.len(), total / 1024);
    if std::env::var_os("DETAIL").is_some() {
        for (s, t) in &all {
            let at = |t: Instant| (t - (start - BEFORE)).as_millis() as i64 - BEFORE.as_millis() as i64;
            println!(
                "{:5} made {:5} sent {:5} there; picture {:3} qp {:2} {:2} {:6} bytes, old {:4.0}; {:5.1} Mbit/s, {:6} at most",
                at(s.when), at(s.gone), at(*t), s.picture, s.qp, s.worst, s.bytes, ms(*t, s.picture), s.room.rate * 8e-6, s.room.most
            );
        }
    }
    let nap = |t: Instant| naps.iter().find(|n| (n.0..n.1).contains(&t));
    if std::env::var_os("DETAIL").is_some() {
        let at = |t: Instant| t.saturating_duration_since(start).as_millis();
        println!("asleep {:?}", naps.iter().filter(|n| n.1 > start).map(|n| (at(n.0), at(n.1))).collect::<Vec<_>>());
    }
    if let Some((s, t)) = all.first() {
        println!("   begin   {:4.0} ms, qp {}, {} K", (*t - (start - BEFORE)).as_secs_f64() * 1e3, s.qp, s.bytes / 1024);
    }
    for (name, from, to) in PARTS {
        // Without the first moments, which are about what was before.
        let part: Vec<_> = all.iter().filter(|(s, _)| (from + 6..to).contains(&s.picture)).collect();
        let moves: Vec<_> = part.windows(2).filter(|w| w[0].0.picture != w[1].0.picture).map(|w| w[1]).collect();
        if moves.is_empty() {
            println!("   {name:7} nothing");
            continue;
        }
        // From when something changes until that, or what came after it, is seen.
        let changes: Vec<_> = (from + 6..to).filter(|p| !Arc::ptr_eq(&pictures[*p], &pictures[p - 1])).collect();
        // What would be possible if everything was sent just when the radio can send it.
        let mut best: Vec<f64> = changes.iter().map(|c| nap(made(*c)).map_or(0.0, |n| ms(n.1, *c)) + l.ms).collect();
        best.sort_by(f64::total_cmp);
        let best = if naps.is_empty() { String::new() } else { format!(" (possible {:.0}, {:.0}, {:.0})", best[best.len() / 2], best[best.len() * 9 / 10], best[best.len() - 1]) };
        let mut ages: Vec<f64> = changes.iter().copied().map(|c| all.iter().find(|(s, _)| s.picture >= c).map_or(9999.0, |(_, t)| ms(*t, c))).collect();
        ages.sort_by(f64::total_cmp);
        let stop = moves.windows(2).map(|w| (w[1].1 - w[0].1).as_secs_f64() * 1e3).fold(0.0, f64::max);
        let secs = (to - from) as f64 / 60.0;
        let qp: i32 = part.iter().map(|(s, _)| s.qp).sum();
        let bytes: usize = part.iter().map(|(s, _)| s.bytes).sum();
        println!(
            "   {name:7} {:3.0}/s, seen after {:4.0} ms, one of ten {:4.0}, worst {:4.0}{best}, longest stop {:4.0}; qp {:2}, {:.2} Mbit/s",
            moves.len() as f64 / secs, ages[ages.len() / 2], ages[ages.len() * 9 / 10], ages[ages.len() - 1], stop,
            qp / part.len() as i32, bytes as f64 * 8.0 / secs / 1e6
        );
    }
    let after = |qp: i32| {
        let first = all.iter().find(|(s, _)| (SWITCH..420).contains(&s.picture) && s.worst <= qp);
        first.map_or("-".into(), |(s, t)| format!("{:.0} ms (qp {}, {} K)", ms(*t, SWITCH), s.worst, s.bytes / 1024))
    };
    println!("   switch  seen after {}, to be read after {}, sharp after {}, all after {}", after(51), after(40), after(32), after(24));
}
