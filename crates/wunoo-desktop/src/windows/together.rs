//! What this computer plays, for several devices that are all heard at the same moment, and this one
//! among them.
//!
//! Whatever a program plays is heard at once, and that is too soon: the others need a moment until
//! they have it. So all programs are turned down so far that nobody hears them, and what they play is
//! made as much louder again, see [`low`](super::low). The loudspeaker gets the same as the other
//! devices, just as late.

use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}, mpsc},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use windows::{
    Win32::{
        Media::Audio::{
            AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
            ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
            IAudioCaptureClient, IAudioClient, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
        },
        System::{
            Com::{BLOB, StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0}},
            Threading::{CreateEventW, WaitForSingleObject},
            Variant::VT_BLOB,
        },
    },
    core::{HRESULT, Interface, Ref, implement},
};
use wunoo_core::{Choir, Ear, say};

use super::{
    low::{self, BY, HOLD, Low},
    sound,
};

/// In the words of Windows: numbers with a point that floats.
const FLOATS: u16 = 3;
/// Bytes of a sample, left and right.
const SAMPLE: u32 = 8;
/// In tenths of a millionth of a second.
const WAITS: i64 = 2_000_000;
const PATIENCE: Duration = Duration::from_secs(4);

/// What this computer plays is heard on others for as long as this is there.
pub struct Together(#[allow(dead_code, reason = "what counts is that it is there")] How);

#[allow(dead_code, reason = "what counts is that it is there")]
enum How {
    /// In this order: programs are heard themselves again once the rest is quiet.
    Joins(sound::Going, sound::Going, Low),
    /// Older ones do not hand over the sound of all others but one. This computer is silent meanwhile.
    Silent(sound::Said),
}

impl Together {
    /// Waits for Windows, so not to be called where others would wait for it. `failed` may come from
    /// any thread.
    pub fn start(choir: Arc<Choir>, failed: impl Fn(String) + Send + Sync + 'static) -> Result<Self> {
        let failed = Arc::new(failed);
        let f = failed.clone();
        if let Err(e) = Others::open() {
            tracing::info!("this computer does not join in: {e:#}");
            return Ok(Self(How::Silent(sound::say(choir, move |why| f(why)))));
        }
        let low = Low::new();
        let here = sound::hear_along(choir.own(), &say!("All devices"), move |why| f(why));
        let takes = sound::start(move |on| Others::open()?.go(&choir, on).map(|()| true), move |why| failed(why));
        Ok(Self(How::Joins(takes, here, low)))
    }

    /// This computer is heard itself, with the others.
    pub fn joins(&self) -> bool {
        matches!(self.0, How::Joins(..))
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Done(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _: Ref<'_, IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// What all programs play but this one, as a loudspeaker that is not there.
fn without_this() -> Result<IAudioClient> {
    let mut what = AUDIOCLIENT_ACTIVATION_PARAMS { ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, ..Default::default() };
    what.Anonymous.ProcessLoopbackParams =
        AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: std::process::id(), ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE };
    let blob = BLOB { cbSize: size_of_val(&what) as u32, pBlobData: (&raw mut what).cast() };
    let inner = PROPVARIANT_0_0 { vt: VT_BLOB, wReserved1: 0, wReserved2: 0, wReserved3: 0, Anonymous: PROPVARIANT_0_0_0 { blob } };
    // It only points to what is ours, so nobody else is to give it back.
    let how = ManuallyDrop::new(PROPVARIANT { Anonymous: PROPVARIANT_0 { Anonymous: ManuallyDrop::new(inner) } });
    let (tx, rx) = mpsc::channel();
    let done: IActivateAudioInterfaceCompletionHandler = Done(tx).into();
    // SAFETY: as Windows wants it, with places that are there until it has answered or is given up.
    unsafe {
        let asked = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&raw const *how), &done)?;
        rx.recv_timeout(PATIENCE).context("Windows does not answer")?;
        let (mut r, mut client) = (HRESULT(0), None);
        asked.GetActivateResult(&mut r, &mut client)?;
        r.ok()?;
        Ok(client.context("Windows hands over nothing")?.cast()?)
    }
}

/// What all programs play but this one.
struct Others {
    client: IAudioClient,
    from: IAudioCaptureClient,
    /// There is something.
    ready: sound::Event,
}

impl Others {
    fn open() -> Result<Self> {
        Self::by(without_this()?)
    }

    fn by(client: IAudioClient) -> Result<Self> {
        let form = WAVEFORMATEX {
            wFormatTag: FLOATS,
            nChannels: 2,
            nSamplesPerSec: Ear::HZ,
            nAvgBytesPerSec: Ear::HZ * SAMPLE,
            nBlockAlign: SAMPLE as u16,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let how = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // SAFETY: as Windows wants it.
        unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, how, WAITS, 0, &form, None).with_context(|| say!("Windows does not hand over its sound"))?;
            let ready = sound::Event(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(ready.0)?;
            Ok(Self { from: client.GetService()?, client, ready })
        }
    }

    /// What has come since the last time.
    fn next(&self) -> Result<Vec<f32>> {
        let mut all = vec![];
        // SAFETY: only as much is read as there is, and each part is given back before the next one.
        unsafe {
            WaitForSingleObject(self.ready.0, 20);
            while self.from.GetNextPacketSize()? > 0 {
                let (mut at, mut n, mut how) = (std::ptr::null_mut(), 0, 0);
                self.from.GetBuffer(&mut at, &mut n, &mut how, None, None)?;
                let n_all = n as usize * 2;
                if how & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || at.is_null() {
                    all.resize(all.len() + n_all, 0.0);
                } else {
                    all.extend_from_slice(std::slice::from_raw_parts(at.cast::<f32>(), n_all));
                }
                self.from.ReleaseBuffer(n)?;
            }
        }
        Ok(all)
    }

    fn go(&self, choir: &Choir, on: &AtomicBool) -> Result<()> {
        // SAFETY: only begins.
        unsafe { self.client.Start()? };
        let mut held: VecDeque<(Instant, Vec<f32>)> = VecDeque::new();
        while on.load(Relaxed) {
            let (b, now) = (self.next()?, Instant::now());
            if !b.is_empty() {
                if is_loud(&b) {
                    low::is_loud(now);
                }
                held.push_back((now, b));
            }
            // By then it is known whether somebody new has come, who was not turned down yet.
            while held.front().is_some_and(|h| h.0.elapsed() >= HOLD) {
                let Some((then, b)) = held.pop_front() else { break };
                choir.say(as_before(&b, low::is_low(then)));
            }
        }
        Ok(())
    }
}

impl Drop for Others {
    fn drop(&mut self) {
        // SAFETY: not used after this.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Whether that cannot be from programs that are all turned down. A few at once may be louder than one.
fn is_loud(b: &[f32]) -> bool {
    b.iter().any(|v| v.abs() > BY * 4.0)
}

/// As loud as programs meant it, in the form of [`Ear::next`]. If they are not all turned down yet it stays
/// as it is: those that are can be missed for a moment, and nothing may ever be ten thousand times too loud.
fn as_before(b: &[f32], low: bool) -> Vec<u8> {
    let by = if low && !is_loud(b) { 32767.0 / BY } else { 32767.0 };
    b.iter().flat_map(|v| ((v * by).clamp(-32767.0, 32767.0) as i16).to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use std::{fs, process::Command, thread};

    use windows::Win32::{Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender}, System::Com::{CLSCTX_ALL, CoCreateInstance}};

    use super::*;

    #[test]
    fn it_is_as_loud_as_before_and_never_louder() {
        let first = |b: &[f32], low| i16::from_le_bytes(as_before(b, low)[..2].try_into().unwrap());
        assert_eq!(first(&[0.25 * BY, 0.0], true), 8191);
        assert_eq!(first(&[-BY, 0.0], true), -32767);
        // Somebody was not turned down after all.
        assert_eq!(first(&[0.25, 0.0], true), 8191);
        assert_eq!(first(&[0.25 * BY, 0.0], false), 0);
    }

    /// When short tones began, and how loud they are at most.
    struct Tones {
        above: f32,
        quiet: usize,
        n: usize,
        starts: Vec<f64>,
        most: f32,
        begins: Vec<f64>,
    }

    impl Tones {
        fn new(above: f32) -> Self {
            Self { above, quiet: 0, n: 0, starts: vec![], most: 0.0, begins: vec![] }
        }

        fn heard(&mut self, b: &[f32], ms: f64) {
            // By the samples, as each piece may be handed over a little late.
            self.begins.push(ms - (self.n + b.len() / 2) as f64 / 48.0);
            for s in b.chunks_exact(2) {
                self.most = self.most.max(s[0].abs());
                if s[0].abs() > self.above {
                    if self.quiet > 4800 {
                        self.starts.push(self.n as f64 / 48.0);
                    }
                    self.quiet = 0;
                } else {
                    self.quiet += 1;
                }
                self.n += 1;
            }
        }

        fn starts(mut self) -> Vec<f64> {
            self.begins.sort_by(f64::total_cmp);
            let first = self.begins[self.begins.len() / 2];
            self.starts.iter().map(|s| s + first).collect()
        }
    }

    /// A program plays short tones. This computer plays them again, later and just as loud, and the
    /// program itself is not heard. Afterwards it is as loud as it was.
    #[test]
    fn this_computer_joins_in() {
        super::super::driver::keep_pictures_whole();
        let _alone = sound::ALONE.lock();
        // SAFETY: as Windows wants it.
        let all = unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let Ok(on) = all.GetDefaultAudioEndpoint(eRender, eConsole) else {
                println!("no sound can be tried here");
                return;
            };
            Others::by(on.Activate(CLSCTX_ALL, None).unwrap()).unwrap()
        };
        let dir = std::env::temp_dir().join(format!("wunoo-together-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let node = crate::pair::device(&dir, "a").0;
        let choir = node.choir();
        // A program that this one has not begun itself, or it would count as a part of it.
        let wav = dir.join("tones.wav");
        fs::write(&wav, tones(20)).unwrap();
        let play = format!("powershell -NoProfile -WindowStyle Hidden -Command (New-Object Media.SoundPlayer '{}').PlaySync()", wav.display());
        let begin = |line: &str| {
            let ask = format!("Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{ CommandLine = \"{line}\" }} | Out-Null");
            assert!(Command::new("powershell").args(["-NoProfile", "-Command", &ask]).status().unwrap().success());
        };

        let together = Together::start(choir.clone(), |why| panic!("{why}")).unwrap();
        assert!(together.joins(), "it is silent instead");
        begin(&play);
        // It begins while others are to be turned down already.
        let others = Others::open().unwrap();
        // SAFETY: only begins.
        unsafe { (others.client.Start().unwrap(), all.client.Start().unwrap()) };
        let begun = Instant::now();
        let listen = |above: f32, seconds| {
            let end = begun.elapsed() + Duration::from_secs(seconds);
            let (mut a, mut b) = (Tones::new(above), Tones::new(0.05));
            while begun.elapsed() < end {
                for (t, b) in [(&mut a, others.next().unwrap()), (&mut b, all.next().unwrap())] {
                    if !b.is_empty() {
                        t.heard(&b, begun.elapsed().as_secs_f64() * 1000.0);
                    }
                }
            }
            (a, b)
        };
        let (theirs, loud) = listen(BY * 0.05, 9);
        println!("programs are at {:?}; theirs at most {:.2e}, ours {:.3}; {} ms", low::volumes(), theirs.most, loud.most, choir.later());
        let (first, most) = (theirs.starts(), loud.most);
        let copy = loud.starts();
        println!("{first:.1?}\n{copy:.1?}");
        let late: Vec<f64> = copy.iter().filter_map(|c| first.iter().rev().map(|f| c - f).find(|d| *d > 150.0)).collect();
        println!("{late:.1?}");
        drop(together);
        thread::sleep(Duration::from_millis(300));
        let after = low::volumes();
        // Now both hear the same, but one of them is a little slower with it.
        let (a, b) = listen(0.05, 4);
        let (a, b) = (a.starts(), b.starts());
        let slower = b.iter().filter_map(|b| a.iter().map(|a| b - a).min_by(|x, y| x.abs().total_cmp(&y.abs()))).last().expect("the program is heard again");
        println!("then at {after:?}; {slower:.1} ms are from listening");
        let _ = fs::remove_dir_all(&dir);
        let meant = f64::from(choir.later()) + HOLD.as_secs_f64() * 1000.0 + slower;
        assert!(late.iter().filter(|l| (*l - meant).abs() < 40.0).count() >= 8, "it should be {meant} ms late");
        assert!((most - 0.3).abs() < 0.05, "{most}");
        assert!(after.iter().all(|v| *v > 0.5), "they are as loud as before");
    }

    /// A tenth of a second of it, twice a second.
    fn tones(seconds: u32) -> Vec<u8> {
        let n = seconds * 48_000;
        let mut b = b"RIFF".to_vec();
        b.extend((36 + n * 4).to_le_bytes());
        b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        b.extend(48_000u32.to_le_bytes());
        b.extend(192_000u32.to_le_bytes());
        b.extend(b"\x04\0\x10\0data");
        b.extend((n * 4).to_le_bytes());
        for i in 0..n {
            let v = if i % 24_000 < 4800 { ((f64::from(i) * 1000.0 * std::f64::consts::TAU / 48_000.0).cos() * 9830.0) as i16 } else { 0 };
            b.extend([v, v].iter().flat_map(|v| v.to_le_bytes()));
        }
        b
    }
}
