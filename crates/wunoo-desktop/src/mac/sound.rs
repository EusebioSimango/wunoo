//! What is heard on a device whose screen is seen here, and what this computer hears, for a device
//! that sees its screen.

use std::{ffi::c_void, sync::Arc};

use anyhow::{Result, bail};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_screen_capture_kit::{SCStreamConfiguration, SCStreamOutputType};
use parking_lot::Mutex;
use wunoo_core::{Ear, Voice};

use super::{screen::stream::Stream, volume};
use crate::hush::{Hush, Says};

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferGetDataBuffer(of: *const CMSampleBuffer) -> *mut c_void;
    fn CMBlockBufferGetDataLength(b: *mut c_void) -> usize;
    fn CMBlockBufferCopyDataBytes(b: *mut c_void, from: usize, n: usize, to: *mut c_void) -> i32;
}

/// How sound is written: 16 bits for each of two channels, one after the other.
#[repr(C)]
struct Form {
    hz: f64,
    kind: u32,
    flags: u32,
    packet: u32,
    per_packet: u32,
    frame: u32,
    channels: u32,
    bits: u32,
    none: u32,
}

/// A piece of it.
#[repr(C)]
struct Piece {
    room: u32,
    data: *mut u8,
    size: u32,
    // More that nobody needs here.
}

type Queue = *mut c_void;

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(form: *const Form, more: extern "C" fn(*mut c_void, Queue, *mut Piece), own: *mut c_void, on: *const c_void, mode: *const c_void, flags: u32, q: *mut Queue) -> i32;
    fn AudioQueueNewInput(
        form: *const Form,
        heard: extern "C" fn(*mut c_void, Queue, *mut Piece, *const c_void, u32, *const c_void),
        own: *mut c_void,
        on: *const c_void,
        mode: *const c_void,
        flags: u32,
        q: *mut Queue,
    ) -> i32;
    fn AudioQueueAllocateBuffer(q: Queue, room: u32, p: *mut *mut Piece) -> i32;
    fn AudioQueueEnqueueBuffer(q: Queue, p: *mut Piece, n: u32, about: *const c_void) -> i32;
    fn AudioQueueGetCurrentTime(q: Queue, line: *const c_void, at: *mut Stamp, broke: *mut u8) -> i32;
    fn AudioQueueStart(q: Queue, at: *const c_void) -> i32;
    fn AudioQueueDispose(q: Queue, now: u8) -> i32;
}

/// Bytes of a sample, left and right.
const SAMPLE: u32 = 4;
/// About as much as [`Ear::next`] gives.
const PART: u32 = Ear::HZ / 50 * SAMPLE;
/// So many of them wait to be played.
const WAIT: usize = 3;

fn form() -> Form {
    // Numbers with a sign, one directly after the other.
    Form { hz: f64::from(Ear::HZ), kind: u32::from_be_bytes(*b"lpcm"), flags: 4 | 8, packet: SAMPLE, per_packet: 1, frame: SAMPLE, channels: 2, bits: 16, none: 0 }
}

/// A queue of the Mac, which has threads of its own, and what they use.
struct Runs<T> {
    q: Queue,
    own: *mut T,
}
// SAFETY: any thread may end it, and what is in it is only used by the thread of the queue.
unsafe impl<T: Send> Send for Runs<T> {}

impl<T> Runs<T> {
    fn new(own: T, open: impl FnOnce(*mut c_void, *mut Queue) -> i32, begin: extern "C" fn(*mut c_void, Queue, *mut Piece)) -> Result<Self> {
        let mut me = Self { q: std::ptr::null_mut(), own: Box::into_raw(Box::new(own)) };
        let good = |e: i32, what: &str| if e == 0 { Ok(()) } else { bail!("{what} ({e})") };
        let r = open(me.own.cast(), &mut me.q);
        good(r, "the Mac does not take such sound")?;
        // SAFETY: it is there, and gets as many pieces as it is asked for.
        unsafe {
            for _ in 0..WAIT {
                let mut p = std::ptr::null_mut();
                good(AudioQueueAllocateBuffer(me.q, PART * 2, &mut p), "no room for sound")?;
                begin(me.own.cast(), me.q, p);
            }
            good(AudioQueueStart(me.q, std::ptr::null()), "the Mac does not begin with it")?;
        }
        Ok(me)
    }
}

