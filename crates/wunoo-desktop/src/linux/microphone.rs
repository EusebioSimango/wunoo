//! The microphones of other devices, as the programs of this computer find them: one for each, in
//! every list of microphones. Nobody has to allow that here, as whoever holds the other device is
//! asked before anything is heard.

use std::{
    collections::HashMap,
    ffi::{CStr, c_char, c_int, c_void},
    fs, ptr,
    sync::{Arc, atomic::{AtomicBool, AtomicPtr, Ordering::Relaxed}},
};

use anyhow::{Result, bail};
use parking_lot::Mutex;
use wunoo_core::Ear;

use super::{pipewire::*, programs};

const AUDIO: u32 = 1;
const SAMPLES: u32 = 0x10001;
const HZ: u32 = 0x10003;
const CHANNELS: u32 = 0x10004;
const PLACES: u32 = 0x10005;
const LITTLE_ENDIAN_16: u32 = 0x103;
const MIDDLE: u32 = 2;

/// So many samples are fetched at once, about a hundredth of a second. Many at once would come
/// as if they had been late.
const AT_ONCE: usize = 512;
/// How the names of all of them begin that programs remember them by.
const OWN: &str = "wunoo.microphone.";

pub enum News {
    /// This program records, or none any more.
    Wanted(Option<String>),
    /// The sound system has ended.
    Gone,
}

/// The microphone of another device. Programs find it for as long as this is there.
pub struct Microphone {
    line: Line,
    /// Everything that is there, see [`listen`].
    all: *mut c_void,
    shared: Box<Shared>,
    _hooks: Box<[Hook; 2]>,
}
// SAFETY: whatever it shares with the thread of the line is only used while that stands still, or
// has a lock.
unsafe impl Send for Microphone {}
unsafe impl Sync for Microphone {}

struct Shared {
    lib: &'static Lib,
    stream: AtomicPtr<c_void>,
    all: AtomicPtr<c_void>,
    sound: Mutex<Sound>,
    users: Mutex<Users>,
    news: Box<dyn Fn(News) + Send + Sync>,
    over: AtomicBool,
}

/// What programs hear.
#[derive(Default)]
struct Sound {
    ear: Option<Arc<Ear>>,
    /// Heard, but not taken yet.
    rest: Vec<u8>,
}

/// Who is linked with it.
#[derive(Default)]
struct Users {
    /// All links, from one to the other.
    links: HashMap<u32, (u32, u32)>,
    /// Those that lead to this microphone.
    known: HashMap<u32, User>,
    /// The one that others were told of.
    told: Option<u32>,
}

struct User {
    /// Tells how it does.
    proxy: *mut c_void,
    /// Both stay where they are for as long as that is there.
    _hook: Box<Hook>,
    _place: Box<Place>,
    name: String,
    /// It only shows how loud it is.
    looks: bool,
    records: bool,
}
// SAFETY: it is only followed on the thread of the line, or while that stands still.
unsafe impl Send for User {}

/// Which one the news are about.
struct Place(*const Shared, u32);

static STREAM: Events = Events::new(on_state, None, None, on_process);
static COMES: Comes = Comes::new(on_come, on_gone);
static TELLS: Tells = Tells::new(on_node);

impl Microphone {
    /// `id` is what programs remember it by, and `name` what people see. `news` come from a
    /// thread that sound comes from, too.
    pub fn new(id: &str, name: &str, news: impl Fn(News) + Send + Sync + 'static) -> Result<Self> {
        // Its name lets it go ahead, see `hurry`.
        let line = Line::new(c"sound", None)?;
        let shared = Box::new(Shared {
            lib: line.lib, stream: Default::default(), all: Default::default(), sound: Default::default(),
            users: Default::default(), news: Box::new(news), over: false.into(),
        });
        let mut me = Self { line, all: ptr::null_mut(), shared, _hooks: Box::default() };
        let about = format!(
            "media.class=Audio/Source node.name={} node.description={} node.virtual=true node.latency={AT_ONCE}/{} \
             device.icon-name=audio-input-microphone priority.session=1",
            node(id),
            quoted(name),
            Ear::HZ,
        );
        let form = Pod::new(A_FORMAT, FORMATS)
            .with(MEDIA, 0, &one(ID, &[AUDIO]))
            .with(SUBTYPE, 0, &one(ID, &[RAW]))
            .with(SAMPLES, 0, &one(ID, &[LITTLE_ENDIAN_16]))
            .with(HZ, 0, &one(INT, &[Ear::HZ]))
            .with(CHANNELS, 0, &one(INT, &[1]))
            .with(PLACES, 0, &list(ID, &[MIDDLE]))
            .done();
        let mut at = [form.as_ptr().cast::<c_void>()];
        let data = (&raw const *me.shared).cast_mut().cast::<c_void>();
        let hooks = me._hooks.as_mut_ptr();
        let still = me.line.still();
        let stream = me.line.stream(name, &about)?;
        me.shared.stream.store(stream, Relaxed);
        // SAFETY: as its headers say. The hooks and what is shared stay until both are gone.
        let (r, all) = unsafe {
            (me.line.lib.pw_stream_add_listener)(stream, hooks, &STREAM, data);
            let r = (me.line.lib.pw_stream_connect)(stream, OUTPUT, ANY, AUTOCONNECT | MAP, at.as_mut_ptr(), 1);
            (r, listen(me.line.core, hooks.add(1), &COMES, data))
        };
        me.shared.all.store(all, Relaxed);
        drop(still);
        me.all = all;
        if r < 0 || all.is_null() {
            bail!("the sound system takes no microphone ({r})");
        }
        Ok(me)
    }

