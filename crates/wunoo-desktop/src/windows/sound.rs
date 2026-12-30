//! What is heard on a device whose screen is seen here, and what this computer plays, for a device that
//! sees its screen.

use std::{
    sync::{Arc, atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Media::Audio::{
            AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient, IAudioClock, IAudioRenderClient, IAudioSessionControl, IMMDevice, IMMDeviceEnumerator,
            MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole, eRender,
        },
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
            Threading::{AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject},
        },
    },
    core::w,
};
use parking_lot::Mutex;
use wunoo_core::{Ear, Voice, say};

use super::wide;
use crate::hush::{Hush, Says};

/// Bytes of a sample, left and right.
const SAMPLE: u32 = 4;
/// So much waits to be played, in tenths of a millionth of a second.
const WAITS: i64 = 500_000;
/// As many samples as [`Ear::next`] gives, more or less.
const PART: u32 = Ear::HZ / 50;
/// Somebody may plug in headphones, and Windows needs a moment for that.
const TRIES: u32 = 8;
const AGAIN: Duration = Duration::from_millis(400);
/// If nothing came for so many samples, there is nothing to be heard.
const SILENCE: u64 = Ear::HZ as u64 / 25;
/// What is on its way when a loudspeaker falls silent is over by then.
const SETTLES: Duration = Duration::from_millis(250);

pub(super) struct Event(pub(super) HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: not used after this.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The form of [`Ear::next`], whatever Windows makes of it.
fn form() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 2,
        nSamplesPerSec: Ear::HZ,
        nAvgBytesPerSec: Ear::HZ * SAMPLE,
        nBlockAlign: SAMPLE as u16,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

/// The loudspeaker that Windows uses.
struct Loud {
    client: IAudioClient,
    to: IAudioRenderClient,
    clock: IAudioClock,
    /// How many of its steps make a second.
    hz: f64,
    /// Windows wants something to play.
    hungry: Event,
    size: u32,
}

impl Loud {
    /// `name`: what the list of volumes shows.
    fn open(name: &str) -> Result<Self> {
        // SAFETY: as Windows wants it, with places that are there until it returns.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let on = all.GetDefaultAudioEndpoint(eRender, eConsole).with_context(|| say!("This computer has nothing to play sound with"))?;
            let client: IAudioClient = on.Activate(CLSCTX_ALL, None)?;
            let how = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, how, WAITS, 0, &form(), None).with_context(|| say!("Windows does not play this"))?;
            let hungry = Event(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(hungry.0)?;
            if let Ok(s) = client.GetService::<IAudioSessionControl>() {
                let _ = s.SetDisplayName(&wide(name), std::ptr::null());
            }
            let (to, size, clock) = (client.GetService()?, client.GetBufferSize()?, client.GetService::<IAudioClock>()?);
            let hz = clock.GetFrequency()?.max(1) as f64;
            Ok(Self { client, to, clock, hz, hungry, size })
        }
    }

    /// How long it takes until something is heard that is written after so many samples, in microseconds.
    fn takes(&self, written: u64) -> u32 {
        let (mut at, mut then, mut now) = (0, 0, 0);
        // SAFETY: only asks. `then` is when it was so, in tenths of a millionth of a second.
        let heard = unsafe {
            if self.clock.GetPosition(&mut at, Some(&mut then)).is_err() || QueryPerformanceCounter(&mut now).is_err() {
                return 50_000;
            }
            let mut each = 0;
            let _ = QueryPerformanceFrequency(&mut each);
            let since = now as f64 / each.max(1) as f64 - then as f64 / 1e7;
            // Before anything was played, it stands still.
            at as f64 / self.hz + if at == 0 { 0.0 } else { since.clamp(0.0, 0.2) }
        };
        ((written as f64 / f64::from(Ear::HZ) - heard).clamp(0.0, 5.0) * 1e6) as u32
    }

    /// Plays until nobody wants it any more. `next` is told how long it takes until that is heard.
    fn play(&self, mut next: impl FnMut(u32) -> Vec<u8>, on: &AtomicBool) -> Result<()> {
        let (mut rest, mut written): (Vec<u8>, u64) = (vec![], 0);
        // SAFETY: only as much is written as there is room for.
        unsafe {
            self.client.Start()?;
            while on.load(Relaxed) {
                let mut room = self.size - self.client.GetCurrentPadding()?;
                loop {
                    if rest.is_empty() {
                        if room < PART {
                            break;
                        }
                        rest = next(self.takes(written));
                    }
                    let n = room.min(rest.len() as u32 / SAMPLE);
                    if n == 0 {
                        break;
                    }
                    let bytes = (n * SAMPLE) as usize;
                    let p = self.to.GetBuffer(n)?;
                    p.copy_from_nonoverlapping(rest.as_ptr(), bytes);
                    self.to.ReleaseBuffer(n, 0)?;
                    written += u64::from(n);
                    rest.drain(..bytes);
                    room -= n;
                }
                if WaitForSingleObject(self.hungry.0, 2000) != WAIT_OBJECT_0 {
                    bail!("the loudspeaker does not go on");
                }
            }
            let _ = self.client.Stop();
        }
        Ok(())
    }
}

