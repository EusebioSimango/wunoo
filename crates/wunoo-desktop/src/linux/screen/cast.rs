//! Pictures of one monitor from PipeWire, where the desktop puts them once somebody has allowed it.

use std::{
    collections::HashMap,
    ffi::{CStr, c_char, c_int, c_void},
    os::fd::{IntoRawFd, OwnedFd},
    ptr,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use parking_lot::{Condvar, Mutex};

use super::{Source, grab::{Area, News, Taken}, pointer::{self, Mouse, Shape}, va::{Chip, Surface}};
use crate::linux::load::functions;

/// The ways in which graphics chips store pictures that video can be made of, as the kernel calls
/// them: those of Intel, the best one first, and line by line, which all can.
const STORED: [u64; 4] = [0x0100_0000_0000_0009, 0x0100_0000_0000_0002, 0x0100_0000_0000_0001, 0];

functions! {
    "libpipewire-0.3.so.0" {
        pw_init(*mut c_int, *mut c_void) -> ();
        pw_thread_loop_new(*const c_char, *const c_void) -> *mut c_void;
        pw_thread_loop_get_loop(*mut c_void) -> *mut c_void;
        pw_thread_loop_start(*mut c_void) -> c_int;
        pw_thread_loop_stop(*mut c_void) -> ();
        pw_thread_loop_lock(*mut c_void) -> ();
        pw_thread_loop_unlock(*mut c_void) -> ();
        pw_thread_loop_destroy(*mut c_void) -> ();
        pw_context_new(*mut c_void, *mut c_void, usize) -> *mut c_void;
        pw_context_connect_fd(*mut c_void, c_int, *mut c_void, usize) -> *mut c_void;
        pw_context_destroy(*mut c_void) -> ();
        pw_core_disconnect(*mut c_void) -> c_int;
        pw_properties_new_string(*const c_char) -> *mut c_void;
        pw_stream_new(*mut c_void, *const c_char, *mut c_void) -> *mut c_void;
        pw_stream_add_listener(*mut c_void, *mut Hook, *const Events, *mut c_void) -> ();
        pw_stream_connect(*mut c_void, c_int, u32, c_int, *mut *const c_void, u32) -> c_int;
        pw_stream_update_params(*mut c_void, *mut *const c_void, u32) -> c_int;
        pw_stream_dequeue_buffer(*mut c_void) -> *mut Buffer;
        pw_stream_queue_buffer(*mut c_void, *mut Buffer) -> c_int;
        pw_stream_destroy(*mut c_void) -> ();
    }
}

/// In a list of theirs. Its place in memory has to stay the same.
#[repr(C)]
pub struct Hook([usize; 6]);

#[repr(C)]
pub struct Buffer {
    is: *const Parts,
    ours: *mut c_void,
    numbers: [u64; 3],
}

#[repr(C)]
struct Parts {
    metas: u32,
    datas: u32,
    meta: *const Meta,
    data: *const Data,
}

#[repr(C)]
struct Meta {
    kind: u32,
    size: u32,
    at: *const u8,
}

#[repr(C)]
struct Data {
    kind: u32,
    flags: u32,
    fd: i64,
    offset: u32,
    most: u32,
    at: *const u8,
    chunk: *const Chunk,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Chunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CursorMeta {
    id: u32,
    flags: u32,
    at: (i32, i32),
    hot: (i32, i32),
    bitmap: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BitmapMeta {
    format: u32,
    size: (u32, u32),
    stride: i32,
    offset: u32,
}

#[repr(C)]
pub struct Events {
    version: u32,
    destroy: usize,
    state: extern "C" fn(*mut c_void, c_int, c_int, *const c_char),
    control: usize,
    io: usize,
    param: extern "C" fn(*mut c_void, u32, *const c_void),
    add: usize,
    remove: extern "C" fn(*mut c_void, *mut Buffer),
    process: extern "C" fn(*mut c_void),
    rest: [usize; 3],
}

static EVENTS: Events = Events {
    version: 2,
    destroy: 0,
    state: on_state,
    control: 0,
    io: 0,
    param: on_param,
    add: 0,
    remove: on_remove,
    process: on_process,
    rest: [0; 3],
};

// The numbers are those of its headers.
const ID: u32 = 3;
const INT: u32 = 4;
const LONG: u32 = 5;
const RECTANGLE: u32 = 10;
const FRACTION: u32 = 11;
const OBJECT: u32 = 15;
const CHOICE: u32 = 19;
const RANGE: u32 = 1;
const ONE_OF: u32 = 3;
const FLAGS: u32 = 4;

const FORMATS: u32 = 3;
const FORMAT: u32 = 4;
const BUFFERS: u32 = 5;
const META: u32 = 6;

const MEDIA: u32 = 1;
const SUBTYPE: u32 = 2;
const VIDEO: u32 = 2;
const RAW: u32 = 1;
const PIXELS: u32 = 0x20001;
const MODIFIER: u32 = 0x20002;
const SIZE: u32 = 0x20003;
const RATE: u32 = 0x20004;
const MOST_RATE: u32 = 0x20005;

const RGBX: u32 = 7;
const BGRX: u32 = 8;
const RGBA: u32 = 11;
const BGRA: u32 = 12;

const HEADER_META: u32 = 1;
const CURSOR_META: u32 = 5;
const MEMORY: u32 = 1;
const MEMORY_FD: u32 = 2;
const DMABUF: u32 = 3;
const CORRUPTED: i32 = 1;

const MANDATORY: u32 = 1 << 3;
const LEFT_OPEN: u32 = 1 << 4;

const AUTOCONNECT: c_int = 1;
const MAP: c_int = 1 << 2;
const INPUT: c_int = 0;
const FAILED: c_int = -1;
const STOPPED: c_int = 0;

/// Pointers are not larger than that.
const LARGEST: u32 = 1024;

/// What one with such sides takes, with what is said about it.
const fn pointer_bytes(side: u32) -> u32 {
    size_of::<CursorMeta>() as u32 + size_of::<BitmapMeta>() as u32 + side * side * 4
}

/// What is said to PipeWire, in its own form.
struct Pod(Vec<u8>);

impl Pod {
    fn new(kind: u32, id: u32) -> Self {
        let mut me = Self(vec![]);
        me.put(&[0, OBJECT, kind, id]);
        me
    }

    fn put(&mut self, all: &[u32]) {
        self.0.extend(all.iter().flat_map(|v| v.to_ne_bytes()));
    }

    fn with(mut self, key: u32, flags: u32, value: &[u32]) -> Self {
        self.put(&[key, flags]);
        self.put(value);
        self.0.resize(self.0.len().next_multiple_of(8), 0);
        self
    }

    fn done(mut self) -> Vec<u64> {
        let size = self.0.len() as u32 - 8;
        self.0[..4].copy_from_slice(&size.to_ne_bytes());
        // Its place in memory has to be one for the longest numbers.
        self.0.chunks_exact(8).map(|c| u64::from_ne_bytes(c.try_into().unwrap())).collect()
    }
}

fn one(kind: u32, v: &[u32]) -> Vec<u32> {
    [&[v.len() as u32 * 4, kind], v].concat()
}

/// The first of `all` is the one that would be best.
fn choice(way: u32, kind: u32, all: &[&[u32]]) -> Vec<u32> {
    let each = all[0].len() as u32 * 4;
    let mut v = vec![16 + each * all.len() as u32, CHOICE, way, 0, each, kind];
    all.iter().for_each(|a| v.extend_from_slice(a));
    v
}

fn long(v: u64) -> [u32; 2] {
    let b = v.to_ne_bytes();
    [u32::from_ne_bytes(b[..4].try_into().unwrap()), u32::from_ne_bytes(b[4..].try_into().unwrap())]
}

/// Which pictures can be used here: those that stay in the card, stored in one of these ways, or
/// any in memory.
fn format(modifiers: &[u64]) -> Vec<u64> {
    let mut p = Pod::new(0x40003, FORMATS).with(MEDIA, 0, &one(ID, &[VIDEO])).with(SUBTYPE, 0, &one(ID, &[RAW]));
    if modifiers.is_empty() {
        p = p.with(PIXELS, 0, &choice(ONE_OF, ID, &[&[BGRX], &[BGRX], &[BGRA], &[RGBX], &[RGBA]]));
    } else {
        p = p.with(PIXELS, 0, &choice(ONE_OF, ID, &[&[BGRX], &[BGRX], &[BGRA]]));
        let all: Vec<[u32; 2]> = modifiers.first().into_iter().chain(modifiers).map(|m| long(*m)).collect();
        let all: Vec<&[u32]> = all.iter().map(|m| &m[..]).collect();
        p = p.with(MODIFIER, MANDATORY | LEFT_OPEN, &choice(ONE_OF, LONG, &all));
    }
    p.with(SIZE, 0, &choice(RANGE, RECTANGLE, &[&[1920, 1080], &[1, 1], &[16384, 16384]]))
        .with(RATE, 0, &choice(RANGE, FRACTION, &[&[0, 1], &[0, 1], &[1000, 1]]))
        .with(MOST_RATE, 0, &choice(RANGE, FRACTION, &[&[60, 1], &[1, 1], &[1000, 1]]))
        .done()
}

/// What to know of a format that was agreed on.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Agreed {
    size: (u32, u32),
    pixels: u32,
    modifier: Option<u64>,
}

/// SAFETY: `p` is an object of theirs.
unsafe fn agreed(p: *const c_void) -> Option<Agreed> {
    // SAFETY: it says itself how long it is.
    let all = unsafe {
        let p = p.cast::<u32>();
        std::slice::from_raw_parts(p, (*p as usize + 8) / 4)
    };
    let (mut size, mut pixels, mut modifier, mut i) = (None, 0, None, 4);
    while i + 4 <= all.len() {
        let (key, len, kind) = (all[i], all[i + 2] as usize, all[i + 3]);
        let mut v = all.get(i + 4..i + 4 + len / 4)?;
        if kind == CHOICE {
            v = v.get(4..)?;
        }
        match key {
            SIZE => size = Some((*v.first()?, *v.get(1)?)),
            PIXELS => pixels = *v.first()?,
            MODIFIER => modifier = Some(u64::from(*v.first()?) | u64::from(*v.get(1)?) << 32),
            _ => {}
        }
        i += 4 + len.next_multiple_of(8) / 4;
    }
    Some(Agreed { size: size?, pixels, modifier })
}

/// Where the pointer is, and what it looks like.
#[derive(Default)]
struct Pointer {
    /// In dots of the picture; none if it is on another monitor.
    at: Option<(i32, i32)>,
    shape: Option<Shape>,
    /// Counts the changes, and those of its shape.
    n: u64,
    shapes: u64,
}

#[derive(Default)]
struct State {
    agreed: Option<Agreed>,
    /// One that nobody has looked at yet.
    latest: Option<*mut Buffer>,
    /// The one that is looked at.
    held: Option<*mut Buffer>,
    /// They do not exist any more.
    gone: Vec<usize>,
    failed: Option<String>,
    pointer: Pointer,
}
// SAFETY: the pointers in it are only followed while the loop of PipeWire stands still.
unsafe impl Send for State {}

struct Shared {
    lib: &'static Lib,
    stream: Mutex<*mut c_void>,
    state: Mutex<State>,
    told: Condvar,
}
// SAFETY: `stream` is only used from the loop, or while it stands still.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

fn lib() -> Result<&'static Lib> {
    static LIB: OnceLock<Option<Lib>> = OnceLock::new();
    LIB.get_or_init(|| {
        let l = Lib::load().inspect_err(|e| tracing::warn!("no pictures: {e:#}")).ok()?;
        // SAFETY: it may be told nothing.
        unsafe { (l.pw_init)(ptr::null_mut(), ptr::null_mut()) };
        Some(l)
    })
    .as_ref()
    .context("This computer lacks PipeWire, which shows the screen under Wayland")
}

extern "C" fn on_state(d: *mut c_void, _: c_int, now: c_int, why: *const c_char) {
    // SAFETY: `d` is what was given with the listener, which lives longer than the stream.
    let me = unsafe { &*d.cast::<Shared>() };
    if now != FAILED && now != STOPPED {
        return;
    }
    let why = if why.is_null() { "it has ended".into() } else { unsafe { CStr::from_ptr(why) }.to_string_lossy().into_owned() };
    me.state.lock().failed.get_or_insert(why);
    me.told.notify_all();
}

extern "C" fn on_param(d: *mut c_void, id: u32, p: *const c_void) {
    if id != FORMAT || p.is_null() {
        return;
    }
    // SAFETY: as above, and `p` is an object as long as this runs.
    let (me, Some(a)) = (unsafe { &*d.cast::<Shared>() }, unsafe { agreed(p) }) else { return };
    me.state.lock().agreed = Some(a);
    tracing::debug!(?a, "screen: agreed on pictures");
    let kinds = if a.modifier.is_some() { 1 << DMABUF } else { 1 << MEMORY | 1 << MEMORY_FD };
    let all = [
        Pod::new(0x40004, BUFFERS)
            // One is looked at, one is the next, and one is drawn.
            .with(1, 0, &choice(RANGE, INT, &[&[4], &[3], &[8]]))
            .with(6, 0, &choice(FLAGS, INT, &[&[kinds]]))
            .done(),
        Pod::new(0x40005, META).with(1, 0, &one(ID, &[HEADER_META])).with(2, 0, &one(INT, &[32])).done(),
        Pod::new(0x40005, META)
            .with(1, 0, &one(ID, &[CURSOR_META]))
            .with(2, 0, &choice(RANGE, INT, &[&[pointer_bytes(64)], &[pointer_bytes(1)], &[pointer_bytes(LARGEST)]]))
            .done(),
    ];
    let mut at: Vec<*const c_void> = all.iter().map(|p| p.as_ptr().cast()).collect();
    let stream = *me.stream.lock();
    // SAFETY: they are copied before it returns.
    unsafe { (me.lib.pw_stream_update_params)(stream, at.as_mut_ptr(), at.len() as u32) };
}

extern "C" fn on_remove(d: *mut c_void, b: *mut Buffer) {
    // SAFETY: as above.
    let me = unsafe { &*d.cast::<Shared>() };
    let s = &mut *me.state.lock();
    s.gone.push(b as usize);
    for place in [&mut s.latest, &mut s.held] {
        // Only taken out: it must not be given back.
        place.take_if(|p| *p == b);
    }
}

extern "C" fn on_process(d: *mut c_void) {
    // SAFETY: as above.
    let me = unsafe { &*d.cast::<Shared>() };
    let stream = *me.stream.lock();
    let mut s = me.state.lock();
    let mut news = false;
    loop {
        // SAFETY: what it gives is there until it is given back.
        let b = unsafe { (me.lib.pw_stream_dequeue_buffer)(stream) };
        if b.is_null() {
            break;
        }
        let whole = unsafe {
            news |= s.pointer.learn(&*(*b).is);
            (*(*b).is).is_picture()
        };
        let back = if whole { s.latest.replace(b) } else { Some(b) };
        news |= whole;
        if let Some(b) = back {
            unsafe { (me.lib.pw_stream_queue_buffer)(stream, b) };
        }
    }
    drop(s);
    if news {
        me.told.notify_all();
    }
}

impl Parts {
    /// SAFETY: it comes from them and was not given back yet.
    unsafe fn data(&self) -> &[Data] {
        if self.data.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(self.data, self.datas as usize) } }
    }

    unsafe fn is_picture(&self) -> bool {
        let Some(d) = unsafe { self.data() }.first() else { return false };
        let c = unsafe { *d.chunk };
        // Only the pointer has moved.
        c.flags & CORRUPTED == 0 && (c.size > 0 || d.kind == DMABUF)
    }

    unsafe fn meta(&self, kind: u32) -> Option<&[u8]> {
        if self.meta.is_null() {
            return None;
        }
        let all = unsafe { std::slice::from_raw_parts(self.meta, self.metas as usize) };
        let m = all.iter().find(|m| m.kind == kind && !m.at.is_null())?;
        Some(unsafe { std::slice::from_raw_parts(m.at, m.size as usize) })
    }
}