    /// Lets programs hear this from now on, or nothing.
    pub fn plays(&self, ear: Option<Arc<Ear>>) {
        *self.shared.sound.lock() = Sound { ear, rest: vec![] };
    }

    /// How that goes. For logs.
    pub fn about(&self) -> Option<String> {
        self.shared.sound.lock().ear.as_ref().map(|e| e.about())
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        self.shared.over.store(true, Relaxed);
        self.line.stop();
        let known = std::mem::take(&mut self.shared.users.lock().known);
        // SAFETY: each once, and nothing is told any more. The line goes after them.
        unsafe {
            for u in known.values() {
                (self.line.lib.pw_proxy_destroy)(u.proxy);
            }
            if !self.all.is_null() {
                (self.line.lib.pw_proxy_destroy)(self.all);
            }
            let stream = self.shared.stream.load(Relaxed);
            if !stream.is_null() {
                (self.line.lib.pw_stream_destroy)(stream);
            }
        }
    }
}

impl Sound {
    fn fill(&mut self, to: &mut [u8]) {
        let Some(ear) = &self.ear else { return to.fill(0) };
        while self.rest.len() < to.len() {
            // It is the same on both sides.
            self.rest.extend(ear.next().chunks_exact(4).flat_map(|s| [s[0], s[1]]));
        }
        to.copy_from_slice(&self.rest[..to.len()]);
        self.rest.drain(..to.len());
    }
}

impl Shared {
    /// Asks about those who are linked with it now, and about nobody else.
    fn look(&self) {
        let (stream, all) = (self.stream.load(Relaxed), self.all.load(Relaxed));
        if stream.is_null() || all.is_null() {
            return;
        }
        // SAFETY: on the thread of the line, like everything else here.
        let own = unsafe { (self.lib.pw_stream_get_node_id)(stream) };
        let mut u = self.users.lock();
        let now: Vec<u32> = u.links.values().filter(|l| l.0 == own).map(|l| l.1).collect();
        u.known.retain(|id, user| {
            let stays = now.contains(id);
            if !stays {
                // SAFETY: as above. What it listened with goes after it.
                unsafe { (self.lib.pw_proxy_destroy)(user.proxy) };
            }
            stays
        });
        for id in now {
            if u.known.contains_key(&id) {
                continue;
            }
            let (mut hook, mut place) = (Box::<Hook>::default(), Box::new(Place(self, id)));
            // SAFETY: as above, and both stay where they are.
            let proxy = unsafe { watch(all, id, &mut *hook, &TELLS, (&raw mut *place).cast()) };
            if !proxy.is_null() {
                u.known.insert(id, User { proxy, _hook: hook, _place: place, name: String::new(), looks: false, records: false });
            }
        }
        drop(u);
        self.tell();
    }

    /// Tells others if another program records than before, or none.
    fn tell(&self) {
        let mut u = self.users.lock();
        let real = |u: &Users, id: &u32| u.known.get(id).is_some_and(|w| w.records && !w.looks);
        // Of several, it is the one that began.
        let now = u.told.filter(|id| real(&u, id)).or_else(|| u.known.keys().filter(|id| real(&u, id)).min().copied());
        if now == u.told {
            return;
        }
        u.told = now;
        let name = now.map(|id| u.known[&id].name.clone());
        drop(u);
        (self.news)(News::Wanted(name));
    }
}

/// SAFETY: `d` is what was given with the listener, which lives longer than the stream.
unsafe fn shared<'a>(d: *mut c_void) -> &'a Shared {
    unsafe { &*d.cast::<Shared>() }
}

