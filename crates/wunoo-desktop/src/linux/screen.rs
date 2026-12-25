//! The screen of this computer for other devices, from X11, and the video on both ways.

use std::{
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use openh264::{
    OpenH264API,
    decoder::Decoder,
    encoder::{Complexity, Encoder, EncoderConfig, FrameRate, FrameType, QpRange, RateControlMode, UsageType, VuiConfig},
    formats::{BgraSliceU8, YUVBuffer, YUVSource},
};
use openh264_sys2 as sys;
use wunoo_core::{Node, Picture, Watched};
use x11rb::{
    connection::Connection,
    protocol::{
        Event, damage::{ConnectionExt as _, ReportLevel}, randr::ConnectionExt as _, shm::{self, ConnectionExt as _},
        xfixes::ConnectionExt as _, xproto::{ConnectionExt as _, ImageFormat},
    },
    rust_connection::RustConnection,
};

/// More does not make text clearer on the screens this is seen on, and takes time.
const LONGEST: usize = 1920;
const EVERY: Duration = Duration::from_millis(16);
/// How soon a change is noticed after a while without any.
const GLANCE: Duration = Duration::from_millis(5);
/// Not everything that draws says so.
const LOOK_ANYWAY: Duration = Duration::from_millis(500);

/// A piece of memory that the display server writes pictures to.
struct Shared {
    at: *mut u8,
    len: usize,
    seg: shm::Seg,
}
// Used by one thread at a time.
unsafe impl Send for Shared {}

impl Shared {
    fn new(conn: &RustConnection, len: usize) -> Result<Self> {
        // SAFETY: the segment is ours, and is attached for as long as `at` is used. Marking
        // it as removed only makes it go away with the last one attached.
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | 0o600);
            if id < 0 {
                bail!("no shared memory: {}", std::io::Error::last_os_error());
            }
            let at = libc::shmat(id, std::ptr::null(), 0);
            let seg = conn.generate_id()?;
            let attached = conn.shm_attach(seg, id as u32, false)?.check();
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            if at as isize == -1 {
                bail!("no shared memory: {}", std::io::Error::last_os_error());
            }
            let me = Self { at: at.cast(), len, seg };
            attached.context("the display is on another machine")?;
            Ok(me)
        }
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: attached with this length, and the server only writes during a request that
        // we wait for.
        unsafe { std::slice::from_raw_parts_mut(self.at, self.len) }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: attached in `new`.
        unsafe { libc::shmdt(self.at.cast()) };
    }
}

type Area = (i16, i16, u16, u16);

/// Takes pictures of one monitor.
pub struct Grabber {
    conn: RustConnection,
    root: u32,
    damage: u32,
    area: Area,
    shared: Shared,
    cursor: (i16, i16, u32),
    looked: Instant,
    /// What the last picture looked like, to tell whether anything changed.
    seen: Vec<u8>,
    small: Vec<u8>,
}

