//! Video made by the graphics chip. Every maker of chips brings a part for that, and they do not
//! all do as they are told. So each has to show first what it can: whatever comes out is looked at
//! as the other side would do it. If that is not right, the processor makes the video.

use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    ptr, slice,
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use openh264::{decoder::Decoder, formats::YUVSource};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::{Com::CoTaskMemFree, Variant::VARIANT},
    },
    core::{GUID, Interface},
};

use crate::film::Planes;

/// A picture that takes longer than this does not come any more.
const PATIENCE: Duration = Duration::from_millis(500);
/// So long it may take to show what it can.
const ANSWERS: Duration = Duration::from_secs(4);
/// The processor would be as quick.
const SLOW: Duration = Duration::from_millis(30);
/// A second has so many pictures, for all that the chip needs to know, and as many parts as this.
const HZ: i64 = 60;
const SECOND: i64 = 10_000_000;

pub struct Maker {
    it: IMFTransform,
    api: ICodecAPI,
    /// Those that work by themselves say when they want something, or have something.
    says: Option<IMFMediaEventGenerator>,
    told: VecDeque<MF_EVENT_TYPE>,
    /// It brings its own room for what it makes.
    brings: bool,
    room: u32,
    size: (usize, usize),
    /// What it is told for how coarse a picture is, see [`Maker::coarse`].
    each: bool,
    n: i64,
    name: String,
}
// SAFETY: used by one thread at a time, and these do not mind which one.
unsafe impl Send for Maker {}

/// Whether there is no use in trying again.
static NONE: AtomicBool = AtomicBool::new(false);

fn wide((a, b): (u32, u32)) -> u64 {
    u64::from(a) << 32 | u64::from(b)
}

/// All parts of Windows that make H.264: those of chips, or those that need none.
fn all(of_chips: bool) -> Result<Vec<IMFActivate>> {
    let kind = |sub| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: sub };
    let (from, to) = (kind(MFVideoFormat_NV12), kind(MFVideoFormat_H264));
    let which = if of_chips { MFT_ENUM_FLAG_HARDWARE } else { MFT_ENUM_FLAG_SYNCMFT };
    let (mut list, mut n) = (ptr::null_mut(), 0);
    // SAFETY: the list and all on it are ours then.
    unsafe {
        // May be said more than once.
        MFStartup(MF_VERSION, MFSTARTUP_LITE).context("this Windows has no part for video")?;
        MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, which | MFT_ENUM_FLAG_SORTANDFILTER, Some(&from), Some(&to), &mut list, &mut n)?;
        let found = (0..n as usize).filter_map(|i| ptr::read(list.add(i))).collect();
        CoTaskMemFree(Some(list.cast()));
        Ok(found)
    }
}

impl Maker {
    /// The first one that does it well.
    pub fn new(size: (u32, u32)) -> Result<Self> {
        if NONE.load(Relaxed) {
            bail!("no graphics chip does it well enough");
        }
        // Whoever waits for the screen does not wait for a chip that never answers.
        let (tx, rx) = mpsc::channel();
        thread::Builder::new().name("chip".into()).spawn(move || drop(tx.send(all(true).and_then(|a| Self::among(a, size)))))?;
        let r = rx.recv_timeout(ANSWERS).context("it does not answer").flatten();
        if r.is_err() {
            NONE.store(true, Relaxed);
        }
        r
    }

    fn among(all: Vec<IMFActivate>, size: (u32, u32)) -> Result<Self> {
        for a in &all {
            let name = name(a);
            let began = Instant::now();
            for each in [true, false] {
                match Self::open(a, size, name.clone(), each).and_then(|mut m| m.is_good().map(|()| m)) {
                    Ok(m) => {
                        tracing::info!("video is made by {name}, tried in {:?}", began.elapsed());
                        return Ok(m);
                    }
                    Err(e) => tracing::info!("{name} does not make video as it should: {e:#}"),
                }
                // SAFETY: nothing of it is left. It makes another one when it is asked again.
                let _ = unsafe { a.ShutdownObject() };
            }
        }
        bail!("no graphics chip does it, of {}", all.len())
    }

