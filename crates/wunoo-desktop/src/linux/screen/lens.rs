//! The camera of this computer, for the other devices. PipeWire has them all, and knows when one is
//! plugged in.

use std::{
    ffi::{CStr, c_char, c_int, c_void},
    fs, ptr,
    sync::{Arc, mpsc::{self, Sender}},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use parking_lot::{Condvar, Mutex};
use yuv::{YuvBiPlanarImage, YuvConversionMode, YuvPackedImage, YuvRange, YuvStandardMatrix};
use zune_jpeg::{JpegDecoder, zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions}};
use wunoo_core::say;

use super::{
    Film,
    cast::{Agreed, BUFFERS, DMABUF, MEMORY, MEMORY_FD, PIXELS, RATE, SIZE, VIDEO, agreed},
    grab::Taken,
};
use crate::film::{Area, News, Source};
use crate::linux::pipewire::*;

const YUY2: u32 = 4;
const NV12: u32 = 23;
const JPEG: u32 = 0x20002;

/// Cameras take a second or two to begin.
const TO_BEGIN: Duration = Duration::from_secs(8);
/// Nothing comes from one that was unplugged, and nobody says so in every case.
const SILENT: Duration = Duration::from_secs(5);

/// One that is there.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    number: u32,
    /// By which it is asked for.
    pub node: String,
    /// For people.
    pub name: String,
    first: i32,
}

/// What it says about itself, as people would write it.
fn called(about: &str) -> String {
    let s = about.trim_end_matches(" (V4L2)").replace('_', " ");
    if s.trim().is_empty() { say!("Camera") } else { s.trim().into() }
}

impl Found {
    /// SAFETY: as for `Dict::get`.
    unsafe fn new(number: u32, p: &Dict) -> Option<Self> {
        let get = |key| unsafe { p.get(key) }.unwrap_or_default();
        let (node, about) = (get(c"node.name"), get(c"node.description"));
        if get(c"media.class") != "Video/Source" || get(c"media.role") != "Camera" || node.is_empty() {
            return None;
        }
        // The one that programs here see phones through would only show another device to itself.
        if about.starts_with("Wunoo") {
            return None;
        }
        // Others of that kind show what some program makes. They count only if there is no real one.
        let made = node.contains("v4l2loopback");
        Some(Self { number, name: called(about), node: node.into(), first: get(c"priority.session").parse().unwrap_or(0) - if made { 100_000 } else { 0 } })
    }
}

/// The one that the desktop would choose comes first.
fn sorted(mut all: Vec<Found>) -> Vec<Found> {
    all.sort_by_key(|f| (std::cmp::Reverse(f.first), f.number));
    all
}

/// Whether there seems to be one, for as long as PipeWire was not asked. What programs make has no
/// device behind it.
pub fn perhaps() -> bool {
    let all = fs::read_dir("/sys/class/video4linux").into_iter().flatten().flatten();
    !only_tried() && all.map(|c| c.path().join("device")).any(|d| d.exists())
}

/// Tells which cameras there are, first of all and each time that changes. For good, on a thread of
/// its own.
pub fn watch(tell: impl Fn(Vec<Found>) + Send + 'static) {
    if only_tried() {
        return;
    }
    let run = move || {
        let mut told: Option<Vec<Found>> = None;
        let mut say = |now: Vec<Found>| {
            if told.as_ref() != Some(&now) {
                tell(now.clone());
                told = Some(now);
            }
        };
        let mut pause = Duration::from_secs(5);
        loop {
            let (tx, news) = mpsc::channel();
            match Watch::new(tx) {
                Ok(_w) => {
                    pause = Duration::from_secs(5);
                    // Nothing comes if there is none.
                    let mut all = news.recv_timeout(Duration::from_secs(2)).unwrap_or(Some(vec![]));
                    while let Some(now) = &all {
                        // They come one after the other.
                        if let Ok(more) = news.recv_timeout(Duration::from_millis(200)) {
                            all = more;
                            continue;
                        }
                        say(sorted(now.clone()));
                        all = news.recv().unwrap_or(None);
                    }
                }
                Err(e) => tracing::debug!("cameras are not known: {e:#}"),
            }
            say(vec![]);
            thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_secs(60));
        }
    };
    if let Err(e) = thread::Builder::new().name("cameras".into()).spawn(run) {
        tracing::warn!("cameras are not known: {e}");
    }
}