impl Grabber {
    pub fn new() -> Result<Self> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
            bail!("This computer cannot show its screen yet, because it uses Wayland");
        }
        let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
        let s = &conn.setup().roots[screen];
        let (root, depth) = (s.root, s.root_depth);
        if !conn.setup().pixmap_formats.iter().any(|f| f.depth == depth && f.bits_per_pixel == 32) {
            bail!("This computer cannot show its screen with so few colours");
        }
        conn.shm_query_version()?.reply().context("no shared pictures")?;
        conn.xfixes_query_version(5, 0)?.reply()?;
        conn.damage_query_version(1, 1)?.reply()?;
        let damage = conn.generate_id()?;
        conn.damage_create(damage, root, ReportLevel::NON_EMPTY)?.check()?;
        let area = monitor(&conn, root)?;
        let shared = Shared::new(&conn, area.2 as usize * area.3 as usize * 4)?;
        Ok(Self {
            conn,
            root,
            damage,
            area,
            shared,
            cursor: (0, 0, 0),
            looked: Instant::now() - LOOK_ANYWAY,
            seen: vec![],
            small: vec![],
        })
    }

    /// True if there is a new picture for `picture`.
    pub fn grab(&mut self) -> Result<bool> {
        let mut drawn = false;
        while let Some(e) = self.conn.poll_for_event()? {
            drawn |= matches!(e, Event::DamageNotify(_));
        }
        if drawn {
            self.conn.damage_subtract(self.damage, 0u32, 0u32)?;
        }
        let p = self.conn.xfixes_get_cursor_image()?.reply()?;
        let cursor = (p.x, p.y, p.cursor_serial);
        if self.looked.elapsed() >= LOOK_ANYWAY {
            // The monitor may have been turned, or have another resolution.
            let (.., w, h) = self.area;
            let area = again(&self.conn, self.root, self.area)?;
            if (area.2, area.3) != (w, h) {
                self.shared = Shared::new(&self.conn, area.2 as usize * area.3 as usize * 4)?;
            }
            self.area = area;
        } else if !drawn && cursor == self.cursor {
            return Ok(false);
        }
        self.looked = Instant::now();
        let (x, y, w, h) = self.area;
        self.conn
            .shm_get_image(self.root, x, y, w, h, !0, ImageFormat::Z_PIXMAP.into(), self.shared.seg, 0)?
            .reply()?;
        let moved = std::mem::replace(&mut self.cursor, cursor) != cursor;
        let bytes = self.shared.bytes();
        // Before the pointer is drawn on it: it is compared for itself.
        if !moved && self.seen == bytes {
            return Ok(false);
        }
        self.seen.clear();
        self.seen.extend_from_slice(bytes);
        let at = (p.x as i32 - p.xhot as i32 - x as i32, p.y as i32 - p.yhot as i32 - y as i32);
        draw(bytes, (w as i32, h as i32), &p.cursor_image, (p.width as i32, p.height as i32), at);
        Ok(true)
    }

    /// The last one taken, with an even size.
    fn picture(&mut self, yuv: &mut Option<YUVBuffer>) {
        let (w, h) = (self.area.2 as usize, self.area.3 as usize);
        let (nw, nh) = fit(w, h);
        let bytes = self.shared.bytes();
        let from: &[u8] = if (nw, nh) == (w, h) {
            bytes
        } else {
            shrink(bytes, (w, h), (nw, nh), &mut self.small);
            &self.small
        };
        if yuv.as_ref().is_none_or(|y| y.dimensions() != (nw, nh)) {
            *yuv = Some(YUVBuffer::new(nw, nh));
        }
        yuv.as_mut().unwrap().read_bgra8(BgraSliceU8::new(from, (nw, nh)));
    }
}

/// The monitor with the pointer on it: that is where the user is.
fn monitor(conn: &RustConnection, root: u32) -> Result<Area> {
    let p = conn.query_pointer(root)?.reply()?;
    let all = monitors(conn, root)?;
    let on = |a: &&Area| {
        let (x, y) = (p.root_x as i32 - a.0 as i32, p.root_y as i32 - a.1 as i32);
        (0..a.2 as i32).contains(&x) && (0..a.3 as i32).contains(&y)
    };
    all.iter().find(on).or(all.first()).copied().context("no monitor")
}

/// The same monitor as before, if it is still there.
fn again(conn: &RustConnection, root: u32, was: Area) -> Result<Area> {
    let all = monitors(conn, root)?;
    let same = all.iter().find(|a| (a.0, a.1) == (was.0, was.1));
    same.or(all.first()).copied().context("no monitor")
}

fn monitors(conn: &RustConnection, root: u32) -> Result<Vec<Area>> {
    let r = conn.randr_get_monitors(root, true)?.reply()?;
    let all: Vec<_> = r.monitors.iter().map(|m| (m.x, m.y, m.width, m.height)).collect();
    if !all.is_empty() {
        return Ok(all);
    }
    let g = conn.get_geometry(root)?.reply()?;
    Ok(vec![(0, 0, g.width, g.height)])
}

/// Puts the pointer, whose colours are multiplied with their opacity, on a picture.
fn draw(to: &mut [u8], (w, h): (i32, i32), from: &[u32], (cw, ch): (i32, i32), (x, y): (i32, i32)) {
    for cy in 0..ch {
        for cx in 0..cw {
            let (tx, ty) = (x + cx, y + cy);
            if tx < 0 || ty < 0 || tx >= w || ty >= h {
                continue;
            }
            let p = from[(cy * cw + cx) as usize].to_le_bytes();
            let rest = 255 - p[3] as u32;
            let at = ((ty * w + tx) * 4) as usize;
            for i in 0..3 {
                to[at + i] = (p[i] as u32 + to[at + i] as u32 * rest / 255).min(255) as u8;
            }
        }
    }
}

fn fit(w: usize, h: usize) -> (usize, usize) {
    let long = w.max(h);
    let to = |v: usize| if long > LONGEST { v * LONGEST / long } else { v };
    (to(w) & !1, to(h) & !1)
}

