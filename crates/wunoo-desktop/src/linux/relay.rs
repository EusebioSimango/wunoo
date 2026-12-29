//! The sound of a call that this computer has by Bluetooth, for another device that has no way to
//! it itself: a phone, or a computer without Bluetooth.
//!
//! For the sound system, a phone in a call is two programs: one that plays what the other side
//! says, and one that records what is said here. Usually they are linked with the loudspeaker
//! and the microphone. Here they get a pair that is only made for them, and what goes through it
//! is heard and said on the other device. The microphone of this computer is not used.

use std::{
    ffi::{CStr, c_char, c_int, c_void},
    process::Command,
    ptr,
    sync::{Arc, atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::Relaxed}},
    thread,
};

use anyhow::{Result, bail};
use parking_lot::Mutex;
use wunoo_core::{Ear, Voice};

use super::{microphone::{self, Microphone}, pipewire::*};

const AUDIO: u32 = 1;
const SAMPLES: u32 = 0x10001;
const HZ: u32 = 0x10003;
const CHANNELS: u32 = 0x10004;
const PLACES: u32 = 0x10005;
const LITTLE_ENDIAN_16: u32 = 0x103;
const LEFT: u32 = 3;
const RIGHT: u32 = 4;
/// So many samples at once. The voices are to be there soon.
const AT_ONCE: usize = 480;
/// By this, the two are known to the sound system. There is one call at most.
const NAME: &str = "wunoo.call";

/// How the names of the two programs begin that a phone is.
const PHONE: &str = "bluez_";

/// Whether this system gives away the sound of a call at all.
pub const CAN: bool = true;

/// Carries the sound of a call for as long as it is there.
pub struct Relay {
    line: Line,
    all: *mut c_void,
    shared: Box<Shared>,
    _hooks: Box<[Hook; 2]>,
    /// What the other side of the call hears.
    mic: Microphone,
}
// SAFETY: as for `Microphone`.
unsafe impl Send for Relay {}
unsafe impl Sync for Relay {}

struct Shared {
    lib: &'static Lib,
    stream: AtomicPtr<c_void>,
    voice: Mutex<Option<Arc<Voice>>>,
    over: AtomicBool,
    /// So many of the two have come.
    linked: AtomicU32,
}

static STREAM: Events = Events::new(on_state, None, None, on_process);
static COMES: Comes = Comes::new(on_come, on_gone);

impl Relay {
    /// To be made before the call comes, so that nothing of it is heard here.
    pub fn new() -> Result<Self> {
        let mic = Microphone::new("call", "What another device says in a call", |_| {})?;
        let line = Line::new(c"sound", None)?;
        let shared = Box::new(Shared { lib: line.lib, stream: Default::default(), voice: Mutex::new(None), over: false.into(), linked: 0.into() });
        let mut me = Self { line, all: ptr::null_mut(), shared, _hooks: Box::default(), mic };
        let about = format!(
            "media.class=Audio/Sink node.name={NAME} node.description={} node.virtual=true node.latency={AT_ONCE}/{} priority.session=1 priority.driver=1",
            quoted("A call for another device"),
            Ear::HZ,
        );
        let form = Pod::new(A_FORMAT, FORMATS)
            .with(MEDIA, 0, &one(ID, &[AUDIO]))
            .with(SUBTYPE, 0, &one(ID, &[RAW]))
            .with(SAMPLES, 0, &one(ID, &[LITTLE_ENDIAN_16]))
            .with(HZ, 0, &one(INT, &[Ear::HZ]))
            .with(CHANNELS, 0, &one(INT, &[2]))
            .with(PLACES, 0, &list(ID, &[LEFT, RIGHT]))
            .done();
        let mut at = [form.as_ptr().cast::<c_void>()];
        let data = (&raw const *me.shared).cast_mut().cast::<c_void>();
        let hooks = me._hooks.as_mut_ptr();
        let still = me.line.still();
        let stream = me.line.stream("A call", &about)?;
        me.shared.stream.store(stream, Relaxed);
        // SAFETY: as its headers say. The hooks and what is shared stay until both are gone.
        let (r, all) = unsafe {
            (me.line.lib.pw_stream_add_listener)(stream, hooks, &STREAM, data);
            let r = (me.line.lib.pw_stream_connect)(stream, INPUT, ANY, AUTOCONNECT | MAP, at.as_mut_ptr(), 1);
            (r, listen(me.line.core, hooks.add(1), &COMES, data))
        };
        drop(still);
        me.all = all;
        if r < 0 || all.is_null() {
            bail!("the sound system takes no call for another device ({r})");
        }
        Ok(me)
    }