/// It is heard until this is dropped. Its thread is on its own then.
pub struct Going(Arc<AtomicBool>);

impl Drop for Going {
    fn drop(&mut self) {
        self.0.store(false, Relaxed);
    }
}

/// Plays what is heard on `device`, at the moment at which all others play it, see
/// [`wunoo_core::Node::play_along`].
pub fn hear_along(ear: Arc<Ear>, device: &str, failed: impl FnOnce(String) + Send + 'static) -> Going {
    hear(ear, device, failed)
}

/// Plays what is heard on `device`.
pub fn hear(ear: Arc<Ear>, device: &str, failed: impl FnOnce(String) + Send + 'static) -> Going {
    let (name, parts) = (device.to_string(), AtomicU32::new(1));
    let next = move |takes| {
        if parts.fetch_add(1, Relaxed).is_multiple_of(500) {
            tracing::debug!("sound: {}", ear.about());
        }
        ear.next_in(takes)
    };
    start(move |on| Loud::open(&name)?.play(&next, on).map(|()| true), failed)
}

/// `each` goes on for as long as it is wanted, and says whether that is all. If it fails again and
/// again, `failed` hears why.
pub(super) fn start(each: impl Fn(&AtomicBool) -> Result<bool> + Send + 'static, failed: impl FnOnce(String) + Send + 'static) -> Going {
    let on = Arc::new(AtomicBool::new(true));
    let going = on.clone();
    let run = move || {
        let mut n = 0;
        // It gets its turn in time, also when this computer is busy.
        // SAFETY: only for this thread.
        let _ = unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut n) };
        let (mut tries, mut last) = (0, String::new());
        while going.load(Relaxed) {
            let begun = Instant::now();
            match each(&going) {
                Ok(true) => return,
                Ok(false) => continue,
                Err(e) => last = format!("{e:#}"),
            }
            tracing::info!("sound broke off: {last}");
            tries = if begun.elapsed() > Duration::from_secs(5) { 0 } else { tries + 1 };
            if tries > TRIES {
                break;
            }
            thread::sleep(AGAIN);
        }
        if going.load(Relaxed) {
            failed(last);
        }
    };
    if let Err(e) = thread::Builder::new().name("sound".into()).spawn(run) {
        tracing::warn!("no sound: {e}");
    }
    Going(on)
}

/// What this computer plays, or what its microphone hears.
struct Heard {
    client: IAudioClient,
    from: IAudioCaptureClient,
    /// There is something.
    ready: Event,
    all: IMMDeviceEnumerator,
    id: String,
    mic: bool,
}