/// Each pixel from the four nearest ones.
fn shrink(from: &[u8], (w, h): (usize, usize), (nw, nh): (usize, usize), to: &mut Vec<u8>) {
    to.resize(nw * nh * 4, 0);
    let place = |i: usize, n: usize, len: usize| {
        let p = ((i * 2 + 1) * len * 128 / n).saturating_sub(128);
        let a = (p / 256).min(len - 1);
        (a, (a + 1).min(len - 1), (p % 256) as u32)
    };
    let columns: Vec<_> = (0..nw).map(|x| place(x, nw, w)).collect();
    for (y, row) in to.chunks_exact_mut(nw * 4).enumerate() {
        let (a, b, fy) = place(y, nh, h);
        let (above, below) = (&from[a * w * 4..][..w * 4], &from[b * w * 4..][..w * 4]);
        for (px, (l, r, fx)) in row.chunks_exact_mut(4).zip(&columns) {
            for i in 0..3 {
                let mix = |line: &[u8]| line[l * 4 + i] as u32 * (256 - fx) + line[r * 4 + i] as u32 * fx;
                px[i] = ((mix(above) * (256 - fy) + mix(below) * fy) >> 16) as u8;
            }
        }
    }
}

/// Makes video of pictures.
pub struct Film {
    encoder: Encoder,
    /// Of the pictures it is set up for.
    size: Option<(usize, usize)>,
}

/// Each picture is cut into this many strips, that become video at the same time.
const STRIPS: u32 = 4;
/// From 0 to 51, less is better. Below 20 the difference cannot be seen.
const COARSE: i32 = 20;

impl Film {
    pub fn new() -> Result<Self> {
        let cfg = EncoderConfig::new()
            // The same quality for each picture: what stands still has to be readable. If the
            // way there is too slow for that, there are fewer of them.
            .rate_control_mode(RateControlMode::Off)
            // The mode for screens makes smaller pictures, but takes more than twice as long.
            .usage_type(UsageType::CameraVideoRealTime)
            .complexity(Complexity::Low)
            .qp(QpRange::new(12, 40))
            .skip_frames(false)
            .adaptive_quantization(false)
            .background_detection(false)
            .scene_change_detect(false)
            .max_frame_rate(FrameRate::from_hz(60.0))
            .num_threads(STRIPS as u16)
            .vui(VuiConfig::bt601());
        Ok(Self { encoder: Encoder::with_api_config(OpenH264API::from_source(), cfg)?, size: None })
    }

    /// What `openh264` has no setting for. It takes a picture to get the encoder ready first.
    fn set_up(&mut self, yuv: &YUVBuffer) -> Result<()> {
        self.encoder.encode(yuv)?;
        let mut p = sys::SEncParamExt::default();
        // SAFETY: the encoder is ready, and this option takes and gives such a structure.
        let r = unsafe {
            let raw = self.encoder.raw_api();
            let at = (&raw mut p).cast::<std::ffi::c_void>();
            let r = raw.get_option(sys::ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, at);
            let all = &mut *at.cast::<sys::SEncParamExt>();
            // One picture alone was not cut, so it had gone back to one thread.
            all.iMultipleThreadIdc = STRIPS as u16;
            // Smooths the edges of blocks, but not across strips, which could not go together.
            all.iLoopFilterDisableIdc = 2;
            let all = &mut all.sSpatialLayers[0];
            all.iDLayerQp = COARSE;
            all.sSliceArgument.uiSliceMode = sys::SM_FIXEDSLCNUM_SLICE;
            all.sSliceArgument.uiSliceNum = STRIPS;
            r | raw.set_option(sys::ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, at)
        };
        if r != 0 {
            bail!("the encoder did not take its settings: {r}");
        }
        self.size = Some(yuv.dimensions());
        Ok(())
    }

    pub fn take(&mut self, yuv: &YUVBuffer, key: bool) -> Result<Option<Picture>> {
        let new = self.size != Some(yuv.dimensions());
        if new {
            self.set_up(yuv)?;
        }
        if key || new {
            self.encoder.force_intra_frame();
        }
        let (width, height) = yuv.dimensions();
        let bits = self.encoder.encode(yuv)?;
        let data = bits.to_vec();
        let key = matches!(bits.frame_type(), FrameType::IDR | FrameType::I);
        Ok((!data.is_empty()).then_some(Picture { width: width as u16, height: height as u16, key, data }))
    }
}

struct Told {
    key: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
    done: Box<dyn Fn() + Send + Sync>,
}

impl Watched for Told {
    fn on_key_wanted(&self) {
        self.key.store(true, Relaxed);
    }
    fn on_end(&self) {
        self.over.store(true, Relaxed);
        (self.done)();
    }
}

