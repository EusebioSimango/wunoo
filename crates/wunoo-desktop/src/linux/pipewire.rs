//! PipeWire, through which programs hand sound and pictures to each other.

use std::{
    env,
    ffi::{CStr, CString, c_char, c_int, c_void},
    os::fd::{IntoRawFd, OwnedFd},
    ptr,
    sync::OnceLock,
};

use anyhow::{Context, Result, bail};
use wunoo_core::say;

use super::load::functions;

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
        pw_context_connect(*mut c_void, *mut c_void, usize) -> *mut c_void;
        pw_context_connect_fd(*mut c_void, c_int, *mut c_void, usize) -> *mut c_void;
        pw_context_destroy(*mut c_void) -> ();
        pw_core_disconnect(*mut c_void) -> c_int;
        pw_proxy_destroy(*mut c_void) -> ();
        pw_properties_new_string(*const c_char) -> *mut c_void;
        pw_stream_new(*mut c_void, *const c_char, *mut c_void) -> *mut c_void;
        pw_stream_add_listener(*mut c_void, *mut Hook, *const Events, *mut c_void) -> ();
        pw_stream_connect(*mut c_void, c_int, u32, c_int, *mut *const c_void, u32) -> c_int;
        pw_stream_get_node_id(*mut c_void) -> u32;
        pw_stream_update_params(*mut c_void, *mut *const c_void, u32) -> c_int;
        pw_stream_set_active(*mut c_void, bool) -> c_int;
        pw_stream_dequeue_buffer(*mut c_void) -> *mut Buffer;
        pw_stream_queue_buffer(*mut c_void, *mut Buffer) -> c_int;
        pw_stream_destroy(*mut c_void) -> ();
    }
}

fn lib() -> Result<&'static Lib> {
    static LIB: OnceLock<Option<Lib>> = OnceLock::new();
    LIB.get_or_init(|| {
        let l = Lib::load().inspect_err(|e| tracing::warn!("no PipeWire: {e:#}")).ok()?;
        // SAFETY: it may be told nothing.
        unsafe { (l.pw_init)(ptr::null_mut(), ptr::null_mut()) };
        Some(l)
    })
    .as_ref()
    .with_context(|| say!("This computer lacks PipeWire"))
}

/// In a list of theirs. Its place in memory has to stay the same.
#[repr(C)]
#[derive(Default)]
pub struct Hook([usize; 6]);

#[repr(C)]
pub struct Buffer {
    pub is: *const Parts,
    ours: *mut c_void,
    /// How much there is in it, as whoever fills it says.
    pub size: u64,
    /// How much is wanted; 0 if that is not known.
    pub wanted: u64,
    time: u64,
}

#[repr(C)]
pub struct Parts {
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
pub struct Data {
    pub kind: u32,
    flags: u32,
    pub fd: i64,
    offset: u32,
    pub most: u32,
    pub at: *mut u8,
    pub chunk: *mut Chunk,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Chunk {
    pub offset: u32,
    pub size: u32,
    pub stride: i32,
    pub flags: i32,
}

impl Parts {
    /// SAFETY: it comes from them and was not given back yet.
    pub unsafe fn data(&self) -> &[Data] {
        if self.data.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(self.data, self.datas as usize) } }
    }

    /// SAFETY: the same.
    pub unsafe fn meta(&self, kind: u32) -> Option<&[u8]> {
        if self.meta.is_null() {
            return None;
        }
        let all = unsafe { std::slice::from_raw_parts(self.meta, self.metas as usize) };
        let m = all.iter().find(|m| m.kind == kind && !m.at.is_null())?;
        Some(unsafe { std::slice::from_raw_parts(m.at, m.size as usize) })
    }
}

/// What a stream tells. All of it comes from the thread of its [`Line`].
#[repr(C)]
pub struct Events {
    version: u32,
    destroy: usize,
    state: extern "C" fn(*mut c_void, c_int, c_int, *const c_char),
    control: usize,
    io: usize,
    param: Option<extern "C" fn(*mut c_void, u32, *const c_void)>,
    add: usize,
    remove: Option<extern "C" fn(*mut c_void, *mut Buffer)>,
    process: extern "C" fn(*mut c_void),
    rest: [usize; 3],
}