struct Watch {
    line: Line,
    all: *mut c_void,
    _hooks: Box<[Hook; 2]>,
    _shared: Box<Seen>,
}

struct Seen {
    found: Mutex<Vec<Found>>,
    /// None once PipeWire has ended.
    news: Mutex<Sender<Option<Vec<Found>>>>,
}

static COMES: Comes = Comes::new(on_come, on_gone);
static ENDS: Ends = Ends::new(on_end);

impl Watch {
    fn new(news: Sender<Option<Vec<Found>>>) -> Result<Self> {
        let line = Line::new(c"cameras", None)?;
        let shared = Box::new(Seen { found: Mutex::default(), news: Mutex::new(news) });
        let mut hooks = Box::<[Hook; 2]>::default();
        let (data, at) = ((&raw const *shared).cast_mut().cast::<c_void>(), hooks.as_mut_ptr());
        let still = line.still();
        // SAFETY: the hooks and what is shared stay until the line has stopped.
        let all = unsafe {
            mind(line.core, at, &ENDS, data);
            listen(line.core, at.add(1), &COMES, data)
        };
        drop(still);
        if all.is_null() {
            bail!(say!("PipeWire does not tell what there is"));
        }
        Ok(Self { line, all, _hooks: hooks, _shared: shared })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.line.stop();
        // SAFETY: once, and nothing is told any more. The line goes after it.
        unsafe { (self.line.lib.pw_proxy_destroy)(self.all) };
    }
}

impl Seen {
    fn tell(&self, all: Option<Vec<Found>>) {
        let _ = self.news.lock().send(all);
    }
}

extern "C" fn on_come(d: *mut c_void, id: u32, _: u32, _: *const c_char, _: u32, props: *const Dict) {
    // SAFETY: all of it is there as long as this runs.
    let (me, found) = unsafe { (&*d.cast::<Seen>(), props.as_ref().and_then(|p| Found::new(id, p))) };
    if let Some(f) = found {
        let mut all = me.found.lock();
        all.push(f);
        me.tell(Some(all.clone()));
    }
}

extern "C" fn on_gone(d: *mut c_void, id: u32) {
    // SAFETY: as above.
    let me = unsafe { &*d.cast::<Seen>() };
    let mut all = me.found.lock();
    let before = all.len();
    all.retain(|f| f.number != id);
    if all.len() < before {
        me.tell(Some(all.clone()));
    }
}

extern "C" fn on_end(d: *mut c_void, id: u32, _: c_int, res: c_int, _: *const c_char) {
    // SAFETY: as above.
    let me = unsafe { &*d.cast::<Seen>() };
    // Others are about something that was asked for, and it goes on.
    if id == 0 && res == -libc::EPIPE {
        me.tell(None);
    }
}

/// Pictures of one camera. It is on for as long as this is there.
pub struct Lens {
    /// See [`Found`].
    pub node: String,
    line: Line,
    stream: *mut c_void,
    shared: Arc<Shared>,
    _hook: Box<Hook>,
    /// The latest one as it came, and as others can use it.
    raw: Vec<u8>,
    dots: Vec<u8>,
    next: Vec<u8>,
    size: (u32, u32),
    came: Instant,
    next_one: Next,
}

/// Another camera that takes the place of the one before, for whoever sees through it.
pub type Next = Arc<Mutex<Option<Box<Lens>>>>;

// SAFETY: whatever it shares with the thread of the line has a lock.
unsafe impl Send for Lens {}
unsafe impl Sync for Lens {}

struct Shared {
    lib: &'static Lib,
    stream: Mutex<*mut c_void>,
    state: Mutex<State>,
    told: Condvar,
}
// SAFETY: `stream` is only used on the thread of the line, or while that stands still.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

#[derive(Default)]
struct State {
    agreed: Option<Agreed>,
    raw: Vec<u8>,
    /// How long the lines are.
    line: usize,
    /// Nobody has looked at it yet.
    fresh: bool,
    failed: Option<String>,
}

static EVENTS: Events = Events::new(on_state, Some(on_param), None, on_process);