impl<T> Drop for Runs<T> {
    fn drop(&mut self) {
        // SAFETY: once the queue is gone, nobody else uses the rest.
        unsafe {
            if !self.q.is_null() {
                AudioQueueDispose(self.q, 1);
            }
            drop(Box::from_raw(self.own));
        }
    }
}

struct Plays {
    ear: Arc<Ear>,
    rest: Vec<u8>,
    parts: u32,
    /// So many samples were handed over, and as long as this the loudspeaker takes by itself, in microseconds.
    written: u64,
    loud: u32,
}

/// When it is, in its own words. Only the first number is needed here.
#[repr(C)]
struct Stamp {
    sample: f64,
    rest: [u64; 7],
}

impl Plays {
    /// How long it takes until something is heard that is handed over now, in microseconds.
    fn takes(&self, q: Queue) -> u32 {
        let mut t = Stamp { sample: 0.0, rest: [0; 7] };
        // SAFETY: only asks. Before it begins, it does not know.
        let known = unsafe { AudioQueueGetCurrentTime(q, std::ptr::null(), &mut t, std::ptr::null_mut()) } == 0;
        let played = if known { t.sample.max(0.0) } else { 0.0 };
        ((self.written as f64 - played).clamp(0.0, 240_000.0) / f64::from(Ear::HZ) * 1e6) as u32 + self.loud
    }
}

/// There is room for the next piece.
extern "C" fn more(own: *mut c_void, q: Queue, p: *mut Piece) {
    // SAFETY: both are there, and nobody else has them now.
    unsafe {
        let (own, p) = (&mut *own.cast::<Plays>(), &mut *p);
        own.parts = own.parts.wrapping_add(1);
        if own.parts.is_multiple_of(500) {
            tracing::debug!("sound: {}", own.ear.about());
        }
        if own.rest.is_empty() {
            own.rest = own.ear.next_in(own.takes(q));
        }
        let n = own.rest.len().min(p.room as usize) / SAMPLE as usize * SAMPLE as usize;
        p.data.copy_from_nonoverlapping(own.rest.as_ptr(), n);
        p.size = n as u32;
        own.rest.drain(..n);
        own.written += (n / SAMPLE as usize) as u64;
        AudioQueueEnqueueBuffer(q, p, 0, std::ptr::null());
    }
}

