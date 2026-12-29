//! The camera as Windows wants to have it: an object that makes a source, which has a stream, of
//! which it asks for one picture after the other.

use std::{
    ffi::c_void,
    ptr,
    sync::{Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, E_NOTIMPL, ERROR_SET_NOT_FOUND, S_OK},
        Media::{
            KernelStreaming::{IKsControl, IKsControl_Impl, KSIDENTIFIER, PINNAME_VIDEO_CAPTURE},
            MediaFoundation::*,
        },
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, StructuredStorage::PROPVARIANT},
    },
    core::{BOOL, ComObject, GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR, Ref, Result, implement, w},
};

use crate::{pictures::{self, Pictures}, wire::{HIGH, PICTURE, WIDE}};

/// So many each second.
const PACE: u32 = 30;
const EACH: Duration = Duration::from_nanos(1_000_000_000 / PACE as u64);
/// Whoever has not asked for a picture for that long does not look any more.
const PATIENCE: Duration = Duration::from_secs(3);
const NONE: GUID = GUID::zeroed();

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What Windows does with the camera, for whoever looks for a mistake in it. Only in builds for that:
/// it runs in a service, which has nobody to talk to.
fn trace(what: std::fmt::Arguments) {
    if cfg!(debug_assertions) {
        let to = std::fs::OpenOptions::new().create(true).append(true).open(r"C:\ProgramData\wunoo-camera.log");
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let _ = to.map(|mut f| std::io::Write::write_all(&mut f, format!("{:.3} {what}\n", t.as_secs_f64() % 3600.0).as_bytes()));
    }
}

/// These may be used by any thread, as Windows says of all that belongs to its media.
struct Free<T>(T);

// SAFETY: see above.
unsafe impl<T> Send for Free<T> {}
unsafe impl<T> Sync for Free<T> {}

fn store() -> Result<IMFAttributes> {
    let mut a = None;
    // SAFETY: there is room for one.
    unsafe { MFCreateAttributes(&mut a, 8) }?;
    a.ok_or_else(|| E_NOTIMPL.into())
}

fn video(form: &GUID) -> Result<IMFMediaType> {
    let line = if *form == MFVideoFormat_NV12 { WIDE } else { WIDE * 2 } as u32;
    let bytes = if *form == MFVideoFormat_NV12 { PICTURE * 3 / 4 } else { PICTURE } as u32;
    let two = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
    // SAFETY: plain calls.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, form)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        t.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, two(WIDE as u32, HIGH as u32))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, two(PACE, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, two(1, 1))?;
        t.SetUINT32(&MF_MT_DEFAULT_STRIDE, line)?;
        t.SetUINT32(&MF_MT_SAMPLE_SIZE, bytes)?;
        t.SetUINT32(&MF_MT_AVG_BITRATE, bytes * 8 * PACE)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT601.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    }
}

/// What Windows makes first. It keeps what others have to say about the camera, too.
#[implement(IMFActivate)]
pub struct Activate {
    all: Free<IMFAttributes>,
    source: Mutex<Option<Free<IMFMediaSourceEx>>>,
}

impl Activate {
    pub fn new() -> Result<Self> {
        Ok(Self { all: Free(store()?), source: Mutex::new(None) })
    }
}

impl IMFActivate_Impl for Activate_Impl {
    fn ActivateObject(&self, what: *const GUID, to: *mut *mut c_void) -> Result<()> {
        let mut s = lock(&self.source);
        let source = match &*s {
            Some(s) => s.0.clone(),
            None => s.insert(Free(Source::make(&self.all.0)?)).0.clone(),
        };
        // SAFETY: Windows has room for it there.
        unsafe { source.query(what, to) }.ok()
    }

    fn ShutdownObject(&self) -> Result<()> {
        trace(format_args!("ShutdownObject"));
        if let Some(s) = lock(&self.source).take() {
            // SAFETY: a plain call.
            let _ = unsafe { s.0.Shutdown() };
        }
        Ok(())
    }