/// What would do, the best first. Most cameras are fast at this size only with JPEG, and more of it
/// only takes time on the way.
fn formats() -> Vec<Vec<u64>> {
    let any = choice(RANGE, RECTANGLE, &[&[1280, 720], &[1, 1], &[8192, 8192]]);
    let rate = |least: u32| choice(RANGE, FRACTION, &[&[30, 1], &[least, 1], &[60, 1]]);
    let form = |jpeg: bool, size: &[u32], rate: &[u32]| {
        let p = Pod::new(A_FORMAT, FORMATS).with(MEDIA, 0, &one(ID, &[VIDEO]));
        let p = if jpeg {
            p.with(SUBTYPE, 0, &one(ID, &[JPEG]))
        } else {
            p.with(SUBTYPE, 0, &one(ID, &[RAW])).with(PIXELS, 0, &choice(ONE_OF, ID, &[&[YUY2], &[YUY2], &[NV12]]))
        };
        p.with(SIZE, 0, size).with(RATE, 0, rate).done()
    };
    let (hd, more) = (one(RECTANGLE, &[1280, 720]), one(RECTANGLE, &[1920, 1080]));
    vec![
        form(false, &hd, &rate(24)),
        form(true, &hd, &rate(24)),
        form(true, &more, &rate(24)),
        form(true, &any, &rate(15)),
        form(false, &any, &rate(15)),
        form(true, &any, &rate(1)),
        form(false, &any, &rate(1)),
    ]
}

impl Lens {
    /// Turns it on, and waits for the first picture.
    pub fn new(of: &Found) -> Result<Self> {
        let line = Line::new(c"camera", None)?;
        let shared = Arc::new(Shared { lib: line.lib, stream: Mutex::new(ptr::null_mut()), state: Mutex::default(), told: Condvar::new() });
        let mut me = Self {
            node: of.node.clone(), line, stream: ptr::null_mut(), shared, _hook: Box::default(), raw: vec![], dots: vec![], next: vec![], size: (0, 0), came: Instant::now(),
            next_one: Next::default(),
        };
        let all = formats();
        let mut at: Vec<*const c_void> = all.iter().map(|p| p.as_ptr().cast()).collect();
        // Not another one in its place, should it go away.
        let about = format!("media.type=Video media.category=Capture media.role=Camera node.dont-reconnect=true target.object={}", quoted(&of.node));
        let still = me.line.still();
        let stream = me.line.stream("Wunoo", &about)?;
        *me.shared.stream.lock() = stream;
        // SAFETY: as its headers say. The hook and what is shared stay until the stream is gone.
        let r = unsafe {
            (me.line.lib.pw_stream_add_listener)(stream, &mut *me._hook, &EVENTS, Arc::as_ptr(&me.shared).cast_mut().cast());
            (me.line.lib.pw_stream_connect)(stream, INPUT, ANY, AUTOCONNECT | MAP, at.as_mut_ptr(), at.len() as u32)
        };
        drop(still);
        me.stream = stream;
        if r < 0 {
            bail!("the camera does not turn on ({r})");
        }
        let end = Instant::now() + TO_BEGIN;
        loop {
            me.wait(end)?;
            // The first ones of some cameras are not whole.
            if me.read().is_ok_and(|there| there) {
                return Ok(me);
            }
            if Instant::now() >= end {
                bail!("the camera gives no pictures. Another program may use it");
            }
        }
    }

    /// Where another one can take over from this one.
    pub fn next_one(&self) -> Next {
        self.next_one.clone()
    }

    /// Until there is a new one, or it is that late.
    fn wait(&self, end: Instant) -> Result<bool> {
        let mut s = self.shared.state.lock();
        loop {
            if let Some(why) = &s.failed {
                bail!("the camera has stopped: {why}");
            }
            if s.fresh {
                return Ok(true);
            }
            if self.shared.told.wait_until(&mut s, end).timed_out() {
                return Ok(s.fresh);
            }
        }
    }

    /// Makes `dots` of the latest one. False if there was none.
    fn read(&mut self) -> Result<bool> {
        let (a, line) = {
            let mut s = self.shared.state.lock();
            let Some(a) = s.agreed.filter(|_| s.fresh) else { return Ok(false) };
            s.fresh = false;
            std::mem::swap(&mut s.raw, &mut self.raw);
            (a, s.line)
        };
        self.size = to_dots(&a, &self.raw, line, &mut self.next)?;
        std::mem::swap(&mut self.dots, &mut self.next);
        self.came = Instant::now();
        Ok(true)
    }
}

