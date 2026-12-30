//! What this computer plays, for several devices that are all heard at the same moment, and this one
//! among them.
//!
//! Whatever a program plays is heard at once, and that is too soon: the others need a moment until
//! they have it. So there is one more loudspeaker for a while, which only hands it on, and all
//! programs use it that have not chosen one themselves. The real one gets the same as the other
//! devices, just as late. Players ask a loudspeaker how late it is, and show their pictures so much
//! later: lips and voices still go together.

use std::{
    ffi::{CStr, c_char, c_int, c_void},
    sync::{Arc, atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::Relaxed}},
    thread,
    time::Duration,
};

use anyhow::{Result, bail};
use wunoo_core::{Choir, Ear, say};

use super::{pipewire::*, sound, volume};

const AUDIO: u32 = 1;
const SAMPLES: u32 = 0x10001;
const HZ: u32 = 0x10003;
const CHANNELS: u32 = 0x10004;
const PLACES: u32 = 0x10005;
const LITTLE_ENDIAN_16: u32 = 0x103;
const LEFT_RIGHT: [u32; 2] = [3, 4];

/// How late it is, in their words.
const A_LATENCY: u32 = 0x4000b;
const LATENCY: u32 = 15;
const WHICH_WAY: u32 = 1;
const LEAST_NS: u32 = 6;
const MOST_NS: u32 = 7;

/// So many samples come at once, a hundredth of a second.
const AT_ONCE: usize = 480;
/// So often it is looked up whether the sound system has changed over, and after how long.
const TRIES: u32 = 20;
const MOMENT: Duration = Duration::from_millis(25);
/// What the sound system knows it by.
pub const NODE: &str = "wunoo.together";