    fn DetachObject(&self) -> Result<()> {
        lock(&self.source).take();
        Ok(())
    }
}

/// Hands it on as it came.
macro_rules! same {
    ($me:ident.$f:ident($($a:expr),*)) => {
        // SAFETY: whoever calls has seen to what it takes.
        unsafe { (Interface::vtable(&$me.all.0).$f)(Interface::as_raw(&$me.all.0), $($a),*) }.ok()
    };
}

impl IMFAttributes_Impl for Activate_Impl {
    fn GetItem(&self, k: *const GUID, v: *mut PROPVARIANT) -> Result<()> { same!(self.GetItem(k, v.cast())) }
    fn GetItemType(&self, k: *const GUID) -> Result<MF_ATTRIBUTE_TYPE> { unsafe { self.all.0.GetItemType(k) } }
    fn CompareItem(&self, k: *const GUID, v: *const PROPVARIANT) -> Result<BOOL> { unsafe { self.all.0.CompareItem(k, v) } }
    fn Compare(&self, o: Ref<IMFAttributes>, how: MF_ATTRIBUTES_MATCH_TYPE) -> Result<BOOL> { unsafe { self.all.0.Compare(o.ok()?, how) } }
    fn GetUINT32(&self, k: *const GUID) -> Result<u32> { unsafe { self.all.0.GetUINT32(k) } }
    fn GetUINT64(&self, k: *const GUID) -> Result<u64> { unsafe { self.all.0.GetUINT64(k) } }
    fn GetDouble(&self, k: *const GUID) -> Result<f64> { unsafe { self.all.0.GetDouble(k) } }
    fn GetGUID(&self, k: *const GUID) -> Result<GUID> { unsafe { self.all.0.GetGUID(k) } }
    fn GetStringLength(&self, k: *const GUID) -> Result<u32> { unsafe { self.all.0.GetStringLength(k) } }
    fn GetString(&self, k: *const GUID, to: PWSTR, room: u32, n: *mut u32) -> Result<()> { same!(self.GetString(k, to, room, n)) }
    fn GetAllocatedString(&self, k: *const GUID, to: *mut PWSTR, n: *mut u32) -> Result<()> { same!(self.GetAllocatedString(k, to, n)) }
    fn GetBlobSize(&self, k: *const GUID) -> Result<u32> { unsafe { self.all.0.GetBlobSize(k) } }
    fn GetBlob(&self, k: *const GUID, to: *mut u8, room: u32, n: *mut u32) -> Result<()> { same!(self.GetBlob(k, to, room, n)) }
    fn GetAllocatedBlob(&self, k: *const GUID, to: *mut *mut u8, n: *mut u32) -> Result<()> { same!(self.GetAllocatedBlob(k, to, n)) }
    fn GetUnknown(&self, k: *const GUID, what: *const GUID, to: *mut *mut c_void) -> Result<()> { same!(self.GetUnknown(k, what, to)) }
    fn SetItem(&self, k: *const GUID, v: *const PROPVARIANT) -> Result<()> { same!(self.SetItem(k, v.cast())) }
    fn DeleteItem(&self, k: *const GUID) -> Result<()> { unsafe { self.all.0.DeleteItem(k) } }
    fn DeleteAllItems(&self) -> Result<()> { unsafe { self.all.0.DeleteAllItems() } }
    fn SetUINT32(&self, k: *const GUID, v: u32) -> Result<()> { unsafe { self.all.0.SetUINT32(k, v) } }
    fn SetUINT64(&self, k: *const GUID, v: u64) -> Result<()> { unsafe { self.all.0.SetUINT64(k, v) } }
    fn SetDouble(&self, k: *const GUID, v: f64) -> Result<()> { unsafe { self.all.0.SetDouble(k, v) } }
    fn SetGUID(&self, k: *const GUID, v: *const GUID) -> Result<()> { unsafe { self.all.0.SetGUID(k, v) } }
    fn SetString(&self, k: *const GUID, v: &PCWSTR) -> Result<()> { unsafe { self.all.0.SetString(k, *v) } }
    fn SetBlob(&self, k: *const GUID, v: *const u8, n: u32) -> Result<()> { same!(self.SetBlob(k, v, n)) }
    fn SetUnknown(&self, k: *const GUID, v: Ref<IUnknown>) -> Result<()> { unsafe { self.all.0.SetUnknown(k, v.as_ref()) } }
    fn LockStore(&self) -> Result<()> { unsafe { self.all.0.LockStore() } }
    fn UnlockStore(&self) -> Result<()> { unsafe { self.all.0.UnlockStore() } }
    fn GetCount(&self) -> Result<u32> { unsafe { self.all.0.GetCount() } }
    fn GetItemByIndex(&self, i: u32, k: *mut GUID, v: *mut PROPVARIANT) -> Result<()> { same!(self.GetItemByIndex(i, k, v.cast())) }
    fn CopyAllItems(&self, to: Ref<IMFAttributes>) -> Result<()> { unsafe { self.all.0.CopyAllItems(to.ok()?) } }
}

