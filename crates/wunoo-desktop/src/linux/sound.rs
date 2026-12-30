//! What is heard on this computer, for a device that sees its screen, and what is heard there.
//!
//! Every sound system understands the library of PulseAudio, also PipeWire.

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr,
    sync::{Arc, OnceLock, atomic::{AtomicBool, Ordering::Relaxed}},
    thread,
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use wunoo_core::{Ear, Voice, say};

use super::load::functions;
use crate::hush::{Hush, Says};

functions! {
    "libpulse-simple.so.0" {
        pa_simple_new(*const c_char, *const c_char, c_int, *const c_char, *const c_char, *const Spec, *const c_void, *const Sizes, *mut c_int) -> *mut c_void;
        pa_simple_free(*mut c_void) -> ();
        pa_simple_write(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
        pa_simple_read(*mut c_void, *mut c_void, usize, *mut c_int) -> c_int;
        pa_simple_get_latency(*mut c_void, *mut c_int) -> u64;
    }
    "libpulse.so.0" {
        pa_strerror(c_int) -> *const c_char;
    }
}

#[repr(C)]
pub struct Spec {
    format: c_int,
    rate: u32,
    channels: u8,
}

/// In bytes. As it likes for those that are [`ANY`].
#[repr(C)]
pub struct Sizes {
    max: u32,
    /// So much waits to be played.
    target: u32,
    before: u32,
    least: u32,
    /// So much is recorded before it is handed over.
    part: u32,
}

const ANY: u32 = u32::MAX;
const LITTLE_ENDIAN_16: c_int = 3;
const PLAY: c_int = 1;
const RECORD: c_int = 2;
/// Bytes in a millisecond.
const MS: u32 = Ear::HZ / 1000 * 4;
/// What the default loudspeaker plays, whichever that is.
const HEARD: &CStr = c"@DEFAULT_MONITOR@";

fn lib() -> Result<&'static Lib> {
    static LIB: OnceLock<Option<Lib>> = OnceLock::new();
    LIB.get_or_init(|| Lib::load().inspect_err(|e| tracing::warn!("no sound: {e:#}")).ok())
        .as_ref()
        .with_context(|| say!("This computer has no sound system that Wunoo knows"))
}