/// It is heard until this is dropped.
/// The lock is for the compiler: it goes from one thread to another.
pub struct Going(#[allow(dead_code, reason = "what counts is that it is there")] Mutex<Option<Runs<Plays>>>);

/// Plays what is heard on `device`, at the moment at which all others play it, see
/// [`wunoo_core::Node::play_along`].
pub fn hear_along(ear: Arc<Ear>, device: &str, failed: impl FnOnce(String) + Send + 'static) -> Going {
    hear(ear, device, failed)
}

/// Plays what is heard on `device`.
pub fn hear(ear: Arc<Ear>, device: &str, failed: impl FnOnce(String) + Send + 'static) -> Going {
    let play = || {
        let on = volume::usual(u32::from_be_bytes(*b"outp")).map_err(|_| anyhow::anyhow!("This computer has nothing to play sound with"))?;
        // SAFETY: a form that is there until it returns, and a function of the kind that it wants.
        Runs::new(Plays { ear, rest: vec![], parts: 0, written: 0, loud: volume::takes(on) }, |own, q| unsafe { AudioQueueNewOutput(&form(), more, own, std::ptr::null(), std::ptr::null(), 0, q) }, more)
    };
    Going(Mutex::new(play().map_err(|e| { tracing::warn!("{device} is not heard here: {e:#}"); failed(format!("{e:#}")) }).ok()))
}

struct Speaks {
    voice: Arc<Voice>,
}

/// The microphone has heard something.
extern "C" fn heard(own: *mut c_void, q: Queue, p: *mut Piece, _: *const c_void, _: u32, _: *const c_void) {
    // SAFETY: both are there, and nobody else has them now.
    unsafe {
        let own = &mut *own.cast::<Speaks>();
        let b = std::slice::from_raw_parts((*p).data, (*p).size as usize).to_vec();
        if own.voice.say(b) {
            AudioQueueEnqueueBuffer(q, p, 0, std::ptr::null());
        }
    }
}

extern "C" fn listen(_: *mut c_void, q: Queue, p: *mut Piece) {
    // SAFETY: just made.
    unsafe { AudioQueueEnqueueBuffer(q, p, 0, std::ptr::null()) };
}

#[allow(dead_code, reason = "what counts is that it is there")]
enum Who {
    Microphone(Runs<Speaks>),
    Mac(Stream),
}

/// It is heard elsewhere until this is dropped.
/// The lock is for the compiler: it goes from one thread to another.
pub struct Said(#[allow(dead_code, reason = "what counts is that it is there")] Mutex<Option<Who>>);

/// Lets others hear what this computer plays, which is then silent itself. What Wunoo plays is not in it.
pub fn say(voice: Arc<dyn Says>, failed: impl FnOnce(String) + Send + 'static) -> Said {
    let speak = || {
        // SAFETY: only numbers. Pictures come with it, as few and as small as can be.
        let how = unsafe {
            let c = SCStreamConfiguration::new();
            c.setCapturesAudio(true);
            c.setExcludesCurrentProcessAudio(true);
            c.setSampleRate(Ear::HZ as isize);
            c.setChannelCount(2);
            c.setWidth(2);
            c.setHeight(2);
            c.setMinimumFrameInterval(CMTime { value: 10, timescale: 1, flags: CMTimeFlags::Valid, epoch: 0 });
            c
        };
        let hush = Mutex::new(None);
        let came = Box::new(move |b: &CMSampleBuffer| {
            let Some(b) = samples(b) else { return };
            let heard = voice.say(b) && voice.is_heard();
            let mut h = hush.lock();
            if heard != h.is_some() {
                *h = heard.then(Hush::new);
            }
        });
        Stream::open(super::input::monitor()?, &how, SCStreamOutputType::Audio, came, |why| tracing::warn!("this Mac is not heard any more: {why}"))
    };
    Said(Mutex::new(speak().map_err(|e| failed(format!("{e:#}"))).ok().map(Who::Mac)))
}

/// The Mac has all of the left ones first, and then the right ones, as numbers from -1 to 1.
fn samples(of: &CMSampleBuffer) -> Option<Vec<u8>> {
    // SAFETY: as much as there is, and there is room for it.
    let all = unsafe {
        let b = CMSampleBufferGetDataBuffer(of);
        if b.is_null() {
            return None;
        }
        let mut to = vec![0f32; CMBlockBufferGetDataLength(b) / 4];
        (CMBlockBufferCopyDataBytes(b, 0, to.len() * 4, to.as_mut_ptr().cast()) == 0).then_some(to)?
    };
    Some(mixed(&all))
}

fn mixed(all: &[f32]) -> Vec<u8> {
    let (left, right) = all.split_at(all.len() / 2);
    let of = |v: &f32| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes();
    left.iter().zip(right).flat_map(|(l, r)| [of(l), of(r)]).flatten().collect()
}

/// Lets them hear what the microphone hears. The Mac asks the user whether Wunoo may use it.
pub fn lend(voice: Arc<Voice>, failed: impl FnOnce(String) + Send + 'static) -> Said {
    let speak = || {
        volume::usual(u32::from_be_bytes(*b"inpt")).map_err(|_| anyhow::anyhow!("This computer has no microphone"))?;
        // SAFETY: as above.
        Runs::new(Speaks { voice }, |own, q| unsafe { AudioQueueNewInput(&form(), heard, own, std::ptr::null(), std::ptr::null(), 0, q) }, listen)
    };
    Said(Mutex::new(speak().map_err(|e| failed(format!("{e:#}"))).ok().map(Who::Microphone)))
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Duration};

    use super::*;

    #[test]
    fn left_and_right_take_turns() {
        let b = mixed(&[0.0, 1.0, -1.0, 2.0]);
        let all: Vec<i16> = b.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(all, [0, -32767, 32767, 32767]);
    }

    /// A machine without a loudspeaker says so, and any other one plays silence.
    #[test]
    fn it_plays_or_says_why_not() {
        let (tx, rx) = mpsc::channel();
        let ear = Ear::plain();
        let going = hear(ear.clone(), "Anna's phone", move |why| drop(tx.send(why)));
        match rx.recv_timeout(Duration::from_millis(700)) {
            Ok(why) => println!("no sound here: {why}"),
            Err(_) => {
                println!("it plays: {}", ear.about());
                assert!(going.0.lock().is_some());
            }
        }
        drop(going);
        assert_eq!(Arc::strong_count(&ear), 1, "nobody plays it any more");
    }
}