/// The camera itself.
#[implement(IMFMediaSourceEx, IMFGetService, IKsControl)]
struct Source {
    news: Free<IMFMediaEventQueue>,
    all: Free<IMFAttributes>,
    what: Free<IMFPresentationDescriptor>,
    stream: Mutex<Option<ComObject<Stream>>>,
    /// Windows wants to know whether the stream is new.
    known: Mutex<bool>,
}

impl Source {
    fn make(given: &IMFAttributes) -> Result<IMFMediaSourceEx> {
        let all = store()?;
        // SAFETY: plain calls.
        unsafe {
            given.CopyAllItems(&all)?;
            let profiles = MFCreateSensorProfileCollection()?;
            let p = MFCreateSensorProfile(&KSCAMERAPROFILE_LEGACY, 0, PCWSTR::null())?;
            p.AddProfileFilter(0, w!("((RES==;FRT<=30,1;SUT==))"))?;
            profiles.AddProfile(&p)?;
            all.SetUnknown(&MF_DEVICEMFT_SENSORPROFILE_COLLECTION, &profiles)?;

            let stream = Stream::new()?;
            let what = MFCreatePresentationDescriptor(Some(&[Some(stream.about.0.clone())]))?;
            what.SelectStream(0)?;
            let me = ComObject::new(Self {
                news: Free(MFCreateEventQueue()?),
                all: Free(all),
                what: Free(what),
                stream: Mutex::new(Some(stream.clone())),
                known: Mutex::new(false),
            });
            let me: IMFMediaSourceEx = me.to_interface();
            // Each knows the other until the end, see `Shutdown`.
            *lock(&stream.of) = Some(Free(me.cast()?));
            Ok(me)
        }
    }

    fn stream(&self) -> Result<ComObject<Stream>> {
        lock(&self.stream).clone().ok_or_else(|| MF_E_SHUTDOWN.into())
    }
}

/// `KSCAMERAPROFILE_Legacy`: nothing special.
const KSCAMERAPROFILE_LEGACY: GUID = GUID::from_u128(0xb4894d81_62b7_4eec_8740_80658c4a9d3e);

