//! What is heard on a device whose screen is seen here.

use std::{
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Media::Audio::{
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            IAudioClient, IAudioRenderClient, IAudioSessionControl, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eConsole, eRender,
        },
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance},
            Threading::{AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject},
        },
    },
    core::w,
};
use wunoo_core::{Ear, Voice};

use super::wide;

/// Bytes of a sample, left and right.
const SAMPLE: u32 = 4;
/// So much waits to be played, in tenths of a millionth of a second.
const WAITS: i64 = 500_000;
/// As many samples as [`Ear::next`] gives, more or less.
const PART: u32 = Ear::HZ / 50;
/// Somebody may plug in headphones, and Windows needs a moment for that.
const TRIES: u32 = 8;
const AGAIN: Duration = Duration::from_millis(400);

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: not used after this.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The loudspeaker that Windows uses.
struct Loud {
    client: IAudioClient,
    to: IAudioRenderClient,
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
            let on = all.GetDefaultAudioEndpoint(eRender, eConsole).context("This computer has nothing to play sound with")?;
            let client: IAudioClient = on.Activate(CLSCTX_ALL, None)?;
            let form = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 2,
                nSamplesPerSec: Ear::HZ,
                nAvgBytesPerSec: Ear::HZ * SAMPLE,
                nBlockAlign: SAMPLE as u16,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let how = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, how, WAITS, 0, &form, None).context("Windows does not play this")?;
            let hungry = Event(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(hungry.0)?;
            if let Ok(s) = client.GetService::<IAudioSessionControl>() {
                let _ = s.SetDisplayName(&wide(name), std::ptr::null());
            }
            let (to, size) = (client.GetService()?, client.GetBufferSize()?);
            Ok(Self { client, to, hungry, size })
        }
    }

    /// Plays until nobody wants it any more.
    fn play(&self, ear: &Ear, on: &AtomicBool) -> Result<()> {
        let mut rest: Vec<u8> = vec![];
        let mut parts = 0u32;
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
                        rest = ear.next();
                        parts += 1;
                        if parts.is_multiple_of(500) {
                            tracing::debug!("sound: {}", ear.about());
                        }
                    }
                    let n = room.min(rest.len() as u32 / SAMPLE);
                    if n == 0 {
                        break;
                    }
                    let bytes = (n * SAMPLE) as usize;
                    let p = self.to.GetBuffer(n)?;
                    p.copy_from_nonoverlapping(rest.as_ptr(), bytes);
                    self.to.ReleaseBuffer(n, 0)?;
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

/// Plays what is heard on `device`.
pub fn hear(ear: Arc<Ear>, device: &str, failed: impl FnOnce(String) + Send + 'static) -> Going {
    let on = Arc::new(AtomicBool::new(true));
    let (going, name) = (on.clone(), device.to_string());
    let run = move || {
        let mut n = 0;
        // It gets its turn in time, also when this computer is busy.
        // SAFETY: only for this thread.
        let _ = unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut n) };
        let (mut tries, mut last) = (0, String::new());
        while going.load(Relaxed) {
            let begun = Instant::now();
            match Loud::open(&name).and_then(|l| l.play(&ear, &going)) {
                Ok(()) => return,
                Err(e) => last = format!("{e:#}"),
            }
            tracing::info!("the sound of a screen broke off: {last}");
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

/// This computer is not heard elsewhere yet.
pub struct Said;

pub fn say(_: Arc<Voice>, failed: impl FnOnce(String) + Send + 'static) -> Said {
    failed("a computer with Windows cannot be heard yet".into());
    Said
}

pub fn lend(v: Arc<Voice>, failed: impl FnOnce(String) + Send + 'static) -> Said {
    say(v, failed)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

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
}