    fn open(a: &IMFActivate, (w, h): (u32, u32), name: String, each: bool) -> Result<Self> {
        // SAFETY: as Windows wants it.
        unsafe {
            let it: IMFTransform = a.ActivateObject()?;
            let alone = it.GetAttributes().is_ok_and(|a| a.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 && a.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1).is_ok());
            let api: ICodecAPI = it.cast()?;
            // Some want to know it before all else, and some only after that.
            settings(&api);
            let form = |sub: &GUID| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, wide((w, h)))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, wide((HZ as u32, 1)))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, wide((1, 1)))?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                // Not for television, as everything would be too pale on a phone.
                t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_sRGB.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                Ok(t)
            };
            let to = form(&MFVideoFormat_H264)?;
            // It wants one, but what counts is how coarse each picture is to be.
            to.SetUINT32(&MF_MT_AVG_BITRATE, 40_000_000)?;
            let mut r = Ok(());
            for profile in [eAVEncH264VProfile_High, eAVEncH264VProfile_Main, eAVEncH264VProfile_Base] {
                to.SetUINT32(&MF_MT_MPEG2_PROFILE, profile.0 as u32)?;
                r = it.SetOutputType(0, &to, 0);
                if r.is_ok() {
                    break;
                }
            }
            r.context("it does not make such video")?;
            it.SetInputType(0, &form(&MFVideoFormat_NV12)?, 0).context("it does not take such pictures")?;
            settings(&api);
            let about = it.GetOutputStreamInfo(0)?;
            it.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            it.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let says = if alone { Some(it.cast()?) } else { None };
            let brings = about.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
            let size = (w as usize, h as usize);
            Ok(Self { it, api, says, told: VecDeque::new(), brings, room: about.cbSize.max(w * h * 3 / 2), size, each, n: 0, name })
        }
    }

    /// Video of a picture, which has to be sent: the next one follows on it.
    pub fn make(&mut self, now: &Planes, key: bool, qp: i32) -> Result<Vec<u8>> {
        ensure!(now.size == self.size, "a picture of another size");
        // SAFETY: as Windows wants it.
        unsafe {
            let sample = self.sample(now)?;
            let coarse = self.coarse(qp);
            let _ = self.api.SetValue(&CODECAPI_AVEncVideoEncodeQP, &VARIANT::from(coarse));
            sample.SetUINT64(&MFSampleExtension_VideoEncodeQP, coarse)?;
            if key {
                self.api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)).context("it cannot begin anew")?;
            }
            self.wait(METransformNeedInput)?;
            self.it.ProcessInput(0, &sample, 0).context("it does not take a picture")?;
            let mut data = self.result()?;
            let kinds = |d: &[u8]| openh264::nal_units(d).filter_map(|n| n.iter().position(|b| *b == 1).and_then(|i| n.get(i + 1))).map(|b| b & 31).collect::<Vec<_>>();
            let has = kinds(&data);
            if key && !has.contains(&5) {
                bail!("a picture does not stand alone");
            }
            if key && !has.contains(&7) {
                let head = self.head()?;
                data.splice(0..0, head);
            }
            Ok(data)
        }
    }

    /// The same for all kinds of pictures, either in a field for each of them or only once.
    fn coarse(&self, qp: i32) -> u64 {
        let qp = qp as u64;
        if self.each { qp | qp << 16 | qp << 32 | qp << 48 } else { qp }
    }

    unsafe fn sample(&mut self, now: &Planes) -> Result<IMFSample> {
        // SAFETY: only as much is written as there is room for.
        unsafe {
            let bright = now.y.len();
            let b = MFCreateMemoryBuffer((bright * 3 / 2) as u32)?;
            let mut at = ptr::null_mut();
            b.Lock(&mut at, None, None)?;
            let (y, colours) = slice::from_raw_parts_mut(at, bright * 3 / 2).split_at_mut(bright);
            y.copy_from_slice(&now.y);
            for ((to, u), v) in colours.chunks_exact_mut(2).zip(&now.u).zip(&now.v) {
                (to[0], to[1]) = (*u, *v);
            }
            b.Unlock()?;
            b.SetCurrentLength((bright * 3 / 2) as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&b)?;
            s.SetSampleTime(self.n * SECOND / HZ)?;
            s.SetSampleDuration(SECOND / HZ)?;
            self.n += 1;
            Ok(s)
        }
    }

    /// Until it says so, if it is one that does.
    fn wait(&mut self, what: MF_EVENT_TYPE) -> Result<()> {
        let Some(says) = &self.says else { return Ok(()) };
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(i) = self.told.iter().position(|t| *t == what) {
                self.told.remove(i);
                return Ok(());
            }
            // SAFETY: does not wait for one, as that may never end.
            match unsafe { says.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(e) => {
                    // SAFETY: only asks.
                    let (kind, how) = unsafe { (e.GetType()?, e.GetStatus()?) };
                    how.ok().context("it failed")?;
                    self.told.push_back(MF_EVENT_TYPE(kind as i32));
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                    if Instant::now() > until {
                        bail!("it does not go on");
                    }
                    thread::sleep(Duration::from_micros(300));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    unsafe fn result(&mut self) -> Result<Vec<u8>> {
        // SAFETY: what it writes to is there until it returns, and given back after that.
        unsafe {
            for _ in 0..3 {
                self.wait(METransformHaveOutput)?;
                let room = if self.brings {
                    None
                } else {
                    let s = MFCreateSample()?;
                    s.AddBuffer(&MFCreateMemoryBuffer(self.room)?)?;
                    Some(s)
                };
                let mut out = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(room), ..Default::default() }];
                let mut status = 0;
                let r = self.it.ProcessOutput(0, &mut out, &mut status);
                let [mut out] = out;
                let (sample, _) = (ManuallyDrop::take(&mut out.pSample), ManuallyDrop::take(&mut out.pEvents));
                match r {
                    Ok(()) => return bytes(&sample.context("nothing came of it")?),
                    // It has thought about it, and wants to be asked once more.
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.it.SetOutputType(0, &self.it.GetOutputAvailableType(0, 0)?, 0)?,
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => bail!("it keeps pictures for later"),
                    Err(e) => return Err(e).context("it does not hand over a picture"),
                }
            }
            bail!("it changes its mind all the time")
        }
    }

    /// What it takes to begin, if it is not in the pictures.
    unsafe fn head(&self) -> Result<Vec<u8>> {
        // SAFETY: as long as it says.
        unsafe {
            let t = self.it.GetOutputCurrentType(0)?;
            let mut b = vec![0; t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).context("it does not say how to begin")? as usize];
            t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut b, None)?;
            Ok(b)
        }
    }

    /// Four pictures, as whoever is at the other end sees them.
    fn is_good(&mut self) -> Result<()> {
        let mut eyes = Decoder::new()?;
        let mut sizes = vec![];
        for (n, (key, qp)) in [(true, 24), (false, 42), (false, 24), (true, 24)].into_iter().enumerate() {
            let now = trial(self.size, n);
            let began = Instant::now();
            let data = self.make(&now, key, qp)?;
            // The first one may take its time.
            if n > 0 && began.elapsed() > SLOW * if n == 1 { 2 } else { 1 } {
                bail!("it takes {:?}", began.elapsed());
            }
            let seen = eyes.decode(&data)?.context("it is not seen at once")?;
            let off = differs(&now, &seen).context("another size came out")?;
            let most = if qp > 30 { 20.0 } else { 8.0 };
            ensure!(off < most, "picture {n} differs by {off:.1}");
            tracing::trace!(n, off, "tried");
            sizes.push(data.len());
        }
        // How coarse it is has to do as it was told, or it would never fit a slow link.
        ensure!(sizes[1] * 3 < sizes[2] * 2, "it does not get coarser: {sizes:?}");
        tracing::debug!("{} was tried, bytes: {sizes:?}", self.name);
        Ok(())
    }
}