extern "C" fn on_state(d: *mut c_void, _: c_int, now: c_int, why: *const c_char) {
    let me = unsafe { shared(d) };
    if (now == FAILED || now == STOPPED) && !me.over.swap(true, Relaxed) {
        let why = if why.is_null() { "it has ended".into() } else { unsafe { CStr::from_ptr(why) }.to_string_lossy() };
        tracing::debug!("no microphone for the programs here: {why}");
        (me.news)(News::Gone);
    }
}

extern "C" fn on_process(d: *mut c_void) {
    let me = unsafe { shared(d) };
    let stream = me.stream.load(Relaxed);
    // SAFETY: what it gives is there until it is given back. One each time, as more are not
    // needed yet.
    unsafe {
        let b = (me.lib.pw_stream_dequeue_buffer)(stream);
        if b.is_null() {
            return;
        }
        if let Some(d) = (*(*b).is).data().first().filter(|d| !d.at.is_null()) {
            let wanted = if (*b).wanted == 0 { AT_ONCE } else { (*b).wanted as usize };
            let n = wanted.min(d.most as usize / 2);
            me.sound.lock().fill(std::slice::from_raw_parts_mut(d.at, n * 2));
            *d.chunk = Chunk { offset: 0, size: n as u32 * 2, stride: 2, flags: 0 };
            (*b).size = n as u64;
        }
        (me.lib.pw_stream_queue_buffer)(stream, b);
    }
}

extern "C" fn on_come(d: *mut c_void, id: u32, _: u32, kind: *const c_char, _: u32, props: *const Dict) {
    // SAFETY: all of it is there as long as this runs.
    let (me, kind, props) = unsafe { (shared(d), CStr::from_ptr(kind), props.as_ref()) };
    let Some(p) = props.filter(|_| kind == LINK) else { return };
    let end = |key| unsafe { p.get(key) }.and_then(|v| v.parse().ok());
    if let (Some(from), Some(to)) = (end(c"link.output.node"), end(c"link.input.node")) {
        me.users.lock().links.insert(id, (from, to));
        me.look();
    }
}

extern "C" fn on_gone(d: *mut c_void, id: u32) {
    let me = unsafe { shared(d) };
    if me.users.lock().links.remove(&id).is_some() {
        me.look();
    }
}

extern "C" fn on_node(d: *mut c_void, info: *const NodeInfo) {
    // SAFETY: all of it is there as long as this runs.
    let (Place(me, id), info) = unsafe { (&*d.cast::<Place>(), &*info) };
    let me = unsafe { &**me };
    {
        let mut u = me.users.lock();
        let Some(user) = u.known.get_mut(id) else { return };
        user.records = info.state == RUNNING;
        // SAFETY: the same.
        if let Some(p) = unsafe { info.props.as_ref() } {
            let get = |key| unsafe { p.get(key) }.unwrap_or_default();
            user.looks = get(c"stream.monitor") == "true";
            if user.name.is_empty() && !user.looks {
                user.name = name(get(c"application.name"), get(c"application.process.binary"), get(c"application.process.id"));
            }
        }
    }
    me.tell();
}

/// The program by the name that people know, from what it says of itself.
fn name(says: &str, file: &str, number: &str) -> String {
    let says = says.trim().trim_end_matches(" input");
    // Many programs are made of the same parts, and those say what they are, and not where.
    let part = says.is_empty() || says == "Chromium" || says == file || ["VoiceEngine", "ALSA plug-in"].iter().any(|p| says.contains(p));
    if part && !file.is_empty() {
        // In a box of its own, a program has another number than out here.
        let exe = fs::read_link(format!("/proc/{number}/exe")).ok().filter(|e| e.file_name().is_some_and(|n| n == file));
        return programs::called(&exe.unwrap_or(file.into()));
    }
    says.into()
}

/// Whether this is one of ours, from what the sound system says about it.
pub fn is_ours(about: &str) -> bool {
    about.contains(&format!("\"{OWN}"))
}

/// What the sound system knows the one with this `id` by.
pub fn node(id: &str) -> String {
    format!("{OWN}{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_have_the_names_that_people_know() {
        assert_eq!(name("Google Chrome input", "chrome", "1"), "Google Chrome");
        assert_eq!(name("Firefox", "firefox", "1"), "Firefox");
        assert_eq!(name("WEBRTC VoiceEngine", "Unheardof", "1"), "Unheardof");
        assert_eq!(name("Chromium input", "unheardof", "x"), "Unheardof");
        assert_eq!(name("ALSA plug-in [unheardof]", "unheardof", ""), "Unheardof");
        assert_eq!(name("", "", ""), "");
    }

    #[test]
    fn it_knows_its_own() {
        assert!(is_ours("  * node.name = \"wunoo.microphone.abc\"\n"));
        assert!(!is_ours("  * node.name = \"alsa_input.pci\"\n    node.description = \"Wunoo\"\n"));
    }
}