impl IMFMediaEventGenerator_Impl for Source_Impl {
    fn GetEvent(&self, how: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> { unsafe { self.news.0.GetEvent(how.0) } }
    fn BeginGetEvent(&self, to: Ref<IMFAsyncCallback>, with: Ref<IUnknown>) -> Result<()> { unsafe { self.news.0.BeginGetEvent(to.as_ref(), with.as_ref()) } }
    fn EndGetEvent(&self, r: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> { unsafe { self.news.0.EndGetEvent(r.as_ref()) } }
    fn QueueEvent(&self, what: u32, kind: *const GUID, is: HRESULT, v: *const PROPVARIANT) -> Result<()> { unsafe { self.news.0.QueueEventParamVar(what, kind, is, v) } }
}

impl IMFMediaSource_Impl for Source_Impl {
    fn GetCharacteristics(&self) -> Result<u32> {
        self.stream()?;
        Ok(MFMEDIASOURCE_IS_LIVE.0 as u32)
    }

    fn CreatePresentationDescriptor(&self) -> Result<IMFPresentationDescriptor> {
        self.stream()?;
        // SAFETY: a plain call.
        unsafe { self.what.0.Clone() }
    }

    fn Start(&self, how: Ref<IMFPresentationDescriptor>, time: *const GUID, _: *const PROPVARIANT) -> Result<()> {
        let (how, stream) = (how.ok()?, self.stream()?);
        // SAFETY: what is given lives until the end of each call.
        unsafe {
            if !time.is_null() && *time != NONE {
                return Err(MF_E_UNSUPPORTED_TIME_FORMAT.into());
            }
            let (mut chosen, mut about) = (BOOL(0), None);
            how.GetStreamDescriptorByIndex(0, &mut chosen, &mut about)?;
            let now = PROPVARIANT::from(MFGetSystemTime());
            if chosen.as_bool() {
                let form = about.ok_or(E_INVALIDARG)?.GetMediaTypeHandler()?.GetCurrentMediaType()?;
                let met = if std::mem::replace(&mut *lock(&self.known), true) { MEUpdatedStream } else { MENewStream };
                let s: IUnknown = stream.to_interface::<IMFMediaStream2>().cast()?;
                self.news.0.QueueEventParamUnk(met.0 as u32, &NONE, S_OK, &s)?;
                stream.start(&form.GetGUID(&MF_MT_SUBTYPE)?, &now)?;
            } else {
                stream.stop(true);
            }
            self.news.0.QueueEventParamVar(MESourceStarted.0 as u32, &NONE, S_OK, &now)
        }
    }

    fn Stop(&self) -> Result<()> {
        trace(format_args!("Stop"));
        self.stream()?.stop(true);
        // SAFETY: a plain call.
        unsafe { self.news.0.QueueEventParamVar(MESourceStopped.0 as u32, &NONE, S_OK, &PROPVARIANT::from(MFGetSystemTime())) }
    }

    fn Pause(&self) -> Result<()> {
        trace(format_args!("Pause"));
        // What is seen now cannot wait.
        Err(MF_E_INVALID_STATE_TRANSITION.into())
    }

    fn Shutdown(&self) -> Result<()> {
        trace(format_args!("Shutdown"));
        let s = lock(&self.stream).take().ok_or(MF_E_SHUTDOWN)?;
        s.stop(false);
        lock(&s.of).take();
        // SAFETY: plain calls.
        unsafe {
            let _ = s.news.0.Shutdown();
            self.news.0.Shutdown()
        }
    }
}

impl IMFMediaSourceEx_Impl for Source_Impl {
    fn GetSourceAttributes(&self) -> Result<IMFAttributes> {
        self.stream()?;
        Ok(self.all.0.clone())
    }

    fn GetStreamAttributes(&self, which: u32) -> Result<IMFAttributes> {
        if which == 0 { Ok(self.stream()?.all.0.clone()) } else { Err(MF_E_INVALIDSTREAMNUMBER.into()) }
    }

    fn SetD3DManager(&self, _: Ref<IUnknown>) -> Result<()> {
        // Its pictures are not on a graphics chip.
        Ok(())
    }
}

impl IMFGetService_Impl for Source_Impl {
    fn GetService(&self, _: *const GUID, _: *const GUID, to: *mut *mut c_void) -> Result<()> {
        if !to.is_null() {
            // SAFETY: Windows has room for it there.
            unsafe { *to = ptr::null_mut() };
        }
        Err(MF_E_UNSUPPORTED_SERVICE.into())
    }
}

/// There is nothing to be set, such as how bright it is.
impl IKsControl_Impl for Source_Impl {
    fn KsProperty(&self, _: *const KSIDENTIFIER, _: u32, _: *mut c_void, _: u32, _: *mut u32) -> Result<()> { Err(ERROR_SET_NOT_FOUND.into()) }
    fn KsMethod(&self, _: *const KSIDENTIFIER, _: u32, _: *mut c_void, _: u32, _: *mut u32) -> Result<()> { Err(ERROR_SET_NOT_FOUND.into()) }
    fn KsEvent(&self, _: *const KSIDENTIFIER, _: u32, _: *mut c_void, _: u32, _: *mut u32) -> Result<()> { Err(ERROR_SET_NOT_FOUND.into()) }
}

/// What it sees.
#[implement(IMFMediaStream2)]
struct Stream {
    news: Free<IMFMediaEventQueue>,
    all: Free<IMFAttributes>,
    about: Free<IMFStreamDescriptor>,
    of: Mutex<Option<Free<IMFMediaSource>>>,
    /// Takes what Windows wants to have back with each picture. There while somebody looks.
    wants: Mutex<Option<mpsc::Sender<Free<Option<IUnknown>>>>>,
    state: Mutex<MF_STREAM_STATE>,
}

impl Stream {
    fn new() -> Result<ComObject<Self>> {
        let all = store()?;
        // SAFETY: plain calls.
        unsafe {
            all.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &PINNAME_VIDEO_CAPTURE)?;
            all.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, 0)?;
            all.SetUINT32(&MF_DEVICESTREAM_FRAMESERVER_SHARED, 1)?;
            all.SetUINT32(&MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES, MFFrameSourceTypes_Color.0 as u32)?;
            let forms = [Some(video(&MFVideoFormat_NV12)?), Some(video(&MFVideoFormat_YUY2)?)];
            let about = MFCreateStreamDescriptor(0, &forms)?;
            about.GetMediaTypeHandler()?.SetCurrentMediaType(forms[0].as_ref())?;
            all.CopyAllItems(&about.cast::<IMFAttributes>()?)?;
            Ok(ComObject::new(Self {
                news: Free(MFCreateEventQueue()?),
                all: Free(all),
                about: Free(about),
                of: Mutex::new(None),
                wants: Mutex::new(None),
                state: Mutex::new(MF_STREAM_STATE_STOPPED),
            }))
        }
    }