impl Events {
    pub const fn new(
        state: extern "C" fn(*mut c_void, c_int, c_int, *const c_char),
        param: Option<extern "C" fn(*mut c_void, u32, *const c_void)>,
        remove: Option<extern "C" fn(*mut c_void, *mut Buffer)>,
        process: extern "C" fn(*mut c_void),
    ) -> Self {
        Self { version: 2, destroy: 0, state, control: 0, io: 0, param, add: 0, remove, process, rest: [0; 3] }
    }
}

// The numbers are those of its headers.
pub const ID: u32 = 3;
pub const INT: u32 = 4;
pub const LONG: u32 = 5;
pub const RECTANGLE: u32 = 10;
pub const FRACTION: u32 = 11;
pub const ARRAY: u32 = 13;
const OBJECT: u32 = 15;
pub const CHOICE: u32 = 19;
pub const RANGE: u32 = 1;
pub const ONE_OF: u32 = 3;
pub const FLAGS: u32 = 4;

/// What a format is about.
pub const A_FORMAT: u32 = 0x40003;
/// Those that would do, and the one that was agreed on.
pub const FORMATS: u32 = 3;
pub const FORMAT: u32 = 4;
pub const MEDIA: u32 = 1;
pub const SUBTYPE: u32 = 2;
pub const RAW: u32 = 1;

pub const AUTOCONNECT: c_int = 1;
pub const MAP: c_int = 1 << 2;
pub const INPUT: c_int = 0;
pub const OUTPUT: c_int = 1;
pub const FAILED: c_int = -1;
pub const STOPPED: c_int = 0;
/// Whichever fits.
pub const ANY: u32 = u32::MAX;

/// What is said to PipeWire, in its own form.
pub struct Pod(Vec<u8>);

impl Pod {
    pub fn new(kind: u32, id: u32) -> Self {
        let mut me = Self(vec![]);
        me.put(&[0, OBJECT, kind, id]);
        me
    }

    fn put(&mut self, all: &[u32]) {
        self.0.extend(all.iter().flat_map(|v| v.to_ne_bytes()));
    }

    pub fn with(mut self, key: u32, flags: u32, value: &[u32]) -> Self {
        self.put(&[key, flags]);
        self.put(value);
        self.0.resize(self.0.len().next_multiple_of(8), 0);
        self
    }

    pub fn done(mut self) -> Vec<u64> {
        let size = self.0.len() as u32 - 8;
        self.0[..4].copy_from_slice(&size.to_ne_bytes());
        // Its place in memory has to be one for the longest numbers.
        self.0.chunks_exact(8).map(|c| u64::from_ne_bytes(c.try_into().unwrap())).collect()
    }
}

pub fn one(kind: u32, v: &[u32]) -> Vec<u32> {
    [&[v.len() as u32 * 4, kind], v].concat()
}

/// The first of `all` is the one that would be best.
pub fn choice(way: u32, kind: u32, all: &[&[u32]]) -> Vec<u32> {
    let each = all[0].len() as u32 * 4;
    let mut v = vec![16 + each * all.len() as u32, CHOICE, way, 0, each, kind];
    all.iter().for_each(|a| v.extend_from_slice(a));
    v
}

pub fn list(kind: u32, all: &[u32]) -> Vec<u32> {
    [&[8 + all.len() as u32 * 4, ARRAY, 4, kind], all].concat()
}

/// A line to it, with a thread of its own on which it tells its news.
pub struct Line {
    pub lib: &'static Lib,
    looper: *mut c_void,
    context: *mut c_void,
    pub core: *mut c_void,
}
// SAFETY: they belong to no thread. What is told on theirs is up to whoever listens.
unsafe impl Send for Line {}
unsafe impl Sync for Line {}

/// While this is there, nothing changes over there.
pub struct Still<'a>(&'a Line);

impl Drop for Still<'_> {
    fn drop(&mut self) {
        // SAFETY: locked in `still`.
        unsafe { (self.0.lib.pw_thread_loop_unlock)(self.0.looper) };
    }
}

/// A second instance for development, without a sound system of its own. The programs of the user
/// must not find it, nor hear anything else for it.
pub fn only_tried() -> bool {
    env::var_os("WUNOO_HOME").is_some() && env::var_os("PIPEWIRE_RUNTIME_DIR").is_none()
}