/// SAFETY: `T` is made of numbers only.
unsafe fn read<T: Copy>(b: &[u8], at: usize) -> Option<T> {
    let part = b.get(at..at.checked_add(size_of::<T>())?)?;
    Some(unsafe { ptr::read_unaligned(part.as_ptr().cast()) })
}

impl Pointer {
    /// SAFETY: as for `Parts::data`.
    unsafe fn learn(&mut self, b: &Parts) -> bool {
        let Some(m) = (unsafe { b.meta(CURSOR_META) }) else { return false };
        let Some(c) = (unsafe { read::<CursorMeta>(m, 0) }) else { return false };
        let at = (c.id != 0).then_some(c.at);
        let mut news = std::mem::replace(&mut self.at, at) != at;
        if c.id != 0 && c.bitmap != 0
            && let Some(p) = unsafe { read::<BitmapMeta>(m, c.bitmap as usize) }
        {
            self.shape = shape(m, c, p);
            self.shapes += 1;
            news = true;
        }
        self.n += u64::from(news);
        news
    }
}

fn shape(all: &[u8], c: CursorMeta, p: BitmapMeta) -> Option<Shape> {
    let ((w, h), line) = (p.size, p.stride.unsigned_abs() as usize);
    if p.offset == 0 || w == 0 || h == 0 || w > LARGEST || h > LARGEST || line < w as usize * 4 || !matches!(p.format, RGBA | BGRA) {
        return None;
    }
    let from = c.bitmap as usize + p.offset as usize;
    let mut dots = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h as usize {
        dots.extend_from_slice(all.get(from + y * line..from + y * line + w as usize * 4)?);
    }
    if p.format == BGRA {
        dots.chunks_exact_mut(4).for_each(|d| d.swap(0, 2));
    }
    let hot = |v: i32, most: u32| v.clamp(0, most as i32) as u16;
    Some(Shape { size: (w as u16, h as u16), hot: (hot(c.hot.0, w), hot(c.hot.1, h)), dots })
}

