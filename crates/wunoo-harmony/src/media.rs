//! Video and sound as HarmonyOS does them: its decoder draws on a surface of the app, and its sound asks
//! for what to play next. Names and numbers are those of its headers, from version 12 of its interface on.

use std::{
    collections::VecDeque,
    ffi::{c_char, c_int, c_void},
    ptr,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use wunoo_core::Ear;

use crate::late::{Heard, takes};

/// Things of the system that are only passed on.
macro_rules! things {
    ($($name:ident)*) => { $(#[repr(C)] struct $name { _nothing: [u8; 0] })* };
}
things! { Codec Format Buffer Capability Window Builder Renderer }

#[repr(C)]
struct Attr {
    /// In microseconds.
    pts: i64,
    size: i32,
    offset: i32,
    flags: u32,
}
const KEY: u32 = 1 << 1;

#[repr(C)]
struct Callback {
    error: extern "C" fn(*mut Codec, i32, *mut c_void),
    changed: extern "C" fn(*mut Codec, *mut Format, *mut c_void),
    input: extern "C" fn(*mut Codec, u32, *mut Buffer, *mut c_void),
    output: extern "C" fn(*mut Codec, u32, *mut Buffer, *mut c_void),
}

#[link(name = "native_media_vdec")]
unsafe extern "C" {
    fn OH_VideoDecoder_CreateByMime(mime: *const c_char) -> *mut Codec;
    fn OH_VideoDecoder_Destroy(c: *mut Codec) -> c_int;
    fn OH_VideoDecoder_RegisterCallback(c: *mut Codec, to: Callback, with: *mut c_void) -> c_int;
    fn OH_VideoDecoder_SetSurface(c: *mut Codec, w: *mut Window) -> c_int;
    fn OH_VideoDecoder_Configure(c: *mut Codec, f: *mut Format) -> c_int;
    fn OH_VideoDecoder_Prepare(c: *mut Codec) -> c_int;
    fn OH_VideoDecoder_Start(c: *mut Codec) -> c_int;
    fn OH_VideoDecoder_Stop(c: *mut Codec) -> c_int;
    fn OH_VideoDecoder_PushInputBuffer(c: *mut Codec, index: u32) -> c_int;
    fn OH_VideoDecoder_RenderOutputBuffer(c: *mut Codec, index: u32) -> c_int;
    fn OH_VideoDecoder_FreeOutputBuffer(c: *mut Codec, index: u32) -> c_int;
}

#[link(name = "native_media_core")]
unsafe extern "C" {
    fn OH_AVFormat_Create() -> *mut Format;
    fn OH_AVFormat_Destroy(f: *mut Format);
    fn OH_AVFormat_SetIntValue(f: *mut Format, key: *const c_char, value: i32) -> bool;
    fn OH_AVBuffer_GetBufferAttr(b: *mut Buffer, a: *mut Attr) -> c_int;
    fn OH_AVBuffer_SetBufferAttr(b: *mut Buffer, a: *const Attr) -> c_int;
    fn OH_AVBuffer_GetAddr(b: *mut Buffer) -> *mut u8;
    fn OH_AVBuffer_GetCapacity(b: *mut Buffer) -> i32;
}

#[link(name = "native_media_codecbase")]
unsafe extern "C" {
    static OH_AVCODEC_MIMETYPE_VIDEO_AVC: *const c_char;
    static OH_AVCODEC_MIMETYPE_VIDEO_HEVC: *const c_char;
    static OH_MD_KEY_WIDTH: *const c_char;
    static OH_MD_KEY_HEIGHT: *const c_char;
    static OH_MD_KEY_MAX_INPUT_SIZE: *const c_char;
    static OH_MD_KEY_VIDEO_ENABLE_LOW_LATENCY: *const c_char;
    fn OH_AVCodec_GetCapability(mime: *const c_char, encoder: bool) -> *mut Capability;
    fn OH_AVCapability_IsHardware(c: *mut Capability) -> bool;
}

#[link(name = "native_window")]
unsafe extern "C" {
    fn OH_NativeWindow_CreateNativeWindowFromSurfaceId(id: u64, to: *mut *mut Window) -> i32;
    fn OH_NativeWindow_DestroyNativeWindow(w: *mut Window);
    fn OH_NativeWindow_NativeWindowSetScalingModeV2(w: *mut Window, mode: c_int) -> i32;
}
/// The picture fills the surface, which the app gives its shape.
const FILLS: c_int = 1;

type Fills = extern "C" fn(*mut Renderer, *mut c_void, *mut c_void, i32) -> c_int;

#[link(name = "ohaudio")]
unsafe extern "C" {
    fn OH_AudioStreamBuilder_Create(b: *mut *mut Builder, kind: c_int) -> c_int;
    fn OH_AudioStreamBuilder_Destroy(b: *mut Builder) -> c_int;
    fn OH_AudioStreamBuilder_SetSamplingRate(b: *mut Builder, rate: i32) -> c_int;
    fn OH_AudioStreamBuilder_SetChannelCount(b: *mut Builder, count: i32) -> c_int;
    fn OH_AudioStreamBuilder_SetSampleFormat(b: *mut Builder, format: c_int) -> c_int;
    fn OH_AudioStreamBuilder_SetLatencyMode(b: *mut Builder, mode: c_int) -> c_int;
    fn OH_AudioStreamBuilder_SetRendererInfo(b: *mut Builder, usage: c_int) -> c_int;
    fn OH_AudioStreamBuilder_SetRendererWriteDataCallback(b: *mut Builder, to: Fills, with: *mut c_void) -> c_int;
    fn OH_AudioStreamBuilder_GenerateRenderer(b: *mut Builder, to: *mut *mut Renderer) -> c_int;
    fn OH_AudioRenderer_GetTimestamp(r: *mut Renderer, clock: c_int, sample: *mut i64, at: *mut i64) -> c_int;
    fn OH_AudioRenderer_Start(r: *mut Renderer) -> c_int;
    fn OH_AudioRenderer_Stop(r: *mut Renderer) -> c_int;
    fn OH_AudioRenderer_Release(r: *mut Renderer) -> c_int;
}
unsafe extern "C" {
    fn clock_gettime(clock: c_int, to: *mut [i64; 2]) -> c_int;
}
const SINCE_START: c_int = 1;
const PLAYS: c_int = 1;
const BITS_16: c_int = 1;
const FAST: c_int = 1;
const MOVIE: c_int = 10;

/// In billionths of a second, by the clock that the sound goes by.
fn now() -> i64 {
    let mut t = [0; 2];
    // SAFETY: seconds, and what is left of one. Both take 64 bits on all devices that there are.
    unsafe { clock_gettime(SINCE_START, &raw mut t) };
    t[0] * 1_000_000_000 + t[1]
}

fn done(what: &str, code: c_int) -> Result<()> {
    if code != 0 {
        bail!("{what} does not work ({code})");
    }
    Ok(())
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a chip does it, rather than the processor.
fn knows(mime: *const c_char) -> bool {
    // SAFETY: a name of the system. What it gives belongs to the system.
    unsafe {
        let c = OH_AVCodec_GetCapability(mime, false);
        !c.is_null() && OH_AVCapability_IsHardware(c)
    }
}

pub fn knows_hevc() -> bool {
    // SAFETY: these never change.
    unsafe { knows(OH_AVCODEC_MIMETYPE_VIDEO_HEVC) }
}

/// What the threads of the decoder and those of the network share.
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    news: Condvar,
}

#[derive(Default)]
struct State {
    /// Where the next pictures can be put.
    free: VecDeque<(u32, usize)>,
    /// Not to be shown, as there was a newer one already.
    old: Vec<i64>,
    /// A picture has come out.
    begun: bool,
    over: bool,
}

/// SAFETY: `with` has to be what [`Decoder::open`] gives away.
unsafe fn shared<'a>(with: *mut c_void) -> &'a Shared {
    // SAFETY: it stays for good.
    unsafe { &*with.cast::<Shared>() }
}

extern "C" fn on_error(_: *mut Codec, _: i32, with: *mut c_void) {
    // SAFETY: from `open`.
    let s = unsafe { shared(with) };
    lock(&s.state).over = true;
    s.news.notify_all();
}

extern "C" fn on_changed(_: *mut Codec, _: *mut Format, _: *mut c_void) {}

extern "C" fn on_input(_: *mut Codec, index: u32, b: *mut Buffer, with: *mut c_void) {
    // SAFETY: from `open`.
    let s = unsafe { shared(with) };
    lock(&s.state).free.push_back((index, b as usize));
    s.news.notify_all();
}

extern "C" fn on_output(c: *mut Codec, index: u32, b: *mut Buffer, with: *mut c_void) {
    let mut a = Attr { pts: 0, size: 0, offset: 0, flags: 0 };
    // SAFETY: from `open`, and the buffer is there for as long as this takes.
    let (s, _) = unsafe { (shared(with), OH_AVBuffer_GetBufferAttr(b, &raw mut a)) };
    let shown = {
        let mut now = lock(&s.state);
        if now.over {
            return;
        }
        now.begun = true;
        let old = now.old.contains(&a.pts);
        now.old.retain(|t| *t > a.pts);
        !old
    };
    // SAFETY: it is said once for each. The decoder waits for this before it goes away.
    unsafe {
        if shown {
            OH_VideoDecoder_RenderOutputBuffer(c, index);
        } else {
            OH_VideoDecoder_FreeOutputBuffer(c, index);
        }
    }
}

/// Draws video on a surface.
pub struct Decoder {
    codec: *mut Codec,
    window: *mut Window,
    shared: &'static Shared,
    since: Instant,
}
// SAFETY: it may be used from any thread, by one at a time.
unsafe impl Send for Decoder {}

/// Like on other phones: no longer for a picture that is late, but the first one takes its time.
const WAIT: Duration = Duration::from_millis(200);
const WAIT_FIRST: Duration = Duration::from_secs(1);
/// Of one picture.
const LARGEST: i32 = 2 << 20;

impl Decoder {
    pub fn open(surface: u64, (width, height, hevc): (u16, u16, bool)) -> Result<Self> {
        // SAFETY: names of the system. From here on `drop` puts away what there is.
        let codec = unsafe { OH_VideoDecoder_CreateByMime(if hevc { OH_AVCODEC_MIMETYPE_VIDEO_HEVC } else { OH_AVCODEC_MIMETYPE_VIDEO_AVC }) };
        if codec.is_null() {
            bail!("there is no decoder for this video");
        }
        // A few bytes are given away for good, as nobody says when it was called for the last time.
        let shared: &'static Shared = Box::leak(Box::default());
        let mut d = Self { codec, window: ptr::null_mut(), shared, since: Instant::now() };
        let with = ptr::from_ref(shared).cast_mut().cast::<c_void>();
        // SAFETY: all of it is there, and in the order that the system wants.
        unsafe {
            done("the surface", OH_NativeWindow_CreateNativeWindowFromSurfaceId(surface, &raw mut d.window))?;
            OH_NativeWindow_NativeWindowSetScalingModeV2(d.window, FILLS);
            let callback = Callback { error: on_error, changed: on_changed, input: on_input, output: on_output };
            done("the decoder", OH_VideoDecoder_RegisterCallback(codec, callback, with))?;
            let f = OH_AVFormat_Create();
            for (key, value) in [
                (OH_MD_KEY_WIDTH, width.into()), (OH_MD_KEY_HEIGHT, height.into()), (OH_MD_KEY_MAX_INPUT_SIZE, LARGEST),
                // It would like to have a few pictures before it begins.
                (OH_MD_KEY_VIDEO_ENABLE_LOW_LATENCY, 1),
            ] {
                OH_AVFormat_SetIntValue(f, key, value);
            }
            let ok = OH_VideoDecoder_Configure(codec, f);
            OH_AVFormat_Destroy(f);
            done("video of this size", ok)?;
            done("drawing there", OH_VideoDecoder_SetSurface(codec, d.window))?;
            done("the decoder", OH_VideoDecoder_Prepare(codec))?;
            done("the decoder", OH_VideoDecoder_Start(codec))?;
        }
        Ok(d)
    }

    /// `last`: to be shown, too. False if it cannot go on.
    pub fn put(&self, data: &[u8], key: bool, last: bool) -> bool {
        let Ok(size) = i32::try_from(data.len()) else { return false };
        let mut now = lock(&self.shared.state);
        let end = Instant::now() + if now.begun { WAIT } else { WAIT_FIRST };
        let (index, b) = loop {
            if now.over {
                return false;
            }
            if let Some((i, b)) = now.free.pop_front() {
                break (i, b as *mut Buffer);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            now = self.shared.news.wait_timeout(now, left).unwrap_or_else(PoisonError::into_inner).0;
        };
        let pts = i64::try_from(self.since.elapsed().as_micros()).unwrap_or(0);
        if !last {
            now.old.push(pts);
        }
        drop(now);
        // SAFETY: the decoder lent it, and it is as large as it says.
        unsafe {
            let to = OH_AVBuffer_GetAddr(b);
            if to.is_null() || OH_AVBuffer_GetCapacity(b) < size {
                return false;
            }
            ptr::copy_nonoverlapping(data.as_ptr(), to, data.len());
            let a = Attr { pts, size, offset: 0, flags: if key { KEY } else { 0 } };
            OH_AVBuffer_SetBufferAttr(b, &raw const a) == 0 && OH_VideoDecoder_PushInputBuffer(self.codec, index) == 0
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        {
            let mut now = lock(&self.shared.state);
            now.over = true;
            now.free.clear();
        }
        // SAFETY: nobody uses them after this.
        unsafe {
            OH_VideoDecoder_Stop(self.codec);
            OH_VideoDecoder_Destroy(self.codec);
            if !self.window.is_null() {
                OH_NativeWindow_DestroyNativeWindow(self.window);
            }
        }
    }
}

struct Plays {
    ear: Arc<Ear>,
    /// What was heard, and how much of it was played.
    part: Vec<u8>,
    at: usize,
    /// So many samples were handed over so far.
    given: i64,
    heard: Option<Heard>,
    /// When that was asked. It is another program that answers.
    asked: i64,
}

/// In billionths of a second.
const ASKS_EVERY: i64 = 200_000_000;

extern "C" fn on_room(r: *mut Renderer, with: *mut c_void, to: *mut c_void, size: i32) -> c_int {
    // SAFETY: what `Speaker::open` gave away for good.
    let plays = unsafe { &*with.cast::<Mutex<Option<Plays>>>() };
    let Ok(size) = usize::try_from(size) else { return -1 };
    // SAFETY: that is how much room there is.
    let mut to = unsafe { std::slice::from_raw_parts_mut(to.cast::<u8>(), size) };
    let mut plays = lock(plays);
    let Some(p) = plays.as_mut() else {
        to.fill(0);
        return 0;
    };
    let now = now();
    if now - p.asked > ASKS_EVERY {
        p.asked = now;
        let mut h = Heard { sample: 0, at: 0 };
        // SAFETY: it is there, as it asks for this.
        p.heard = (unsafe { OH_AudioRenderer_GetTimestamp(r, SINCE_START, &raw mut h.sample, &raw mut h.at) } == 0).then_some(h);
    }
    let all = to.len();
    while !to.is_empty() {
        if p.at >= p.part.len() {
            (p.part, p.at) = (p.ear.next_in(takes(p.heard, p.given + ((all - to.len()) / 4) as i64, now)), 0);
            if p.part.is_empty() {
                to.fill(0);
                break;
            }
        }
        let n = to.len().min(p.part.len() - p.at);
        to[..n].copy_from_slice(&p.part[p.at..p.at + n]);
        p.at += n;
        to = &mut to[n..];
    }
    p.given += (all / 4) as i64;
    0
}

/// Plays what is heard on another device, for as long as it is there.
pub struct Speaker {
    renderer: *mut Renderer,
    plays: &'static Mutex<Option<Plays>>,
}
// SAFETY: it may be used from any thread, by one at a time.
unsafe impl Send for Speaker {}

impl Speaker {
    pub fn open(ear: Arc<Ear>) -> Result<Self> {
        let plays: &'static Mutex<Option<Plays>> = Box::leak(Box::new(Mutex::new(Some(Plays { ear, part: vec![], at: 0, given: 0, heard: None, asked: 0 }))));
        let mut s = Self { renderer: ptr::null_mut(), plays };
        let mut b = ptr::null_mut();
        // SAFETY: all of it is there, and in the order that the system wants.
        unsafe {
            done("sound", OH_AudioStreamBuilder_Create(&raw mut b, PLAYS))?;
            OH_AudioStreamBuilder_SetSamplingRate(b, i32::try_from(Ear::HZ).context("too often")?);
            OH_AudioStreamBuilder_SetChannelCount(b, 2);
            OH_AudioStreamBuilder_SetSampleFormat(b, BITS_16);
            OH_AudioStreamBuilder_SetLatencyMode(b, FAST);
            OH_AudioStreamBuilder_SetRendererInfo(b, MOVIE);
            OH_AudioStreamBuilder_SetRendererWriteDataCallback(b, on_room, ptr::from_ref(plays).cast_mut().cast());
            let ok = OH_AudioStreamBuilder_GenerateRenderer(b, &raw mut s.renderer);
            OH_AudioStreamBuilder_Destroy(b);
            done("sound", ok)?;
            done("sound", OH_AudioRenderer_Start(s.renderer))?;
        }
        Ok(s)
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        if !self.renderer.is_null() {
            // SAFETY: nobody uses it after this.
            unsafe {
                OH_AudioRenderer_Stop(self.renderer);
                OH_AudioRenderer_Release(self.renderer);
            }
        }
        // Only then it no longer takes what comes from there.
        *lock(self.plays) = None;
    }
}