    fn start(&self, form: &GUID, now: &PROPVARIANT) -> Result<()> {
        let two = match *form {
            f if f == MFVideoFormat_NV12 => true,
            f if f == MFVideoFormat_YUY2 => false,
            _ => return Err(MF_E_INVALIDMEDIATYPE.into()),
        };
        let (tx, rx) = mpsc::channel();
        let news = Free(self.news.0.clone());
        let pictures = Pictures::new()?;
        thread::Builder::new().name("wunoo camera".into()).spawn(move || hand_on(&rx, pictures, two, &news)).map_err(windows::core::Error::from)?;
        *lock(&self.wants) = Some(tx);
        *lock(&self.state) = MF_STREAM_STATE_RUNNING;
        // SAFETY: a plain call.
        unsafe { self.news.0.QueueEventParamVar(MEStreamStarted.0 as u32, &NONE, S_OK, now) }
    }

    fn stop(&self, tell: bool) {
        // That thread ends then, and lets go of the pipe.
        let ran = lock(&self.wants).take().is_some();
        *lock(&self.state) = MF_STREAM_STATE_STOPPED;
        if ran && tell {
            // SAFETY: a plain call.
            let _ = unsafe { self.news.0.QueueEventParamVar(MEStreamStopped.0 as u32, &NONE, S_OK, &PROPVARIANT::default()) };
        }
    }
}