/// Shows this screen to `peer`, who asked for it as `id`, until it is dropped. `done` is
/// called when that is over, whoever ended it.
pub struct Showing(Arc<AtomicBool>);

impl Showing {
    pub fn start(node: &Node, peer: &str, id: &str, done: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let mut grabber = Grabber::new()?;
        let mut film = Film::new()?;
        let (key, over) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let told = Told { key: key.clone(), over: over.clone(), done: Box::new(done) };
        let show = node.show_screen(peer.into(), id.into(), Arc::new(told)).context("It is not reachable right now")?;
        // While one picture becomes video, the next one is taken.
        let (taken, take) = std::sync::mpsc::sync_channel::<(YUVBuffer, bool)>(0);
        let (used, reuse) = std::sync::mpsc::channel();
        let show = Arc::new(show);
        let (out, stop) = (show.clone(), over.clone());
        std::thread::Builder::new().name("video".into()).spawn(move || {
            let (mut spent, mut n) = (Duration::ZERO, 0);
            while let Ok((yuv, key)) = take.recv() {
                let began = Instant::now();
                let sent = film.take(&yuv, key).map(|p| p.is_none_or(|p| out.send(p)));
                spent += began.elapsed();
                n += 1;
                if n == 60 {
                    tracing::debug!(each = ?spent / n, "screen: encoding");
                    (spent, n) = (Duration::ZERO, 0);
                }
                match sent {
                    Ok(true) => drop(used.send(yuv)),
                    Ok(false) => break,
                    Err(e) => {
                        tracing::warn!("cannot show this screen: {e:#}");
                        break;
                    }
                }
            }
            out.stop();
        })?;
        std::thread::Builder::new().name("screen".into()).spawn(move || {
            let mut begun = false;
            while !stop.load(Relaxed) {
                let began = Instant::now();
                let mut pause = GLANCE;
                if show.ready() {
                    let new = match grabber.grab() {
                        Ok(n) => n,
                        Err(e) => {
                            tracing::warn!("cannot show this screen: {e:#}");
                            break;
                        }
                    };
                    let fresh = key.swap(false, Relaxed);
                    if new || fresh || !begun {
                        let mut yuv = reuse.try_iter().last();
                        grabber.picture(&mut yuv);
                        begun = true;
                        if taken.send((yuv.unwrap(), fresh)).is_err() {
                            break;
                        }
                        pause = EVERY;
                    }
                }
                std::thread::sleep(pause.saturating_sub(began.elapsed()).max(Duration::from_millis(1)));
            }
            show.stop();
        })?;
        Ok(Self(over))
    }
}

impl Drop for Showing {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

/// Makes pictures of the video that comes from another device.
pub struct Eyes {
    decoder: Decoder,
    begun: bool,
}

impl Eyes {
    pub fn new() -> Result<Self> {
        Ok(Self { decoder: Decoder::new()?, begun: false })
    }