/// How a picture that stays in the card is stored there.
struct Card {
    key: usize,
    fd: c_int,
    bytes: u32,
    modifier: u64,
    /// Where each part begins, and how long its lines are.
    planes: Vec<(u32, u32)>,
}

enum Got {
    Card(Card),
    /// It is in `copy`.
    Memory,
    /// They have another size by now.
    Other,
}

pub struct Cast {
    lib: &'static Lib,
    looper: *mut c_void,
    context: *mut c_void,
    core: *mut c_void,
    stream: *mut c_void,
    shared: Arc<Shared>,
    _hook: Box<Hook>,
    copy: Vec<u8>,
    /// The size that everybody who works with them expects.
    size: (u32, u32),
    chip: Option<Arc<Chip>>,
    /// Those in the card, as the chip knows them. There are a few that take turns.
    known: HashMap<usize, Surface>,
}
// SAFETY: whatever it shares with the loop is only used while that stands still, or has a lock.
unsafe impl Send for Cast {}
unsafe impl Sync for Cast {}

/// While this is there, nothing changes over there.
struct Still<'a>(&'a Cast);
impl Drop for Still<'_> {
    fn drop(&mut self) {
        // SAFETY: locked in `still`.
        unsafe { (self.0.lib.pw_thread_loop_unlock)(self.0.looper) };
    }
}