/// What came as blue, green, red and one byte that does not count for each pixel, and its size.
fn to_dots(a: &Agreed, raw: &[u8], line: usize, dots: &mut Vec<u8>) -> Result<(u32, u32)> {
    if a.subtype == JPEG {
        let mut d = JpegDecoder::new_with_options(ZCursor::new(raw), DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA));
        d.decode_headers().ok().context("a picture that is not whole")?;
        let (w, h) = d.dimensions().context("a picture without a size")?;
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            bail!("a picture of {w} by {h}");
        }
        dots.resize(w * h * 4, 0);
        d.decode_into(dots).ok().context("a picture that is not whole")?;
        return Ok((w as u32, h as u32));
    }
    let (w, h) = a.size;
    dots.resize(w as usize * h as usize * 4, 0);
    // Small ones have the colours of old television, large ones those of the new one.
    let matrix = if h < 720 { YuvStandardMatrix::Bt601 } else { YuvStandardMatrix::Bt709 };
    let least = if a.pixels == NV12 { w as usize } else { w as usize * 2 };
    let line = if line < least { least } else { line };
    let rows = if a.pixels == NV12 { h as usize + (h as usize).div_ceil(2) } else { h as usize };
    let raw = raw.get(..line * rows).context("a picture that is not whole")?;
    let (stride, to) = (line as u32, w * 4);
    if a.pixels == NV12 {
        let (y_plane, uv_plane) = raw.split_at(line * h as usize);
        let p = YuvBiPlanarImage { y_plane, y_stride: stride, uv_plane, uv_stride: stride, width: w, height: h };
        yuv::yuv_nv12_to_bgra(&p, dots, to, YuvRange::Limited, matrix, YuvConversionMode::Balanced)?;
    } else {
        let p = YuvPackedImage { yuy: raw, yuy_stride: stride, width: w, height: h };
        yuv::yuyv422_to_bgra(&p, dots, to, YuvRange::Limited, matrix)?;
    }
    Ok((w, h))
}

impl Source for Lens {
    fn area(&self) -> Area {
        (0, 0, self.size.0 as u16, self.size.1 as u16)
    }

    fn anew(self) -> Result<Self> {
        Ok(self)
    }

    fn work_for(&mut self, _: &Film, _: (u32, u32)) -> Result<()> {
        Ok(())
    }

    fn changed(&mut self, wait: Duration) -> Result<News> {
        let next = self.next_one.lock().take();
        if let Some(mut l) = next {
            l.next_one = self.next_one.clone();
            // The one before goes off with this.
            *self = *l;
            return Ok(News::Resized);
        }
        if self.wait(Instant::now() + wait)? {
            return Ok(News::Drawn);
        }
        if self.came.elapsed() > SILENT {
            bail!("nothing comes from the camera any more");
        }
        Ok(News::Nothing)
    }

    fn take(&mut self) -> Result<Option<Taken<'_>>> {
        let before = self.size;
        // One that is not whole is left out, and what was there stays.
        if let Err(e) = self.read() {
            tracing::debug!("camera: {e:#}");
        }
        Ok((self.size == before && self.dots.len() == before.0 as usize * before.1 as usize * 4).then_some(Taken::Memory(&self.dots)))
    }
}

impl Drop for Lens {
    fn drop(&mut self) {
        self.line.stop();
        let stream = *self.shared.stream.lock();
        if !stream.is_null() {
            // SAFETY: once, and nothing is told any more. The line goes after it.
            unsafe { (self.line.lib.pw_stream_destroy)(stream) };
        }
    }
}

/// SAFETY: `d` is what was given with the listener, which lives longer than the stream.
unsafe fn shared<'a>(d: *mut c_void) -> &'a Shared {
    unsafe { &*d.cast::<Shared>() }
}

extern "C" fn on_state(d: *mut c_void, _: c_int, now: c_int, why: *const c_char) {
    let me = unsafe { shared(d) };
    if now == FAILED || now == STOPPED {
        let why = if why.is_null() { "it is gone".into() } else { unsafe { CStr::from_ptr(why) }.to_string_lossy().into_owned() };
        me.state.lock().failed.get_or_insert(why);
        me.told.notify_all();
    }
}