    /// `None` if it takes a key picture to go on. Otherwise whatever there is to see: nothing
    /// yet, or the picture in what `room` makes for that size. `show` is false for one that only
    /// has to be known for the next.
    pub fn see<T>(
        &mut self,
        key: bool,
        data: &[u8],
        show: bool,
        room: impl FnOnce(u32, u32) -> T,
        bytes: impl FnOnce(&mut T) -> &mut [u8],
    ) -> Option<Option<T>> {
        if !key && !self.begun {
            return None;
        }
        match self.decoder.decode(data) {
            Ok(None) => Some(None),
            Ok(Some(p)) => {
                self.begun = true;
                if !show {
                    return Some(None);
                }
                let (w, h) = p.dimensions();
                let mut to = room(w as u32, h as u32);
                p.write_rgba8(bytes(&mut to));
                Some(Some(to))
            }
            Err(e) => {
                tracing::debug!("cannot make sense of a picture: {e}");
                self.begun = false;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| { let [r, g, b] = f(x, y); [b, g, r, 255] }).collect()
    }

    fn there_and_back(bgra: &[u8], (w, h): (usize, usize)) -> Vec<u8> {
        let mut yuv = YUVBuffer::new(w, h);
        yuv.read_bgra8(BgraSliceU8::new(bgra, (w, h)));
        let data = Film::new().unwrap().take(&yuv, true).unwrap().unwrap().data;
        let mut eyes = Eyes::new().unwrap();
        assert!(eyes.see(false, &data, true, |_, _| vec![], |v| v).is_none(), "nothing to go on from yet");
        let (w, h) = (w as u32, h as u32);
        let seen = eyes.see(true, &data, true, |a, b| { assert_eq!((a, b), (w, h)); vec![0; (a * b * 4) as usize] }, |v| v);
        seen.unwrap().unwrap()
    }

    #[test]
    fn colours_arrive_as_they_were() {
        let colours = [[255, 255, 255], [0, 0, 0], [43, 71, 217], [255, 181, 36], [184, 36, 63], [30, 160, 90]];
        // A size that no power of two divides, as screens have them.
        let (w, h) = (1366, 60);
        let seen = there_and_back(&image(w, h, |x, _| colours[x * 6 / w]), (w, h));
        for (i, c) in colours.iter().enumerate() {
            let at = (30 * w + i * w / 6 + w / 12) * 4;
            for j in 0..3 {
                assert!(seen[at + j].abs_diff(c[j]) <= 6, "{c:?} became {:?}", &seen[at..at + 3]);
            }
        }
    }

    #[test]
    fn a_picture_is_made_in_strips() {
        let mut yuv = YUVBuffer::new(640, 480);
        yuv.read_bgra8(BgraSliceU8::new(&image(640, 480, |x, y| [x as u8, y as u8, (x * y) as u8]), (640, 480)));
        let mut film = Film::new().unwrap();
        let slices = |p: Picture| openh264::nal_units(&p.data).filter(|n| matches!(n[n.iter().position(|b| *b == 1).unwrap() + 1] & 31, 1 | 5)).count();
        let first = film.take(&yuv, true).unwrap().unwrap();
        assert!(first.key);
        assert_eq!(slices(first), STRIPS as usize);
        let next = film.take(&yuv, false).unwrap().unwrap();
        assert!(!next.key);
        assert_eq!(slices(next), STRIPS as usize);
    }

    #[test]
    fn large_screens_shrink_evenly() {
        assert_eq!(fit(1920, 1080), (1920, 1080));
        assert_eq!(fit(1367, 769), (1366, 768));
        assert_eq!(fit(3840, 2160), (1920, 1080));
        assert_eq!(fit(1440, 2560), (1080, 1920));
        let mut to = vec![];
        shrink(&image(300, 200, |x, _| [(x * 255 / 299) as u8, 9, 200]), (300, 200), (200, 134), &mut to);
        assert_eq!(to.len(), 200 * 134 * 4);
        for x in 0..200 {
            let at = (77 * 200 + x) * 4;
            assert_eq!(to[at], 200);
            assert!(to[at + 2].abs_diff((x * 255 / 199) as u8) <= 2);
        }
    }

    #[test]
    fn a_pointer_at_the_edge_is_cut() {
        let mut to = image(4, 4, |_, _| [100, 100, 100]);
        // Half transparent white, already multiplied.
        draw(&mut to, (4, 4), &[0x8080_8080; 9], (3, 3), (-2, 2));
        let at = |x: usize, y: usize| to[(y * 4 + x) * 4];
        assert_eq!((at(0, 1), at(0, 2), at(0, 3), at(1, 2)), (100, 177, 177, 100));
    }

    /// `cargo test --release -- --ignored --nocapture how_fast` with a display.
    #[test]
    #[ignore]
    fn how_fast() {
        let mut g = Grabber::new().unwrap();
        let (mut e, mut eyes, mut yuv) = (Film::new().unwrap(), Eyes::new().unwrap(), None);
        let mut t = [Duration::ZERO; 4];
        let (mut n, mut bytes, mut first) = (0, 0, 0);
        let end = Instant::now() + Duration::from_secs(8);
        while Instant::now() < end {
            let a = Instant::now();
            let new = g.grab().unwrap();
            let b = Instant::now();
            if new {
                g.picture(&mut yuv);
                let c = Instant::now();
                let data = e.take(yuv.as_ref().unwrap(), n == 0).unwrap().unwrap().data;
                let d = Instant::now();
                eyes.see(true, &data, true, |w, h| vec![0; (w * h * 4) as usize], |v| v).unwrap();
                for (t, v) in t.iter_mut().zip([b - a, c - b, d - c, d.elapsed()]) {
                    *t += v;
                }
                if n == 0 { first = data.len() } else { bytes += data.len() }
                n += 1;
            }
            std::thread::sleep(EVERY.saturating_sub(a.elapsed()));
        }
        let ms = t.map(|t| (t.as_secs_f64() * 1000.0 / n.max(1) as f64 * 10.0).round() / 10.0);
        println!("{n} pictures; ms to take {}, convert {}, encode {}, decode {}; first {first} bytes, then {:.1} Mbit/s",
            ms[0], ms[1], ms[2], ms[3], bytes as f64 * 8.0 / 8.0 / 1e6);
    }
}