impl Cast {
    /// `fd` and `node` are what the desktop gave away. Waits for the first picture.
    pub fn new(fd: OwnedFd, node: u32) -> Result<Self> {
        let lib = lib()?;
        // SAFETY: as its headers say. Whatever was made is taken down again by `drop`.
        unsafe {
            let looper = (lib.pw_thread_loop_new)(c"screen".as_ptr(), ptr::null());
            if looper.is_null() {
                bail!("PipeWire does not start");
            }
            let shared = Arc::new(Shared { lib, stream: Mutex::new(ptr::null_mut()), state: Mutex::default(), told: Condvar::new() });
            let null = ptr::null_mut();
            let mut me = Self {
                lib, looper, context: null, core: null, stream: null, shared, _hook: Box::new(Hook([0; 6])), copy: vec![],
                size: (0, 0), chip: None, known: HashMap::new(),
            };
            me.context = (lib.pw_context_new)((lib.pw_thread_loop_get_loop)(looper), null, 0);
            if me.context.is_null() || (lib.pw_thread_loop_start)(looper) != 0 {
                bail!("PipeWire does not start");
            }
            let still = me.still();
            // It closes it, also if that does not work.
            let core = (lib.pw_context_connect_fd)(me.context, fd.into_raw_fd(), null, 0);
            drop(still);
            me.core = core;
            if core.is_null() {
                bail!("PipeWire does not answer");
            }
            let still = me.still();
            let what = (lib.pw_properties_new_string)(c"media.type=Video media.category=Capture media.role=Screen".as_ptr());
            let stream = (lib.pw_stream_new)(core, c"Wunoo".as_ptr(), what);
            if stream.is_null() {
                bail!("PipeWire has no pictures");
            }
            *me.shared.stream.lock() = stream;
            let hook: *const Hook = &*me._hook;
            (lib.pw_stream_add_listener)(stream, hook.cast_mut(), &EVENTS, Arc::as_ptr(&me.shared).cast_mut().cast());
            let all = [format(&STORED), format(&[])];
            let mut at: Vec<*const c_void> = all.iter().map(|p| p.as_ptr().cast()).collect();
            let r = (lib.pw_stream_connect)(stream, INPUT, node, AUTOCONNECT | MAP, at.as_mut_ptr(), at.len() as u32);
            drop(still);
            me.stream = stream;
            if r < 0 {
                bail!("PipeWire does not give away the screen ({r})");
            }
            me.until(Duration::from_secs(5), |s| s.agreed.is_some() && s.latest.is_some())?;
            Ok(me)
        }
    }