/// What this computer plays is heard on others for as long as this is there.
pub struct Together(#[allow(dead_code, reason = "what counts is that it is there")] How);

#[allow(dead_code, reason = "what counts is that it is there")]
enum How {
    Joins(Loudspeaker),
    /// With other sound systems than PipeWire this computer is silent meanwhile.
    Silent(sound::Said),
}

impl Together {
    /// Waits for the sound system, so not to be called where others would wait for it. `failed`
    /// may come from any thread.
    pub fn start(choir: Arc<Choir>, failed: impl Fn(String) + Send + Sync + 'static) -> Result<Self> {
        let failed: Arc<dyn Fn(String) + Send + Sync> = Arc::new(failed);
        Ok(Self(match Loudspeaker::new(choir.clone(), failed.clone()) {
            Ok(l) => How::Joins(l),
            Err(e) => {
                tracing::info!("this computer does not join in: {e:#}");
                How::Silent(sound::say(choir, move |why| failed(why)))
            }
        }))
    }

    /// This computer is heard itself, with the others.
    pub fn joins(&self) -> bool {
        matches!(self.0, How::Joins(_))
    }
}

/// One that only hands on what programs play.
struct Loudspeaker {
    /// Goes first: programs are back at the real loudspeaker before this one is gone.
    chosen: bool,
    here: Option<sound::Going>,
    line: Line,
    shared: Box<Shared>,
    _hook: Box<Hook>,
}
// SAFETY: what it shares with the thread of the line only goes once that stands still.
unsafe impl Send for Loudspeaker {}

struct Shared {
    lib: &'static Lib,
    stream: AtomicPtr<c_void>,
    choir: Arc<Choir>,
    /// What players were told last, in milliseconds.
    told: AtomicU32,
    over: AtomicBool,
    failed: Box<dyn Fn(String) + Send + Sync>,
}

static STREAM: Events = Events::new(on_state, None, None, on_process);

impl Loudspeaker {
    fn new(choir: Arc<Choir>, failed: Arc<dyn Fn(String) + Send + Sync>) -> Result<Self> {
        let Some(real) = volume::loudspeaker() else { bail!(say!("This computer has nothing to play sound with")) };
        // Its name lets it go ahead, see `hurry`.
        let line = Line::new(c"sound", None)?;
        let f = failed.clone();
        let shared = Box::new(Shared {
            lib: line.lib, stream: Default::default(), choir: choir.clone(), told: 0.into(), over: false.into(), failed: Box::new(move |why| f(why)),
        });
        let mut me = Self { chosen: false, here: None, line, shared, _hook: Box::default() };
        let name = say!("All devices");
        let about = format!(
            "media.class=Audio/Sink node.name={NODE} node.description={} node.virtual=true node.latency={AT_ONCE}/{} \
             device.icon-name=audio-speakers priority.session=1 state.restore-props=false",
            quoted(&name),
            Ear::HZ,
        );
        let form = Pod::new(A_FORMAT, FORMATS)
            .with(MEDIA, 0, &one(ID, &[AUDIO]))
            .with(SUBTYPE, 0, &one(ID, &[RAW]))
            .with(SAMPLES, 0, &one(ID, &[LITTLE_ENDIAN_16]))
            .with(HZ, 0, &one(INT, &[Ear::HZ]))
            .with(CHANNELS, 0, &one(INT, &[2]))
            .with(PLACES, 0, &list(ID, &LEFT_RIGHT))
            .done();
        let mut at = [form.as_ptr().cast::<c_void>()];
        let data = (&raw const *me.shared).cast_mut().cast::<c_void>();
        let hook = &raw mut *me._hook;
        let still = me.line.still();
        let stream = me.line.stream(&name, &about)?;
        me.shared.stream.store(stream, Relaxed);
        // SAFETY: as its headers say. The hook and what is shared stay until the stream is gone.
        let r = unsafe {
            (me.line.lib.pw_stream_add_listener)(stream, hook, &STREAM, data);
            (me.line.lib.pw_stream_connect)(stream, INPUT, ANY, AUTOCONNECT | MAP, at.as_mut_ptr(), 1)
        };
        drop(still);
        if r < 0 {
            bail!("the sound system takes no other loudspeaker ({r})");
        }
        me.chosen = volume::use_loudspeaker(NODE);
        if !me.chosen {
            bail!("the sound system does not use the other loudspeaker");
        }
        // Not before: what plays on the one that all programs use goes on to the next one with
        // them, and this would hear itself.
        for _ in 0..TRIES {
            if volume::loudspeaker().is_none() {
                break;
            }
            thread::sleep(MOMENT);
        }
        me.here = Some(sound::hear_on(choir.own(), &name, &real, move |why| failed(why)));
        Ok(me)
    }
}

impl Drop for Loudspeaker {
    fn drop(&mut self) {
        self.shared.over.store(true, Relaxed);
        if self.chosen {
            volume::usual_loudspeaker();
        }
        self.line.stop();
        let stream = self.shared.stream.load(Relaxed);
        if !stream.is_null() {
            // SAFETY: once, and nothing is told any more. The line goes after it.
            unsafe { (self.line.lib.pw_stream_destroy)(stream) };
        }
    }
}

impl Shared {
    /// Players learn how late it is, and again when that changes.
    fn tell(&self, stream: *mut c_void) {
        let ms = self.choir.later();
        if self.told.swap(ms, Relaxed) == ms {
            return;
        }
        let ns = u64::from(ms) * 1_000_000;
        let ns = one(LONG, &[ns as u32, (ns >> 32) as u32]);
        let p = Pod::new(A_LATENCY, LATENCY).with(WHICH_WAY, 0, &one(ID, &[INPUT as u32])).with(LEAST_NS, 0, &ns).with(MOST_NS, 0, &ns).done();
        let mut at = [p.as_ptr().cast::<c_void>()];
        // SAFETY: it is there, and copies what it is told. On the thread of the line.
        unsafe { (self.lib.pw_stream_update_params)(stream, at.as_mut_ptr(), 1) };
    }
}

extern "C" fn on_state(d: *mut c_void, _: c_int, now: c_int, why: *const c_char) {
    // SAFETY: what was given with the listener, which lives longer than the stream.
    let me = unsafe { &*d.cast::<Shared>() };
    if (now == FAILED || now == STOPPED) && !me.over.swap(true, Relaxed) {
        let why = if why.is_null() { "it has ended".into() } else { unsafe { CStr::from_ptr(why) }.to_string_lossy() };
        (me.failed)(format!("the sound system says: {why}"));
    }
}

extern "C" fn on_process(d: *mut c_void) {
    // SAFETY: as above.
    let me = unsafe { &*d.cast::<Shared>() };
    let stream = me.stream.load(Relaxed);
    if stream.is_null() {
        return;
    }
    me.tell(stream);
    loop {
        // SAFETY: what it gives is there until it is given back.
        unsafe {
            let b = (me.lib.pw_stream_dequeue_buffer)(stream);
            if b.is_null() {
                return;
            }
            if let Some(d) = (*(*b).is).data().first().filter(|d| !d.at.is_null() && !d.chunk.is_null()) {
                let c = *d.chunk;
                let from = c.offset.min(d.most) as usize;
                let n = (c.size.min(d.most) as usize).min(d.most as usize - from);
                me.choir.say(std::slice::from_raw_parts(d.at.add(from), n).to_vec());
            }
            (me.lib.pw_stream_queue_buffer)(stream, b);
        }
    }
}


#[cfg(test)]
mod tests {
    use std::{ffi::CString, fs, process::Command, time::Instant};

    use wunoo_core::Event;

    use super::*;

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

    /// When short tones began on this loudspeaker, in milliseconds.
    fn listen(to: &str, begin: Instant, seconds: u64) -> thread::JoinHandle<Vec<f64>> {
        let to = CString::new(format!("{to}.monitor")).unwrap();
        thread::spawn(move || {
            // By the samples, as each piece may be handed over a little late.
            let (mut starts, mut quiet, mut n, mut begins) = (vec![], 0, 0, vec![]);
            sound::record_raw(&to, |b, late| {
                begins.push(begin.elapsed().as_secs_f64() * 1000.0 - late - (n + b.len() / 4) as f64 / 48.0);
                for s in b.chunks_exact(4) {
                    if i16::from_le_bytes([s[0], s[1]]).unsigned_abs() > 3000 {
                        if quiet > 4800 {
                            starts.push(n as f64 / 48.0);
                        }
                        quiet = 0;
                    } else {
                        quiet += 1;
                    }
                    n += 1;
                }
                begin.elapsed() < Duration::from_secs(seconds)
            });
            begins.sort_by(f64::total_cmp);
            println!("each piece between {:.1} and {:.1}", begins[0], begins[begins.len() - 1]);
            let first = begins[begins.len() / 2];
            let starts: Vec<f64> = starts.iter().map(|s| s + first).collect();
            starts
        })
    }

    /// A program plays short tones. They are heard on this computer and on another device at the
    /// same moment, and the program knows how late that is.
    #[test]
    #[ignore = "needs a sound system of its own, see scripts/sound-try.sh"]
    fn all_are_heard_at_the_same_moment() {
        let dir = std::env::temp_dir().join(format!("wunoo-together-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ((plays, a), (along, b)) = (crate::linux::screen::bench::node("a", &dir), crate::linux::screen::bench::node("b", &dir));
        plays.pair_with_link(along.create_pair_link()).unwrap();
        for on in [&a, &b] {
            while !matches!(on.recv_timeout(Duration::from_secs(20)).expect("no connection"), Event::Connected { .. }) {}
        }
        let was = volume::loudspeaker().unwrap();
        assert_eq!(was, "speaker");
        let choir = plays.choir();
        along.watch_screen(plays.id(), "p".into(), Arc::new(Nobody));
        let ear = along.play_along(plays.id());
        let there = sound::hear_on(ear.clone(), "a", "other", |why| panic!("{why}"));
        choir.join(along.id(), plays.show_screen(along.id(), "p".into(), true, Arc::new(Nobody)).unwrap());
        let together = Together::start(choir.clone(), |why| panic!("{why}")).unwrap();
        thread::sleep(Duration::from_millis(500));
        println!("programs use {:?}", metadata());

        let begin = Instant::now();
        let heard = [listen("speaker", begin, 12), listen("other", begin, 12)];
        let late = sound::play_raw(10, |i| if i % 24_000 < 4800 { ((i as f64 * 1000.0 * std::f64::consts::TAU / 48_000.0).cos() * 10_000.0) as i16 } else { 0 });
        println!("the program was told {late:.0} ms; {}; {} ms", ear.about(), choir.later());
        let [here, other] = heard.map(|h| h.join().unwrap());
        println!("{here:.1?}\n{other:.1?}");
        let off: Vec<f64> = other.iter().filter_map(|t| here.iter().map(|w| t - w).min_by(|x, y| x.abs().total_cmp(&y.abs()))).collect();
        println!("{off:.1?}");
        drop(together);
        drop(there);
        assert_eq!(volume::loudspeaker().as_deref(), Some("speaker"), "programs are back where they were");
        let _ = fs::remove_dir_all(&dir);
        assert!(off.iter().filter(|o| o.abs() < 25.0).count() >= 15, "not at the same moment");
        assert!(late > 240.0, "the program does not know it is late");
    }

    fn metadata() -> String {
        Command::new("wpctl").args(["inspect", "@DEFAULT_AUDIO_SINK@"]).output().map(|o| String::from_utf8_lossy(&o.stdout).lines().filter(|l| l.contains("node.name")).collect()).unwrap_or_default()
    }
}