/// One picture for each that is asked for, but no more in a second than a camera has.
fn hand_on(wants: &mpsc::Receiver<Free<Option<IUnknown>>>, from: Pictures, two: bool, to: &Free<IMFMediaEventQueue>) {
    // SAFETY: once in this thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut next = Instant::now();
    let mut from = Some(from);
    let mut n = 0u32;
    trace(format_args!("pictures begin"));
    loop {
        let token = match wants.recv_timeout(PATIENCE) {
            Ok(t) => t,
            Err(mpsc::RecvTimeoutError::Disconnected) => return trace(format_args!("pictures end after {n}")),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Windows may keep a camera running for somebody who has gone. No phone is to go on for that.
                if from.take().is_some() {
                    trace(format_args!("nobody asks any more, after {n}"));
                }
                continue;
            }
        };
        if from.is_none() {
            trace(format_args!("somebody asks again"));
            from = Pictures::new().ok();
        }
        n += 1;
        if n.is_multiple_of(150) {
            trace(format_args!("{n} pictures"));
        }
        let Some(from) = &from else { continue };
        let now = Instant::now();
        match next.checked_duration_since(now) {
            Some(rest) => thread::sleep(rest),
            // Nobody has asked for a while. What was missed is not made up for.
            None if now > next + EACH * 3 => next = now,
            None => {}
        }
        next += EACH;
        let r = picture(from, two).and_then(|s| {
            // SAFETY: plain calls.
            unsafe {
                if let Some(t) = &token.0 {
                    s.SetUnknown(&MFSampleExtension_Token, t)?;
                }
                to.0.QueueEventParamUnk(MEMediaSample.0 as u32, &NONE, S_OK, &s)
            }
        });
        if r.is_err_and(|e| e.code() == MF_E_SHUTDOWN) {
            return;
        }
    }
}

fn picture(from: &Pictures, two: bool) -> Result<IMFSample> {
    let form = if two { MFVideoFormat_NV12 } else { MFVideoFormat_YUY2 };
    // SAFETY: only as much is written as there is room for, while it is locked.
    unsafe {
        let b = MFCreate2DMediaBuffer(WIDE as u32, HIGH as u32, form.data1, false)?;
        let flat: IMF2DBuffer2 = b.cast()?;
        let (mut first, mut line, mut start, mut room) = (ptr::null_mut(), 0, ptr::null_mut(), 0);
        flat.Lock2DSize(MF2DBuffer_LockFlags_Write, &mut first, &mut line, &mut start, &mut room)?;
        let (stride, room) = (line as usize, room as usize);
        let rows = if two { HIGH * 3 / 2 } else { HIGH };
        if line > 0 && first == start && stride * rows <= room && stride >= if two { WIDE } else { WIDE * 2 } {
            let to = std::slice::from_raw_parts_mut(first, stride * rows);
            from.see(|p| if two { pictures::nv12(p, to, stride) } else { pictures::yuy2(p, to, stride) });
        }
        flat.Unlock2D()?;
        b.SetCurrentLength(flat.GetContiguousLength()?)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&b)?;
        s.SetSampleTime(MFGetSystemTime())?;
        s.SetSampleDuration((EACH.as_nanos() / 100) as i64)?;
        Ok(s)
    }
}