    /// The pointer, as it comes with the pictures.
    pub fn mouse(&self) -> There {
        There { shared: self.shared.clone(), n: 0, shapes: 0 }
    }

    fn still(&self) -> Still<'_> {
        // SAFETY: it can be locked as long as it exists.
        unsafe { (self.lib.pw_thread_loop_lock)(self.looper) };
        Still(self)
    }

    fn until(&self, wait: Duration, f: impl Fn(&State) -> bool) -> Result<()> {
        let end = Instant::now() + wait;
        let mut s = self.shared.state.lock();
        while !f(&s) {
            s.check()?;
            if self.shared.told.wait_until(&mut s, end).timed_out() && !f(&s) {
                bail!("no picture of the screen came");
            }
        }
        Ok(())
    }

    /// From now on they come through memory.
    fn through_memory(&mut self) -> Result<()> {
        self.known.clear();
        let mut at: [*const c_void; 1] = [ptr::null()];
        let memory = format(&[]);
        at[0] = memory.as_ptr().cast();
        {
            let _still = self.still();
            // Whatever it is, it is stored the other way.
            let old = self.shared.state.lock().latest.take();
            // SAFETY: the loop stands still.
            unsafe {
                if let Some(b) = old {
                    (self.lib.pw_stream_queue_buffer)(self.stream, b);
                }
                (self.lib.pw_stream_update_params)(self.stream, at.as_mut_ptr(), 1);
            }
        }
        self.until(Duration::from_secs(5), |s| s.agreed.is_some_and(|a| a.modifier.is_none()) && s.latest.is_some())
    }

    /// The latest picture, which stays as it is until the next one is taken, and those that are
    /// gone since.
    fn next(&mut self) -> Result<(Vec<usize>, Got)> {
        let mut copy = std::mem::take(&mut self.copy);
        let r = self.next_to(&mut copy);
        self.copy = copy;
        r
    }

    fn next_to(&self, copy: &mut Vec<u8>) -> Result<(Vec<usize>, Got)> {
        let _still = self.still();
        let mut s = self.shared.state.lock();
        s.check()?;
        let gone = std::mem::take(&mut s.gone);
        if s.agreed.is_none_or(|a| a.size != self.size) {
            return Ok((gone, Got::Other));
        }
        if let Some(b) = s.latest.take()
            && let Some(old) = s.held.replace(b)
        {
            // SAFETY: the loop stands still.
            unsafe { (self.lib.pw_stream_queue_buffer)(self.stream, old) };
        }
        let (Some(b), Some(a)) = (s.held, s.agreed) else {
            // It was looked at before, and there is no other one.
            if copy.is_empty() {
                bail!("no picture of the screen");
            }
            return Ok((gone, Got::Memory));
        };
        // SAFETY: it is there until it is given back.
        let all = unsafe { (*(*b).is).data() };
        let first = all.first().context("an empty picture")?;
        if first.kind == DMABUF {
            // SAFETY: as above, and after that it only asks for the size.
            let (planes, bytes) = unsafe {
                (all.iter().map(|d| ((*d.chunk).offset, (*d.chunk).stride as u32)).collect(), libc::lseek(first.fd as c_int, 0, libc::SEEK_END))
            };
            let c = Card { key: b as usize, fd: first.fd as c_int, bytes: bytes.max(0) as u32, modifier: a.modifier.unwrap_or(0), planes };
            return Ok((gone, Got::Card(c)));
        }
        // SAFETY: as above.
        let c = unsafe { *first.chunk };
        let ((w, h), line) = ((a.size.0 as usize * 4, a.size.1 as usize), c.stride.max(0) as usize);
        if first.at.is_null() || line < w || c.offset as usize + line * (h - 1) + w > first.most as usize {
            bail!("a picture in an unknown form");
        }
        copy.clear();
        copy.reserve(w * h);
        for y in 0..h {
            // SAFETY: inside of what it says it has.
            copy.extend_from_slice(unsafe { std::slice::from_raw_parts(first.at.add(c.offset as usize + y * line), w) });
        }
        if matches!(a.pixels, RGBX | RGBA) {
            copy.chunks_exact_mut(4).for_each(|d| d.swap(0, 2));
        }
        // It can be drawn on again.
        s.held = None;
        // SAFETY: the loop stands still.
        unsafe { (self.lib.pw_stream_queue_buffer)(self.stream, b) };
        Ok((gone, Got::Memory))
    }
}