/// Sound that goes in or out.
struct Stream(*mut c_void, &'static Lib);

// Used by one thread at a time.
unsafe impl Send for Stream {}

impl Stream {
    fn open(way: c_int, device: Option<&CStr>, name: &str, sizes: Sizes) -> Result<Self> {
        let lib = lib()?;
        let spec = Spec { format: LITTLE_ENDIAN_16, rate: Ear::HZ, channels: 2 };
        let name = CString::new(name.replace('\0', ""))?;
        let mut e = 0;
        // SAFETY: all of it is there until it returns, and it keeps none of it.
        let s = unsafe {
            (lib.pa_simple_new)(ptr::null(), c"Wunoo".as_ptr(), way, device.map_or(ptr::null(), CStr::as_ptr), name.as_ptr(), &spec, ptr::null(), &sizes, &mut e)
        };
        if s.is_null() {
            bail!("the sound system says: {}", why(lib, e));
        }
        Ok(Self(s, lib))
    }

    /// Waits until there is room for it.
    fn write(&self, b: &[u8]) -> Result<()> {
        let mut e = 0;
        // SAFETY: as long as it is told.
        if unsafe { (self.1.pa_simple_write)(self.0, b.as_ptr().cast(), b.len(), &mut e) } < 0 {
            bail!("the sound system says: {}", why(self.1, e));
        }
        Ok(())
    }

    /// How long what is written now takes until it is heard, in microseconds.
    fn takes(&self) -> u32 {
        // SAFETY: it only asks. If it does not know, that is as good as nothing.
        unsafe { (self.1.pa_simple_get_latency)(self.0, ptr::null_mut()) }.min(5_000_000) as u32
    }

    /// Waits until there is so much.
    fn read(&self, b: &mut [u8]) -> Result<()> {
        let mut e = 0;
        // SAFETY: as long as it is told.
        if unsafe { (self.1.pa_simple_read)(self.0, b.as_mut_ptr().cast(), b.len(), &mut e) } < 0 {
            bail!("the sound system says: {}", why(self.1, e));
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: not used after this.
        unsafe { (self.1.pa_simple_free)(self.0) }
    }
}

fn why(lib: &Lib, e: c_int) -> String {
    // SAFETY: always one of its own texts.
    unsafe { CStr::from_ptr((lib.pa_strerror)(e)) }.to_string_lossy().into_owned()
}

/// Sound that comes or goes until this is dropped. Its thread is on its own then.
pub struct Going(Arc<AtomicBool>);

impl Going {
    /// `each` does a little of it, for as long as it says so. If it fails, `failed` hears why.
    fn start(
        open: impl FnOnce() -> Result<Stream> + Send + 'static,
        mut each: impl FnMut(&Stream) -> Result<bool> + Send + 'static,
        failed: impl FnOnce(String) + Send + 'static,
    ) -> Self {
        let on = Arc::new(AtomicBool::new(true));
        let going = on.clone();
        let run = move || {
            let r = open().and_then(|s| {
                while going.load(Relaxed) && each(&s)? {}
                Ok(())
            });
            if let Err(e) = r {
                tracing::warn!("no sound: {e:#}");
                if going.load(Relaxed) {
                    failed(format!("{e:#}"));
                }
            }
        };
        // Its name lets it go ahead, see `hurry`.
        if let Err(e) = thread::Builder::new().name("sound".into()).spawn(run) {
            tracing::warn!("no sound: {e}");
        }
        Self(on)
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        self.0.store(false, Relaxed);
    }
}

/// Plays what is heard on `device`.
pub fn hear(ear: Arc<Ear>, device: &str, failed: impl FnOnce(String) + Send + 'static) -> Going {
    let name = device.to_string();
    // It has to get its turn in time, also when this computer is busy.
    play(ear, name, Sizes { max: ANY, target: 50 * MS, before: 30 * MS, least: 10 * MS, part: ANY }, failed)
}

/// The same for what goes on for long, and need not be here at once. The whole sound system
/// works in larger pieces then, which even a busy computer has ready in time: half of what is left
/// of `target` without two times `least`.
pub fn hear_calmly(ear: Arc<Ear>, from: &str, failed: impl FnOnce(String) + Send + 'static) -> Going {
    play(ear, from.to_string(), Sizes { max: ANY, target: 100 * MS, before: 60 * MS, least: 20 * MS, part: ANY }, failed)
}

/// The same at the moment at which all others play it, see [`wunoo_core::Node::play_along`].
/// `on`: the loudspeaker, instead of the one that all programs use.
pub fn hear_on(ear: Arc<Ear>, from: &str, on: &str, failed: impl FnOnce(String) + Send + 'static) -> Going {
    along(ear, from.to_string(), CString::new(on.replace('\0', "")).ok(), failed)
}

/// The same on the usual one.
pub fn hear_along(ear: Arc<Ear>, from: &str, failed: impl FnOnce(String) + Send + 'static) -> Going {
    along(ear, from.to_string(), None, failed)
}

fn along(ear: Arc<Ear>, name: String, on: Option<CString>, failed: impl FnOnce(String) + Send + 'static) -> Going {
    // There is time enough, and it only has to go on evenly.
    let sizes = Sizes { max: ANY, target: 80 * MS, before: 20 * MS, least: 20 * MS, part: ANY };
    let mut parts = 0u32;
    Going::start(
        move || Stream::open(PLAY, on.as_deref(), &name, sizes),
        move |s| {
            s.write(&ear.next_in(s.takes()))?;
            parts += 1;
            if parts.is_multiple_of(500) {
                tracing::debug!("along: {}", ear.about());
            }
            Ok(true)
        },
        failed,
    )
}

fn play(ear: Arc<Ear>, name: String, sizes: Sizes, failed: impl FnOnce(String) + Send + 'static) -> Going {
    let mut parts = 0u32;
    Going::start(
        move || Stream::open(PLAY, None, &name, sizes),
        move |s| {
            s.write(&ear.next())?;
            parts += 1;
            if parts.is_multiple_of(500) {
                tracing::debug!("sound: {}", ear.about());
            }
            Ok(true)
        },
        failed,
    )
}

/// Lets others hear what this computer plays, which is then silent itself.
pub fn say(voice: Arc<dyn Says>, failed: impl FnOnce(String) + Send + 'static) -> Said {
    record(voice, Some(HEARD), "What this computer plays", failed)
}

/// The same with what the microphone hears. The computer goes on playing.
pub fn lend(voice: Arc<Voice>, failed: impl FnOnce(String) + Send + 'static) -> Said {
    record(voice, None, "What the microphone hears", failed)
}

/// `from`: the usual microphone if there is none.
fn record(voice: Arc<dyn Says>, from: Option<&'static CStr>, name: &'static str, failed: impl FnOnce(String) + Send + 'static) -> Said {
    let sizes = Sizes { max: ANY, target: ANY, before: ANY, least: ANY, part: 10 * MS };
    let hush = Arc::new(Mutex::new(from.map(|_| None)));
    let (here, mut b) = (hush.clone(), vec![0; (10 * MS) as usize]);
    let going = Going::start(
        move || Stream::open(RECORD, from, name, sizes),
        move |s| {
            s.read(&mut b)?;
            let goes_on = voice.say(b.clone());
            if let Some(h) = &mut *here.lock() {
                // Not before it works, and not while nobody is there.
                if voice.is_heard() {
                    h.get_or_insert_with(Hush::new);
                } else {
                    *h = None;
                }
            }
            Ok(goes_on)
        },
        failed,
    );
    Said { _going: going, hush }
}

/// What this computer plays or hears is heard elsewhere until this is dropped.
pub struct Said {
    _going: Going,
    /// Nothing once it is over, or if it is the microphone.
    hush: Arc<Mutex<Option<Option<Hush>>>>,
}

impl Drop for Said {
    fn drop(&mut self) {
        // The other thread may still wait for sound.
        *self.hush.lock() = None;
    }
}

/// Hands over what is recorded from there and how late it is, in milliseconds, for as long as that is wanted.
#[cfg(test)]
pub fn record_raw(from: &CStr, mut each: impl FnMut(&[u8], f64) -> bool) {
    let sizes = Sizes { max: ANY, target: ANY, before: ANY, least: ANY, part: 10 * MS };
    let s = Stream::open(RECORD, Some(from), "test", sizes).unwrap();
    let mut b = vec![0; (10 * MS) as usize];
    loop {
        s.read(&mut b).unwrap();
        if !each(&b, f64::from(s.takes()) / 1000.0) {
            return;
        }
    }
}

/// Plays that for so many seconds, as any program does. How late it was told that this is heard, most of the time.
#[cfg(test)]
pub fn play_raw(seconds: u32, of: impl Fn(u32) -> i16) -> f64 {
    let sizes = Sizes { max: ANY, target: 40 * MS, before: ANY, least: ANY, part: ANY };
    let s = Stream::open(PLAY, None, "a program", sizes).unwrap();
    let mut late = vec![];
    for i in 0..seconds * 100 {
        s.write(&(i * 480..(i + 1) * 480).flat_map(|i| [of(i); 2]).flat_map(i16::to_le_bytes).collect::<Vec<_>>()).unwrap();
        late.push(f64::from(s.takes()) / 1000.0);
    }
    late.sort_by(f64::total_cmp);
    late[late.len() / 2]
}