impl IMFMediaEventGenerator_Impl for Stream_Impl {
    fn GetEvent(&self, how: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> { unsafe { self.news.0.GetEvent(how.0) } }
    fn BeginGetEvent(&self, to: Ref<IMFAsyncCallback>, with: Ref<IUnknown>) -> Result<()> { unsafe { self.news.0.BeginGetEvent(to.as_ref(), with.as_ref()) } }
    fn EndGetEvent(&self, r: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> { unsafe { self.news.0.EndGetEvent(r.as_ref()) } }
    fn QueueEvent(&self, what: u32, kind: *const GUID, is: HRESULT, v: *const PROPVARIANT) -> Result<()> { unsafe { self.news.0.QueueEventParamVar(what, kind, is, v) } }
}

impl IMFMediaStream_Impl for Stream_Impl {
    fn GetMediaSource(&self) -> Result<IMFMediaSource> {
        lock(&self.of).as_ref().map(|s| s.0.clone()).ok_or_else(|| MF_E_SHUTDOWN.into())
    }

    fn GetStreamDescriptor(&self) -> Result<IMFStreamDescriptor> {
        Ok(self.about.0.clone())
    }

    fn RequestSample(&self, token: Ref<IUnknown>) -> Result<()> {
        let w = lock(&self.wants);
        w.as_ref().and_then(|w| w.send(Free(token.cloned())).ok()).ok_or_else(|| MF_E_INVALIDREQUEST.into())
    }
}

impl IMFMediaStream2_Impl for Stream_Impl {
    fn SetStreamState(&self, to: MF_STREAM_STATE) -> Result<()> {
        // Only the source begins and ends it.
        if *lock(&self.state) == to { Ok(()) } else { Err(MF_E_INVALID_STATE_TRANSITION.into()) }
    }

    fn GetStreamState(&self) -> Result<MF_STREAM_STATE> {
        Ok(*lock(&self.state))
    }
}

#[cfg(test)]
mod tests {
    use std::{fs::File, io::Write, os::windows::io::FromRawHandle};

    use windows::Win32::{
        Storage::FileSystem::PIPE_ACCESS_OUTBOUND,
        System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE},
    };

    use super::*;
    use crate::wire::{HELLO, PIPE};

    fn read(from: &IMFSourceReader) -> Vec<u8> {
        loop {
            let (mut flags, mut s) = (0, None);
            unsafe { from.ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0, None, Some(&mut flags), None, Some(&mut s)) }.unwrap();
            assert_eq!(flags & MF_SOURCE_READERF_ERROR.0 as u32, 0);
            let Some(s) = s else { continue };
            unsafe {
                let b = s.ConvertToContiguousBuffer().unwrap();
                let (mut p, mut n) = (ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n)).unwrap();
                let all = std::slice::from_raw_parts(p, n as usize).to_vec();
                b.Unlock().unwrap();
                return all;
            }
        }
    }

    /// As the service of Windows does it, but here.
    #[test]
    fn what_wunoo_shows_is_seen() {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
            let name = windows::core::HSTRING::from(PIPE);
            let h = CreateNamedPipeW(&name, PIPE_ACCESS_OUTBOUND, PIPE_TYPE_BYTE, 1, PICTURE as u32, 0, 0, None);
            assert!(!h.is_invalid());
            let wunoo = thread::spawn({
                let h = Free(h);
                move || {
                    let h = h;
                    let _ = ConnectNamedPipe(h.0, None);
                    let mut to = File::from_raw_handle(h.0.0);
                    to.write_all(&HELLO).unwrap();
                    let mut n = 0;
                    // Until nobody looks any more.
                    while to.write_all(&[180, 90, 180, 200].repeat(PICTURE / 4)).is_ok() {
                        n += 1;
                        thread::sleep(Duration::from_millis(50));
                    }
                    n
                }
            });
            let a: IMFActivate = Activate::new().unwrap().into();
            let s: IMFMediaSource = a.ActivateObject().unwrap();
            let r = MFCreateSourceReaderFromMediaSource(&s, None).unwrap();
            for (form, much) in [(MFVideoFormat_NV12, PICTURE * 3 / 4), (MFVideoFormat_YUY2, PICTURE)] {
                r.SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &video(&form).unwrap()).unwrap();
                if form != MFVideoFormat_NV12 {
                    // A second one would need a second pipe.
                    break;
                }
                let begin = Instant::now();
                assert_eq!(read(&r).len(), much);
                while read(&r)[..2] != [180, 180] {
                    assert!(begin.elapsed() < Duration::from_secs(5), "only black");
                }
                println!("there after {:?}", begin.elapsed());
                let p = read(&r);
                assert_eq!(p[WIDE * HIGH..][..4], [90, 200, 90, 200]);
                let begin = Instant::now();
                (0..30).for_each(|_| drop(read(&r)));
                println!("30 of them in {:?}", begin.elapsed());
                assert!(begin.elapsed() > Duration::from_millis(900) && begin.elapsed() < Duration::from_millis(1500));
            }
            drop(r);
            let _ = s.Shutdown();
            assert!(wunoo.join().unwrap() > 10);
        }
    }
}