impl State {
    fn check(&self) -> Result<()> {
        match &self.failed {
            Some(why) => bail!("the desktop does not show the screen any more: {why}"),
            None => Ok(()),
        }
    }
}

impl Source for Cast {
    fn area(&self) -> Area {
        let (w, h) = self.shared.state.lock().agreed.map_or((0, 0), |a| a.size);
        (0, 0, w as u16, h as u16)
    }

    /// It goes on with another size by itself.
    fn anew(self) -> Result<Self> {
        Ok(self)
    }

    fn work_for(&mut self, chip: Option<&Arc<Chip>>, size: (u32, u32)) -> Result<()> {
        self.known.clear();
        self.copy.clear();
        (self.chip, self.size) = (chip.cloned(), size);
        let in_card = self.shared.state.lock().agreed.is_some_and(|a| a.modifier.is_some());
        if chip.is_none() && in_card {
            self.through_memory()?;
        }
        Ok(())
    }

    fn changed(&mut self, wait: Duration) -> Result<News> {
        let end = Instant::now() + wait;
        let mut s = self.shared.state.lock();
        loop {
            s.check()?;
            if s.agreed.is_none_or(|a| a.size != self.size) {
                return Ok(News::Resized);
            }
            if s.latest.is_some() {
                return Ok(News::Drawn);
            }
            // The pointer may have been what woke it.
            if self.shared.told.wait_until(&mut s, end).timed_out() {
                return Ok(if s.latest.is_some() { News::Drawn } else { News::Nothing });
            }
        }
    }