    /// What is said in the call goes to `voice` from now on, and what `ear` hears is said in it.
    pub fn leads(&self, voice: Arc<Voice>, ear: Arc<Ear>) {
        *self.shared.voice.lock() = Some(voice);
        self.mic.plays(Some(ear));
    }

    /// How that goes. For logs.
    pub fn about(&self) -> String {
        format!("{} of 2 linked, {}", self.shared.linked.load(Relaxed), self.mic.about().unwrap_or_default())
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.shared.over.store(true, Relaxed);
        self.line.stop();
        // SAFETY: each once, and nothing is told any more. The line goes after them.
        unsafe {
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

/// SAFETY: `d` is what was given with the listener, which lives longer than the stream.
unsafe fn shared<'a>(d: *mut c_void) -> &'a Shared {
    unsafe { &*d.cast::<Shared>() }
}

extern "C" fn on_state(d: *mut c_void, _: c_int, now: c_int, why: *const c_char) {
    let me = unsafe { shared(d) };
    if now == FAILED && !me.over.swap(true, Relaxed) {
        let why = if why.is_null() { "it has ended".into() } else { unsafe { CStr::from_ptr(why) }.to_string_lossy() };
        tracing::warn!("no call for another device any more: {why}");
    }
}

extern "C" fn on_process(d: *mut c_void) {
    let me = unsafe { shared(d) };
    let stream = me.stream.load(Relaxed);
    // SAFETY: what it gives is there until it is given back.
    unsafe {
        loop {
            let b = (me.lib.pw_stream_dequeue_buffer)(stream);
            if b.is_null() {
                return;
            }
            if let Some(d) = (*(*b).is).data().first().filter(|d| !d.at.is_null() && !d.chunk.is_null()) {
                let c = *d.chunk;
                let from = (c.offset as usize).min(d.most as usize);
                let part = std::slice::from_raw_parts(d.at.add(from), (c.size as usize).min(d.most as usize - from));
                let mut v = me.voice.lock();
                if v.as_ref().is_some_and(|v| !v.say(part.to_vec())) {
                    *v = None;
                }
            }
            (me.lib.pw_stream_queue_buffer)(stream, b);
        }
    }
}

/// Where the program with this name belongs, if it is one of a phone.
fn place(name: &str, class: &str) -> Option<String> {
    match class {
        "Stream/Output/Audio" if name.starts_with(PHONE) => Some(NAME.into()),
        "Stream/Input/Audio" if name.starts_with(PHONE) => Some(microphone::node("call")),
        _ => None,
    }
}

extern "C" fn on_come(d: *mut c_void, id: u32, _: u32, _: *const c_char, _: u32, props: *const Dict) {
    // SAFETY: all of it is there as long as this runs.
    let (me, props) = unsafe { (shared(d), props.as_ref()) };
    let get = |key| props.and_then(|p| unsafe { p.get(key) }).unwrap_or_default();
    let Some(to) = place(get(c"node.name"), get(c"media.class")) else { return };
    me.linked.fetch_add(1, Relaxed);
    tracing::debug!("the phone is there as {}, for {to}", get(c"node.name"));
    // It would hold up everything else on this thread.
    thread::spawn(move || {
        let done = Command::new("pw-metadata").args([&id.to_string(), "target.object", &to]).output();
        if !done.as_ref().is_ok_and(|o| o.status.success()) {
            tracing::warn!("the sound of the call stays on this computer: {done:?}");
        }
    });
}

extern "C" fn on_gone(_: *mut c_void, _: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_phone_goes_elsewhere() {
        let sink = |n, c| place(n, c).as_deref() == Some(NAME);
        assert!(sink("bluez_input.02_1A_2B_3C_4D_5E.0", "Stream/Output/Audio"));
        assert_eq!(place("bluez_output.02_1A_2B_3C_4D_5E.0", "Stream/Input/Audio").as_deref(), Some("wunoo.microphone.call"));
        // Headphones, which are there for everything.
        assert_eq!(place("bluez_output.02_1A_2B_3C_4D_5E.1", "Audio/Sink"), None);
        assert_eq!(place("Firefox", "Stream/Output/Audio"), None);
    }

    struct Nobody;
    impl wunoo_core::Watched for Nobody {
        fn on_key_wanted(&self) {}
        fn on_away(&self, _: bool) {}
        fn on_end(&self) {}
    }
    impl wunoo_core::Viewer for Nobody {
        fn on_picture(&self, _: wunoo_core::Picture, _: bool) -> bool {
            true
        }
        fn on_shape(&self, _: wunoo_core::PointerShape) {}
        fn on_pointer(&self, _: f32, _: f32, _: u32) {}
        fn on_quiet(&self, _: bool) {}
        fn on_end(&self) {}
    }

    /// How much of this tone is in it, from 0 to 1. In short pieces: whoever hears it plays a
    /// little faster or slower at times, to stay close.
    fn tone(all: &[u8], hz: f32) -> f32 {
        let of = |part: &[u8]| {
            let (mut re, mut im, mut much) = (0f32, 0f32, 0f32);
            for (i, b) in part.chunks_exact(4).enumerate() {
                let v = f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.;
                let at = std::f32::consts::TAU * hz * i as f32 / Ear::HZ as f32;
                (re, im, much) = (re + v * at.cos(), im + v * at.sin(), much + v * v);
            }
            let n = (part.len() / 4) as f32;
            if much / n < 1e-6 { 0. } else { (re * re + im * im) * 2. / n / much }
        };
        let parts: Vec<f32> = all.chunks_exact(4 * 1200).map(of).collect();
        parts.iter().sum::<f32>() / parts.len() as f32
    }

    fn a_tone(hz: f32, seconds: usize) -> Vec<u8> {
        let at = |i: usize| ((std::f32::consts::TAU * hz * i as f32 / Ear::HZ as f32).sin() * 8000.) as i16;
        (0..seconds * Ear::HZ as usize).flat_map(|i| [at(i).to_le_bytes(), at(i).to_le_bytes()].concat()).collect()
    }

    /// Two devices, and a phone that is only two programs. What it says is to be heard on the
    /// other device, and not here, and the other way round.
    #[test]
    #[ignore = "needs a sound system of its own, see scripts/call-relay-try.sh"]
    fn a_call_goes_through() {
        use std::{fs, process::{Child, Stdio}, time::{Duration, Instant}};
        use wunoo_core::Event;
        let dir = std::env::temp_dir().join(format!("wunoo-relay-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ((carries, a), (talks, b)) = (crate::linux::screen::bench::node("a", &dir), crate::linux::screen::bench::node("b", &dir));
        carries.pair_with_link(talks.create_pair_link()).unwrap();
        for on in [&a, &b] {
            while !matches!(on.recv_timeout(Duration::from_secs(20)).expect("no connection"), Event::Connected { .. }) {}
        }
        carries.watch_screen(talks.id(), "c".into(), Arc::new(Nobody));
        talks.watch_screen(carries.id(), "c.call".into(), Arc::new(Nobody));
        let (from_guest, heard) = (carries.listen(talks.id()), talks.listen(carries.id()));
        let show = carries.show_screen(talks.id(), "c.call".into(), true, Arc::new(Nobody)).unwrap();
        let guest = talks.show_screen(carries.id(), "c".into(), true, Arc::new(Nobody)).unwrap();

        let relay = Relay::new().unwrap();
        relay.leads(show.microphone(), from_guest);
        let raw = ["--rate=48000", "--channels=2", "--format=s16"];
        let (says, gets, here) = (dir.join("says.wav"), dir.join("gets"), dir.join("here"));
        let sound = a_tone(440., 12);
        let long = |n: usize| (n as u32).to_le_bytes();
        let head: [&[u8]; 11] = [
            b"RIFF", &long(sound.len() + 36), b"WAVEfmt ", &long(16), &[1, 0, 2, 0], &long(48_000), &long(192_000), &[4, 0, 16, 0], b"data", &long(sound.len()), &sound,
        ];
        fs::write(&says, head.concat()).unwrap();
        let cat = |args: &[&str], name: &str, file: &std::path::Path| -> Child {
            let about = format!("{{ node.name={name} }}");
            let mut c = Command::new("pw-cat");
            c.args(args).args(raw).args(["-P", &about, "--latency=20ms"]).arg(file).stdin(Stdio::null());
            c.spawn().unwrap()
        };
        let monitor = ["-r", "--target=speaker"];
        let mut all = vec![
            cat(&["-p"], "bluez_input.AA_BB_CC_DD_EE_FF.1", &says),
            cat(&["-r"], "bluez_output.AA_BB_CC_DD_EE_FF.1", &gets),
        ];
        // What the loudspeaker of this computer plays.
        all.push({
            let mut c = Command::new("pw-cat");
            c.args(monitor).args(raw).args(["-P", "{ node.name=listens stream.capture.sink=true }"]).arg(&here);
            c.spawn().unwrap()
        });
        let voice = guest.microphone();
        let speaks = thread::spawn(move || {
            let begun = Instant::now();
            for (i, part) in a_tone(880., 7).chunks(1920).enumerate() {
                voice.say(part.to_vec());
                thread::sleep((begun + Duration::from_millis(10 * i as u64)).saturating_duration_since(Instant::now()));
            }
        });
        let begun = Instant::now();
        let mut there = vec![];
        while begun.elapsed() < Duration::from_secs(6) {
            there.extend(heard.next());
            thread::sleep((begun + Duration::from_millis(there.len() as u64 / 192)).saturating_duration_since(Instant::now()));
        }
        println!("{}; heard there: {}", relay.about(), heard.about());
        drop(relay);
        // The phone is still there, and is heard here again, as if there had been no other device.
        thread::sleep(Duration::from_millis(1500));
        for c in &mut all {
            Command::new("kill").arg("-INT").arg(c.id().to_string()).status().unwrap();
            c.wait().unwrap();
        }
        speaks.join().unwrap();
        let second = Ear::HZ as usize * 4;
        let end = |b: &[u8]| b[b.len().saturating_sub(second / 2)..].to_vec();
        let (gets, here) = (fs::read(gets).unwrap(), fs::read(here).unwrap());
        let _ = fs::remove_dir_all(&dir);
        (carries.shutdown(), talks.shutdown());
        let (says_there, gets_there) = (tone(&there[2 * second..5 * second], 440.), tone(&gets[2 * second..5 * second], 880.));
        let leaks = tone(&here[2 * second..5 * second], 440.);
        println!("there: {says_there:.2} of what the phone says, phone: {gets_there:.2} of what is said there, here: {leaks:.2}, after it: {:.2}", tone(&end(&here), 440.));
        assert!(says_there > 0.9 && gets_there > 0.9);
        assert!(leaks < 0.01);
        assert!(tone(&end(&here), 440.) > 0.9);
    }
}