impl Heard {
    fn open(mic: bool) -> Result<Self> {
        // SAFETY: as Windows wants it, with places that are there until it returns.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let why = if mic { "it has no microphone" } else { "it has nothing to play sound with" };
            let on = all.GetDefaultAudioEndpoint(if mic { eCapture } else { eRender }, eConsole).context(why)?;
            let client: IAudioClient = on.Activate(CLSCTX_ALL, None)?;
            let its = if mic { 0 } else { AUDCLNT_STREAMFLAGS_LOOPBACK };
            let how = its | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, how, WAITS * 2, 0, &form(), None).with_context(|| say!("Windows does not hand over its sound"))?;
            let ready = Event(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(ready.0)?;
            Ok(Self { from: client.GetService()?, client, ready, id: id(&on)?, all, mic })
        }
    }

    /// Whether Windows uses another one by now, such as headphones that were just plugged in.
    fn is_old(&self) -> bool {
        // SAFETY: only asks.
        let now = unsafe { self.all.GetDefaultAudioEndpoint(if self.mic { eCapture } else { eRender }, eConsole) };
        now.map_err(anyhow::Error::from).and_then(|d| id(&d)).is_ok_and(|i| i != self.id)
    }

    /// Hands it to `say` until that does not want it any more. False if another one has to go on with it.
    fn go(&self, mut say: impl FnMut(Vec<u8>) -> bool, is_heard: impl Fn() -> bool, on: &AtomicBool, hush: &Mutex<Option<Silent>>) -> Result<bool> {
        // SAFETY: only as much is read as there is.
        unsafe { self.client.Start()? };
        let (begun, mut handed, mut looked) = (Instant::now(), 0u64, Instant::now());
        while on.load(Relaxed) {
            // SAFETY: its own.
            unsafe { WaitForSingleObject(self.ready.0, 10) };
            let mut b = vec![];
            // SAFETY: as above, and each part is given back before the next one.
            unsafe {
                while self.from.GetNextPacketSize()? > 0 {
                    let (mut at, mut n, mut how) = (std::ptr::null_mut(), 0, 0);
                    self.from.GetBuffer(&mut at, &mut n, &mut how, None, None)?;
                    let bytes = (n * SAMPLE) as usize;
                    if how & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || at.is_null() {
                        b.resize(b.len() + bytes, 0);
                    } else {
                        b.extend_from_slice(std::slice::from_raw_parts(at, bytes));
                    }
                    self.from.ReleaseBuffer(n)?;
                }
            }
            // While nothing plays Windows says nothing, but whoever listens has to hear that.
            let now = (begun.elapsed().as_micros() as u64 * u64::from(Ear::HZ)) / 1_000_000;
            if b.is_empty() && now > handed + SILENCE {
                b.resize(((now - handed - SILENCE / 2) * u64::from(SAMPLE)) as usize, 0);
            }
            handed = (handed + b.len() as u64 / u64::from(SAMPLE)).max(now.saturating_sub(SILENCE));
            if let Some(h) = &mut *hush.lock() {
                h.heard(&b, is_heard());
            }
            if !b.is_empty() && !say(b) {
                return Ok(true);
            }
            if looked.elapsed() > Duration::from_secs(1) {
                looked = Instant::now();
                if self.is_old() {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

impl Drop for Heard {
    fn drop(&mut self) {
        // SAFETY: not used after this.
        let _ = unsafe { self.client.Stop() };
    }
}

fn id(d: &IMMDevice) -> Result<String> {
    // SAFETY: the name is ours, and given back.
    unsafe {
        let id = d.GetId()?;
        let s = id.to_string();
        CoTaskMemFree(Some(id.0.cast_const().cast()));
        Ok(s?)
    }
}

/// While somebody elsewhere hears this computer, it is silent itself. With a few loudspeakers that
/// silences it for the others as well, and then it goes on to be heard here, too.
#[derive(Default)]
struct Silent {
    hush: Option<Hush>,
    /// When there was something to be heard last, and when it was silenced.
    sound: Option<Instant>,
    since: Option<Instant>,
}

/// Those loudspeakers were used here.
static SILENCES_ALL: AtomicBool = AtomicBool::new(false);

impl Silent {
    fn heard(&mut self, b: &[u8], by_somebody: bool) {
        let now = Instant::now();
        let is_sound = b.iter().any(|v| *v != 0);
        if let Some(since) = self.since {
            // It played until just then, and nothing has come since.
            if is_sound && since.elapsed() > SETTLES {
                self.since = None;
            } else if since.elapsed() > SETTLES * 4 {
                self.since = None;
                if self.sound.is_some_and(|s| s <= since + SETTLES && since.saturating_duration_since(s) < SETTLES) {
                    tracing::info!("this loudspeaker cannot be silent alone, so it is not");
                    SILENCES_ALL.store(true, Relaxed);
                }
            }
        }
        if is_sound {
            self.sound = Some(now);
        }
        // Not before it works, and not while nobody is there.
        if !by_somebody || SILENCES_ALL.load(Relaxed) {
            self.hush = None;
        } else if self.hush.is_none() {
            self.hush = Some(Hush::new());
            self.since = Some(now);
        }
    }
}

/// What this computer plays or hears is heard elsewhere until this is dropped.
pub struct Said {
    _going: Going,
    /// Nothing once it is over, or if it is the microphone.
    hush: Arc<Mutex<Option<Silent>>>,
}

impl Drop for Said {
    fn drop(&mut self) {
        // The other thread may still wait for sound.
        *self.hush.lock() = None;
    }
}

/// Lets others hear what this computer plays, which is then silent itself.
pub fn say(voice: Arc<dyn Says>, failed: impl FnOnce(String) + Send + 'static) -> Said {
    record(voice, false, failed)
}

/// The same with what the microphone hears. The computer goes on playing.
pub fn lend(voice: Arc<Voice>, failed: impl FnOnce(String) + Send + 'static) -> Said {
    record(voice, true, failed)
}

fn record(voice: Arc<dyn Says>, mic: bool, failed: impl FnOnce(String) + Send + 'static) -> Said {
    let hush = Arc::new(Mutex::new((!mic).then(Silent::default)));
    let here = hush.clone();
    let going = start(move |on| Heard::open(mic)?.go(|b| voice.say(b), || voice.is_heard(), on, &here), failed);
    Said { _going: going, hush }
}

/// Held by tests that listen to what this computer plays.
#[cfg(test)]
pub(super) static ALONE: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;

    use super::*;

    /// A machine without a loudspeaker says so, and any other one plays silence.
    #[test]
    fn it_plays_or_says_why_not() {
        super::super::driver::keep_pictures_whole();
        let (tx, rx) = mpsc::channel();
        let _going = hear(Ear::plain(), "Anna's phone", move |why| drop(tx.send(why)));
        match rx.recv_timeout(AGAIN * (TRIES + 6)) {
            Ok(why) => assert!(why.contains("nothing to play sound with"), "{why}"),
            Err(mpsc::RecvTimeoutError::Timeout) => println!("it plays"),
            Err(e) => panic!("its thread broke: {e}"),
        }
    }

    /// What comes out of the loudspeaker arrives as it is, also while the computer is silent itself.
    #[test]
    fn what_plays_here_is_heard_elsewhere() {
        super::super::driver::keep_pictures_whole();
        let _alone = ALONE.lock();
        // It takes a computer that gives the sound its turn in time, and all other tests run beside this one.
        assert!((0..3).any(|_| it_is_heard()), "never as it is");
    }

    fn it_is_heard() -> bool {
        const TONE: f32 = 480.0;
        let on = AtomicBool::new(true);
        let hush = Mutex::new(Some(Silent::default()));
        let got = Mutex::new(vec![]);
        let muted = || {
            // SAFETY: only asks.
            let v = unsafe {
                let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
                all.GetDefaultAudioEndpoint(eRender, eConsole).and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None))
            };
            // SAFETY: only asks.
            v.is_ok_and(|v| unsafe { v.GetMute() }.is_ok_and(|m| m.as_bool()))
        };
        let (heard, loud) = match (Heard::open(false), Loud::open("Anna's phone")) {
            (Ok(h), Ok(l)) => (h, l),
            (Err(e), _) | (_, Err(e)) => {
                println!("no sound can be tried here: {e:#}");
                assert!(format!("{e:#}").contains("nothing to play sound with"));
                return true;
            }
        };
        // SAFETY: Windows lets all threads use these.
        struct All<T>(T);
        unsafe impl<T> Sync for All<T> {}
        let (heard, loud) = (All(heard), All(loud));
        let before = muted();
        thread::scope(|s| {
            let (heard, loud, on, hush, got) = (&heard, &loud, &on, &hush, &got);
            s.spawn(move || {
                let mut n = 0u32;
                let next = |_| {
                    n += PART;
                    let of = |i: u32| ((i as f32 / Ear::HZ as f32 * TONE * std::f32::consts::TAU).sin() * 8000.0) as i16;
                    (n - PART..n).flat_map(|i| [of(i), of(i)]).flat_map(i16::to_le_bytes).collect()
                };
                loud.0.play(next, on).unwrap();
            });
            // It plays before somebody listens, as always.
            thread::sleep(Duration::from_millis(400));
            s.spawn(move || {
                let begun = Instant::now();
                let say = |b: Vec<u8>| { got.lock().push((begun.elapsed(), b)); true };
                heard.0.go(say, || begun.elapsed() > Duration::from_millis(600), on, hush).unwrap();
            });
            thread::sleep(Duration::from_millis(3000));
            println!("silent itself: {}, and that silences all: {}", muted(), SILENCES_ALL.load(Relaxed));
            on.store(false, Relaxed);
        });
        *hush.lock() = None;
        assert_eq!(muted(), before, "it can be heard here again");
        let all = got.into_inner();
        let late: Vec<i16> = all.iter().filter(|p| p.0 > Duration::from_millis(2000)).flat_map(|p| p.1.chunks_exact(4).map(|b| i16::from_le_bytes([b[0], b[1]]))).collect();
        let samples: usize = all.iter().map(|p| p.1.len() / 4).sum();
        let ups = late.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count() as f32;
        let hz = ups * Ear::HZ as f32 / late.len().max(1) as f32;
        // From one sample to the next the tone never changes by more than 503.
        let torn = late.windows(2).filter(|w| w[0].abs_diff(w[1]) > 1500).count();
        println!("{samples} samples in 3 s, in the end with {hz:.0} Hz, torn {torn} times");
        (samples as f32 / (Ear::HZ as f32 * 3.0) - 1.0).abs() < 0.1 && (hz - TONE).abs() < 8.0
    }
}