    fn take(&mut self) -> Result<Option<Taken<'_>>> {
        loop {
            let (gone, got) = self.next()?;
            for k in gone {
                self.known.remove(&k);
            }
            let card = match got {
                Got::Card(c) => c,
                Got::Memory => return Ok(Some(Taken::Memory(&self.copy))),
                Got::Other => return Ok(None),
            };
            if !self.known.contains_key(&card.key) {
                let chip = self.chip.as_ref().context("nobody to take pictures for")?;
                match chip.shared(self.size, card.fd, card.bytes, card.modifier, &card.planes) {
                    Ok(s) => drop(self.known.insert(card.key, s)),
                    Err(e) => {
                        tracing::info!("pictures of the screen take the long way: {e:#}");
                        self.through_memory()?;
                        continue;
                    }
                }
            }
            return Ok(Some(Taken::Card(&self.known[&card.key])));
        }
    }
}

/// The pointer, as it comes with the pictures.
pub struct There {
    shared: Arc<Shared>,
    n: u64,
    shapes: u64,
}

impl Mouse for There {
    fn shape(&mut self) -> Result<Option<Shape>> {
        let s = self.shared.state.lock();
        if std::mem::replace(&mut self.shapes, s.pointer.shapes) == s.pointer.shapes {
            return Ok(None);
        }
        Ok(s.pointer.shape.clone())
    }