fn settings(api: &ICodecAPI) {
    let set = |what: &GUID, to: VARIANT| {
        // SAFETY: it takes it or not.
        let _ = unsafe { api.SetValue(what, &to) }.inspect_err(|e| tracing::trace!("{what:?}: {e}"));
    };
    set(&CODECAPI_AVEncCommonRateControlMode, (eAVEncCommonRateControlMode_Quality.0 as u32).into());
    set(&CODECAPI_AVLowLatencyMode, true.into());
    set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0u32.into());
    // One that stands alone comes when somebody asks for it.
    set(&CODECAPI_AVEncMPVGOPSize, 100_000u32.into());
}

fn name(a: &IMFActivate) -> String {
    let (mut p, mut n) = (windows::core::PWSTR::null(), 0);
    // SAFETY: the text is ours then.
    unsafe {
        if a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut n).is_err() || p.is_null() {
            return "a part without a name".into();
        }
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0.cast_const().cast()));
        s
    }
}

unsafe fn bytes(s: &IMFSample) -> Result<Vec<u8>> {
    // SAFETY: as long as it says, until it is unlocked.
    unsafe {
        let b = s.ConvertToContiguousBuffer()?;
        let (mut at, mut n) = (ptr::null_mut(), 0);
        b.Lock(&mut at, None, Some(&mut n))?;
        let data = if at.is_null() { vec![] } else { slice::from_raw_parts(at, n as usize).to_vec() };
        b.Unlock()?;
        Ok(data)
    }
}