impl Line {
    /// To the one with this file, which it closes in any case, or else to the one of this session.
    /// `name` is what its thread is called.
    pub fn new(name: &CStr, fd: Option<OwnedFd>) -> Result<Self> {
        if fd.is_none() && only_tried() {
            bail!("this is only a second instance, without a sound system of its own");
        }
        let lib = lib()?;
        // SAFETY: as its headers say. Whatever was made is taken down again by `drop`.
        unsafe {
            let looper = (lib.pw_thread_loop_new)(name.as_ptr(), ptr::null());
            if looper.is_null() {
                bail!(say!("PipeWire does not start"));
            }
            let null = ptr::null_mut();
            let mut me = Self { lib, looper, context: null, core: null };
            me.context = (lib.pw_context_new)((lib.pw_thread_loop_get_loop)(looper), null, 0);
            if me.context.is_null() || (lib.pw_thread_loop_start)(looper) != 0 {
                bail!(say!("PipeWire does not start"));
            }
            let still = me.still();
            let core = match fd {
                Some(fd) => (lib.pw_context_connect_fd)(me.context, fd.into_raw_fd(), null, 0),
                None => (lib.pw_context_connect)(me.context, null, 0),
            };
            drop(still);
            me.core = core;
            if core.is_null() {
                bail!(say!("PipeWire does not answer"));
            }
            Ok(me)
        }
    }