    fn at(&mut self) -> Result<Option<(f32, f32)>> {
        let s = self.shared.state.lock();
        s.check()?;
        self.n = s.pointer.n;
        let (Some(a), Some((x, y))) = (s.agreed, s.pointer.at) else { return Ok(None) };
        Ok(Some((x as f32 / a.size.0 as f32, y as f32 / a.size.1 as f32)).filter(pointer::is_on))
    }

    fn wait(&mut self, at_most: Duration) -> Result<()> {
        let mut s = self.shared.state.lock();
        if s.pointer.n == self.n && !at_most.is_zero() {
            self.shared.told.wait_for(&mut s, at_most);
        }
        Ok(())
    }
}

impl Drop for Cast {
    fn drop(&mut self) {
        let l = self.lib;
        // SAFETY: in this order, each once. The loop does nothing any more.
        unsafe {
            (l.pw_thread_loop_stop)(self.looper);
            let stream = *self.shared.stream.lock();
            if !stream.is_null() {
                (l.pw_stream_destroy)(stream);
            }
            if !self.core.is_null() {
                (l.pw_core_disconnect)(self.core);
            }
            if !self.context.is_null() {
                (l.pw_context_destroy)(self.context);
            }
            (l.pw_thread_loop_destroy)(self.looper);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_and_understands_formats() {
        let p = Pod::new(0x40003, FORMAT)
            .with(MEDIA, 0, &one(ID, &[VIDEO]))
            .with(PIXELS, 0, &one(ID, &[BGRX]))
            .with(MODIFIER, MANDATORY, &choice(0, LONG, &[&long(0x0100_0000_0000_0002)]))
            .with(SIZE, 0, &one(RECTANGLE, &[2560, 1440]))
            .done();
        let a = unsafe { agreed(p.as_ptr().cast()) }.unwrap();
        assert_eq!(a, Agreed { size: (2560, 1440), pixels: BGRX, modifier: Some(0x0100_0000_0000_0002) });
        // The size, and then that it is an object of this kind.
        let f = format(&[1, 2]);
        assert_eq!((f[0] as u32 as usize + 8, (f[0] >> 32) as u32, f[1] as u32), (f.len() * 8, OBJECT, 0x40003));
    }
}