/// Something with edges, colours and small things, that moves on with each `n`.
fn trial((w, h): (usize, usize), n: usize) -> Planes {
    let mut p = Planes::new((w as u32, h as u32));
    for (y, line) in p.y.chunks_exact_mut(w).enumerate() {
        for (x, d) in line.iter_mut().enumerate() {
            let (x, y) = (x + n * 6, y + n * 2);
            *d = if (y / 64) % 2 == 0 { 40 + ((x * 160 / w) % 176) as u8 } else if (x / 3 * 7 + y / 5 * 11) % 4 == 0 { 30 } else { 200 };
        }
    }
    let half = w / 2;
    for (at, (u, v)) in p.u.iter_mut().zip(&mut p.v).enumerate() {
        let (x, y) = (at % half, at / half);
        (*u, *v) = (64 + (x * 128 / half) as u8, 64 + (y * 256 / h) as u8);
    }
    p
}

/// How far they are from each other on average. `None` if they have not the same size.
fn differs(a: &Planes, b: &impl YUVSource) -> Option<f64> {
    let (w, h) = a.size;
    if b.dimensions() != (w, h) {
        return None;
    }
    let of = |a: &[u8], b: &[u8], stride: usize, w: usize| {
        let sum: u64 = a.chunks_exact(w).zip(b.chunks(stride)).map(|(a, b)| a.iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>()).sum();
        sum as f64 / a.len() as f64
    };
    let (y, u, v) = b.strides();
    Some(of(&a.y, b.y(), y, w).max(of(&a.u, b.u(), u, w / 2)).max(of(&a.v, b.v(), v, w / 2)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine without such a chip still has the one of Windows itself, which is told the same.
    #[test]
    fn video_is_made_as_told_or_not_at_all() {
        super::super::super::driver::keep_pictures_whole();
        let found = all(true).unwrap();
        println!("graphics chips that make video: {:?}", found.iter().map(name).collect::<Vec<_>>());
        match Maker::among(found, (1280, 720)) {
            Ok(m) => println!("{} does", m.name),
            Err(e) => println!("{e:#}"),
        }
        let own = all(false).unwrap();
        println!("others: {:?}", own.iter().map(name).collect::<Vec<_>>());
        for (a, each) in own.iter().flat_map(|a| [(a, true), (a, false)]) {
            let r = Maker::open(a, (1280, 720), name(a), each).and_then(|mut m| m.is_good());
            println!("{}, {each}: {r:?}", name(a));
            // SAFETY: nothing of it is left.
            let _ = unsafe { a.ShutdownObject() };
        }
    }

    #[test]
    fn what_is_not_the_same_is_noticed() {
        let mut by = crate::film::Plain::new().unwrap();
        let (one, two) = (trial((640, 480), 0), trial((640, 480), 1));
        let mut eyes = Decoder::new().unwrap();
        let data = by.make(&one, true, 24).unwrap();
        let seen = eyes.decode(&data).unwrap().unwrap();
        let (same, other) = (differs(&one, &seen).unwrap(), differs(&two, &seen).unwrap());
        assert!(same < 8.0 && other > 20.0, "{same} {other}");
        assert!(differs(&trial((320, 240), 0), &seen).is_none());
    }
}