extern "C" fn on_param(d: *mut c_void, id: u32, p: *const c_void) {
    if id != FORMAT || p.is_null() {
        return;
    }
    // SAFETY: as above, and `p` is an object as long as this runs.
    let (me, Some(a)) = (unsafe { shared(d) }, unsafe { agreed(p) }) else { return };
    tracing::debug!(?a, "camera: agreed on pictures");
    let mut s = me.state.lock();
    (s.agreed, s.fresh) = (Some(a), false);
    drop(s);
    let buffers = Pod::new(0x40004, BUFFERS)
        .with(1, 0, &choice(RANGE, INT, &[&[4], &[2], &[8]]))
        .with(6, 0, &choice(FLAGS, INT, &[&[1 << MEMORY | 1 << MEMORY_FD | 1 << DMABUF]]))
        .done();
    let mut at = [buffers.as_ptr().cast::<c_void>()];
    // SAFETY: it is copied before it returns.
    unsafe { (me.lib.pw_stream_update_params)(*me.stream.lock(), at.as_mut_ptr(), 1) };
}

extern "C" fn on_process(d: *mut c_void) {
    let me = unsafe { shared(d) };
    let stream = *me.stream.lock();
    let mut last = ptr::null_mut::<Buffer>();
    loop {
        // SAFETY: what it gives is there until it is given back.
        let b = unsafe { (me.lib.pw_stream_dequeue_buffer)(stream) };
        if b.is_null() {
            break;
        }
        if !last.is_null() {
            unsafe { (me.lib.pw_stream_queue_buffer)(stream, last) };
        }
        last = b;
    }
    if last.is_null() {
        return;
    }
    // SAFETY: as above, and the part is inside of what it says it has.
    unsafe {
        if let Some(p) = (*(*last).is).data().first().filter(|p| !p.at.is_null()) {
            let c = *p.chunk;
            let from = c.offset.min(p.most);
            let len = c.size.min(p.most - from) as usize;
            if len > 0 && c.flags & 1 == 0 {
                let mut s = me.state.lock();
                s.raw.clear();
                s.raw.extend_from_slice(std::slice::from_raw_parts(p.at.add(from as usize), len));
                (s.line, s.fresh) = (c.stride.max(0) as usize, true);
            }
        }
        (me.lib.pw_stream_queue_buffer)(stream, last);
    }
    me.told.notify_all();
}

#[cfg(test)]
mod tests {
    use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};

    use super::*;

    fn close(dots: &[u8], to: [u8; 3]) {
        for p in dots.chunks_exact(4) {
            assert!(p.iter().zip(to).all(|(a, b)| a.abs_diff(b) < 6), "{p:?} is not {to:?}");
        }
    }

    #[test]
    fn colours_are_those_that_the_camera_saw() {
        let mut dots = vec![];
        let red: Vec<u8> = [200, 30, 40].repeat(32 * 16);
        let mut jpeg = vec![];
        JpegEncoder::new_with_quality(&mut jpeg, 95).encode(&red, 32, 16, ExtendedColorType::Rgb8).unwrap();
        let a = Agreed { size: (32, 16), pixels: 0, modifier: None, subtype: JPEG };
        assert_eq!(to_dots(&a, &jpeg, 0, &mut dots).unwrap(), (32, 16));
        close(&dots, [40, 30, 200]);
        assert!(to_dots(&a, &jpeg[..20], 0, &mut dots).is_err());

        // White, with lines that are longer than the picture.
        let a = Agreed { size: (8, 4), pixels: YUY2, modifier: None, subtype: RAW };
        assert_eq!(to_dots(&a, &[235, 128].repeat(12 * 4), 24, &mut dots).unwrap(), (8, 4));
        close(&dots, [255, 255, 255]);
        assert!(to_dots(&a, &[0; 20], 16, &mut dots).is_err());
        let a = Agreed { pixels: NV12, ..a };
        to_dots(&a, &[&[16; 32][..], &[128; 16]].concat(), 8, &mut dots).unwrap();
        close(&dots, [0, 0, 0]);
    }

    #[test]
    fn the_real_one_comes_first() {
        let f = |number, first| Found { number, node: String::new(), name: String::new(), first };
        let all = sorted(vec![f(40, -99_000), f(50, 1000), f(45, 1000)]);
        assert_eq!(all.iter().map(|f| f.number).collect::<Vec<_>>(), [45, 50, 40]);
        assert_eq!(called("Integrated_Webcam_HD (V4L2)"), "Integrated Webcam HD");
        assert_eq!((called("Front Camera"), called(" ")), ("Front Camera".to_string(), "Camera".to_string()));
    }
}