    pub fn still(&self) -> Still<'_> {
        // SAFETY: it can be locked as long as it exists.
        unsafe { (self.lib.pw_thread_loop_lock)(self.looper) };
        Still(self)
    }

    /// Nothing is told any more, for good.
    pub fn stop(&self) {
        // SAFETY: also if it was stopped before.
        unsafe { (self.lib.pw_thread_loop_stop)(self.looper) };
    }

    /// A stream that belongs to it. `about` is `key=value`, separated by spaces, and values with
    /// spaces in them go through [`quoted`]. To be called while it is still.
    pub fn stream(&self, name: &str, about: &str) -> Result<*mut c_void> {
        let (name, about) = (CString::new(name.replace('\0', ""))?, CString::new(about.replace('\0', ""))?);
        // SAFETY: both are copied, and the properties belong to the stream.
        let s = unsafe { (self.lib.pw_stream_new)(self.core, name.as_ptr(), (self.lib.pw_properties_new_string)(about.as_ptr())) };
        if s.is_null() {
            bail!(say!("PipeWire opens no stream"));
        }
        Ok(s)
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        let l = self.lib;
        self.stop();
        // SAFETY: in this order, each once. The loop does nothing any more.
        unsafe {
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

/// A text as the value of a property.
pub fn quoted(text: &str) -> String {
    let safe: String = text.chars().filter(|c| !c.is_control()).flat_map(|c| if matches!(c, '"' | '\\') { vec!['\\', c] } else { vec![c] }).collect();
    format!("\"{safe}\"")
}

/// What everything begins with that can be asked for something.
#[repr(C)]
struct Object {
    kind: *const c_char,
    version: u32,
    methods: *const c_void,
    data: *mut c_void,
}

/// Properties.
#[repr(C)]
pub struct Dict {
    flags: u32,
    items: u32,
    item: *const [*const c_char; 2],
}

impl Dict {
    /// SAFETY: as long as they are there. They come with news, and only for as long.
    pub unsafe fn get(&self, key: &CStr) -> Option<&str> {
        if self.item.is_null() {
            return None;
        }
        let all = unsafe { std::slice::from_raw_parts(self.item, self.items as usize) };
        let [_, v] = all.iter().find(|[k, v]| !k.is_null() && !v.is_null() && unsafe { CStr::from_ptr(*k) } == key)?;
        unsafe { CStr::from_ptr(*v) }.to_str().ok()
    }
}

/// Everything that is there, as it comes and goes.
#[repr(C)]
pub struct Comes {
    version: u32,
    come: extern "C" fn(*mut c_void, u32, u32, *const c_char, u32, *const Dict),
    gone: extern "C" fn(*mut c_void, u32),
}

impl Comes {
    pub const fn new(come: extern "C" fn(*mut c_void, u32, u32, *const c_char, u32, *const Dict), gone: extern "C" fn(*mut c_void, u32)) -> Self {
        Self { version: 0, come, gone }
    }
}

/// What goes wrong with the line itself, or with something that was asked for.
#[repr(C)]
pub struct Ends {
    version: u32,
    before: [usize; 3],
    error: extern "C" fn(*mut c_void, u32, c_int, c_int, *const c_char),
    after: [usize; 4],
}

impl Ends {
    pub const fn new(error: extern "C" fn(*mut c_void, u32, c_int, c_int, *const c_char)) -> Self {
        Self { version: 0, before: [0; 3], error, after: [0; 4] }
    }
}

/// How a node does.
#[repr(C)]
pub struct NodeInfo {
    id: u32,
    most: [u32; 2],
    changed: u64,
    ports: [u32; 2],
    pub state: c_int,
    error: *const c_char,
    /// Only if they have changed.
    pub props: *const Dict,
}

/// Something goes through it.
pub const RUNNING: c_int = 3;

#[repr(C)]
pub struct Tells {
    version: u32,
    info: extern "C" fn(*mut c_void, *const NodeInfo),
    param: usize,
}

impl Tells {
    pub const fn new(info: extern "C" fn(*mut c_void, *const NodeInfo)) -> Self {
        Self { version: 0, info, param: 0 }
    }
}

/// The version of all these that is spoken here.
const VERSION: u32 = 3;
pub const LINK: &CStr = c"PipeWire:Interface:Link";
const NODE: &CStr = c"PipeWire:Interface:Node";

/// What can be asked of `o`, and what to say first.
///
/// SAFETY: it is one of these.
unsafe fn ask<'a, T>(o: *mut c_void) -> (&'a T, *mut c_void) {
    let o = unsafe { &*o.cast::<Object>() };
    (unsafe { &*o.methods.cast::<T>() }, o.data)
}

#[repr(C)]
struct AskCore {
    version: u32,
    listen: unsafe extern "C" fn(*mut c_void, *mut Hook, *const Ends, *mut c_void) -> c_int,
    others: [usize; 4],
    registry: unsafe extern "C" fn(*mut c_void, u32, usize) -> *mut c_void,
}

#[repr(C)]
struct AskRegistry {
    version: u32,
    listen: unsafe extern "C" fn(*mut c_void, *mut Hook, *const Comes, *mut c_void) -> c_int,
    bind: unsafe extern "C" fn(*mut c_void, u32, *const c_char, u32, usize) -> *mut c_void,
}

#[repr(C)]
struct AskNode {
    version: u32,
    listen: unsafe extern "C" fn(*mut c_void, *mut Hook, *const Tells, *mut c_void) -> c_int,
}

/// Tells `events` with `data` when the line ends.
///
/// SAFETY: as for [`listen`].
pub unsafe fn mind(core: *mut c_void, hook: *mut Hook, events: &'static Ends, data: *mut c_void) {
    unsafe {
        let (c, d) = ask::<AskCore>(core);
        (c.listen)(d, hook, events, data);
    }
}

/// Tells `events` with `data` of everything that is there and that comes later. What it returns
/// is to be destroyed in the end.
///
/// SAFETY: `core` is one, `hook` and `data` stay where they are until then, and the line is still.
pub unsafe fn listen(core: *mut c_void, hook: *mut Hook, events: &'static Comes, data: *mut c_void) -> *mut c_void {
    unsafe {
        let (c, d) = ask::<AskCore>(core);
        let all = (c.registry)(d, VERSION, 0);
        if !all.is_null() {
            let (r, d) = ask::<AskRegistry>(all);
            (r.listen)(d, hook, events, data);
        }
        all
    }
}

/// Tells how the node with this number does. The same applies.
///
/// SAFETY: as above, with `all` from [`listen`].
pub unsafe fn watch(all: *mut c_void, node: u32, hook: *mut Hook, events: &'static Tells, data: *mut c_void) -> *mut c_void {
    unsafe {
        let (r, d) = ask::<AskRegistry>(all);
        let n = (r.bind)(d, node, NODE.as_ptr(), VERSION, 0);
        if !n.is_null() {
            let (m, d) = ask::<AskNode>(n);
            (m.listen)(d, hook, events, data);
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_to_it_has_its_form() {
        let p = Pod::new(A_FORMAT, FORMATS).with(MEDIA, 0, &one(ID, &[1])).with(5, 0, &list(ID, &[2])).done();
        // The size, and then that it is an object of this kind.
        assert_eq!((p[0] as u32 as usize + 8, (p[0] >> 32) as u32, p[1] as u32), (p.len() * 8, OBJECT, A_FORMAT));
        let all: Vec<u32> = p.iter().flat_map(|v| [*v as u32, (*v >> 32) as u32]).collect();
        assert_eq!(all[4..], [MEDIA, 0, 4, ID, 1, 0, 5, 0, 12, ARRAY, 4, ID, 2, 0]);
    }

    #[test]
    fn names_stay_inside_their_quotes() {
        assert_eq!(quoted("Mike's \"big\" one\\\n"), "\"Mike's \\\"big\\\" one\\\\\"");
    }
}
