//! Pictures of one monitor, as the Mac hands them out: with the right size and the right colours for video,
//! which its graphics chip sees to.

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    slice,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use objc2_core_foundation::{CFDictionary, CFString, CFType, CGRect};
use objc2_core_graphics::{CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_screen_capture_kit::{SCStreamConfiguration, SCStreamOutputType};
use parking_lot::{Condvar, Mutex};

use super::{Film, stream::Stream};
use crate::{film::{Area, News, Planes, Source, fit}, system::input};

/// Monitors may be changed.
const LOOK_ANYWAY: Duration = Duration::from_millis(500);
/// So long the first picture may take. After that all begins again, so it has to be enough for a slow Mac,
/// or nothing would ever be seen of it.
const TO_BEGIN: Duration = Duration::from_secs(6);
/// How bright each dot is, and two colours for every four of them.
const KIND: u32 = u32::from_be_bytes(*b"420v");

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferGetImageBuffer(of: *const CMSampleBuffer) -> *mut c_void;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVPixelBufferLockBaseAddress(p: *mut c_void, how: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(p: *mut c_void, how: u64) -> i32;
    static kCVPixelBufferIOSurfacePropertiesKey: &'static CFString;
    fn CVPixelBufferCreate(with: *const c_void, w: usize, h: usize, kind: u32, how: *const CFDictionary<CFString, CFType>, to: *mut *mut c_void) -> i32;
    fn CVPixelBufferGetWidth(p: *mut c_void) -> usize;
    fn CVPixelBufferGetHeight(p: *mut c_void) -> usize;
    fn CVPixelBufferGetPlaneCount(p: *mut c_void) -> usize;
    fn CVPixelBufferGetBaseAddressOfPlane(p: *mut c_void, n: usize) -> *const u8;
    fn CVPixelBufferGetBytesPerRowOfPlane(p: *mut c_void, n: usize) -> usize;
    fn CVPixelBufferGetHeightOfPlane(p: *mut c_void, n: usize) -> usize;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRetain(it: *const c_void) -> *const c_void;
    fn CFRelease(it: *const c_void);
}

/// A picture as the Mac has it, which stays there until nobody has it any more.
pub struct Pixels(NonNull<c_void>);
// SAFETY: only read, from any thread.
unsafe impl Send for Pixels {}

impl Clone for Pixels {
    fn clone(&self) -> Self {
        // SAFETY: it is there, and one more has it now.
        unsafe { CFRetain(self.0.as_ptr()) };
        Self(self.0)
    }
}

impl Drop for Pixels {
    fn drop(&mut self) {
        // SAFETY: one less has it.
        unsafe { CFRelease(self.0.as_ptr()) };
    }
}

impl Pixels {
    /// None if there is none, as when nothing has changed.
    fn from(of: &CMSampleBuffer) -> Option<Self> {
        // SAFETY: only asks, and it belongs to the other one until one more has it.
        unsafe {
            let p = NonNull::new(CMSampleBufferGetImageBuffer(of)).filter(|p| CVPixelBufferGetPlaneCount(p.as_ptr()) == 2)?;
            CFRetain(p.as_ptr());
            Some(Self(p))
        }
    }

    /// The same as this, for the graphics chip.
    pub fn of(p: &Planes) -> Result<Self> {
        let (w, h) = p.size;
        let none = CFDictionary::<CFString, CFType>::empty();
        // SAFETY: it is written to while it is held, and only as far as it goes.
        unsafe {
            let how = CFDictionary::<CFString, CFType>::from_slices(&[kCVPixelBufferIOSurfacePropertiesKey], &[&*none]);
            let mut to = ptr::null_mut();
            let r = CVPixelBufferCreate(ptr::null(), w, h, KIND, &*how, &mut to);
            let it = Self(NonNull::new(to).filter(|_| r == 0).context("no room for a picture")?);
            ensure!(CVPixelBufferLockBaseAddress(to, 0) == 0, "it cannot be written to");
            let line = |n: usize, y: usize| CVPixelBufferGetBaseAddressOfPlane(to, n).cast_mut().add(y * CVPixelBufferGetBytesPerRowOfPlane(to, n));
            for (y, from) in p.y.chunks_exact(w).enumerate() {
                slice::from_raw_parts_mut(line(0, y), w).copy_from_slice(from);
            }
            for (y, (u, v)) in p.u.chunks_exact(w / 2).zip(p.v.chunks_exact(w / 2)).enumerate() {
                let to = slice::from_raw_parts_mut(line(1, y), w);
                for (two, (u, v)) in to.chunks_exact_mut(2).zip(u.iter().zip(v)) {
                    two.copy_from_slice(&[*u, *v]);
                }
            }
            CVPixelBufferUnlockBaseAddress(to, 0);
            Ok(it)
        }
    }

    pub fn as_ptr(&self) -> *mut c_void {
        self.0.as_ptr()
    }

    pub fn size(&self) -> (usize, usize) {
        // SAFETY: only asks.
        unsafe { (CVPixelBufferGetWidth(self.as_ptr()), CVPixelBufferGetHeight(self.as_ptr())) }
    }

    /// How bright its dots are, then the two colours in turns, each with the length of its lines.
    pub fn read<T>(&self, with: impl FnOnce([(&[u8], usize); 2]) -> T) -> Result<T> {
        let p = self.as_ptr();
        // SAFETY: it is only read while it is held. 1: only to read.
        unsafe {
            ensure!(CVPixelBufferLockBaseAddress(p, 1) == 0, "a picture cannot be read");
            let done = with([0, 1].map(|n| {
                let line = CVPixelBufferGetBytesPerRowOfPlane(p, n);
                (slice::from_raw_parts(CVPixelBufferGetBaseAddressOfPlane(p, n), line * CVPixelBufferGetHeightOfPlane(p, n)), line)
            }));
            CVPixelBufferUnlockBaseAddress(p, 1);
            Ok(done)
        }
    }
}

/// A picture, for as long as no other one is taken.
pub struct Taken<'a>(pub &'a Pixels);

#[derive(Default)]
struct Latest {
    picture: Option<Pixels>,
    /// It was not taken yet.
    new: bool,
    /// Why there are no more.
    over: Option<String>,
}

type Shared = Arc<(Mutex<Latest>, Condvar)>;

pub struct Grabber {
    monitor: CGDirectDisplayID,
    area: Area,
    dots: (u32, u32),
    latest: Shared,
    /// The one that was taken last.
    now: Option<Pixels>,
    begun: bool,
    looked: Instant,
    _stream: Stream,
}

/// Where it is, and how many dots it really has: more than one for each that programs know.
fn about(monitor: CGDirectDisplayID) -> Option<(Area, (u32, u32))> {
    let CGRect { origin, size } = CGDisplayBounds(monitor);
    let mode = CGDisplayCopyDisplayMode(monitor)?;
    let dots = (CGDisplayMode::pixel_width(Some(&mode)) as u32, CGDisplayMode::pixel_height(Some(&mode)) as u32);
    (size.width >= 1.0 && size.height >= 1.0 && dots.0 > 1 && dots.1 > 1).then_some(((origin.x as i16, origin.y as i16, size.width as u16, size.height as u16), dots))
}

impl Grabber {
    /// Of the monitor with the pointer on it: that is where the user is.
    pub fn new() -> Result<Self> {
        let monitor = input::monitor()?;
        let (area, dots) = about(monitor).context("This computer has no monitor")?;
        let (w, h) = fit(dots);
        // SAFETY: only numbers.
        let how = unsafe {
            let c = SCStreamConfiguration::new();
            c.setWidth(w as usize);
            c.setHeight(h as usize);
            c.setPixelFormat(KIND);
            c.setColorMatrix(objc2_core_graphics::kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
            // Up to sixty a second.
            c.setMinimumFrameInterval(CMTime { value: 1, timescale: 60, flags: CMTimeFlags::Valid, epoch: 0 });
            // The Mac has so many of them, and some are in use here.
            c.setQueueDepth(6);
            c.setShowsCursor(false);
            c
        };
        let latest = Shared::default();
        let (to, end) = (latest.clone(), latest.clone());
        let came = Box::new(move |b: &CMSampleBuffer| {
            if let Some(p) = Pixels::from(b) {
                let mut l = to.0.lock();
                (l.picture, l.new) = (Some(p), true);
                to.1.notify_all();
            }
        });
        let over = move |why| {
            end.0.lock().over = Some(why);
            end.1.notify_all();
        };
        let stream = Stream::open(monitor, &how, SCStreamOutputType::Screen, came, over)?;
        Ok(Self { monitor, area, dots, latest, now: None, begun: false, looked: Instant::now(), _stream: stream })
    }
}

impl Source for Grabber {
    fn area(&self) -> Area {
        self.area
    }

    fn dots(&self) -> (u32, u32) {
        self.dots
    }

    fn anew(self) -> Result<Self> {
        // While monitors change there may be none for a moment.
        drop(self);
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            match Self::new() {
                Err(_) if Instant::now() < until => thread::sleep(Duration::from_millis(200)),
                r => return r,
            }
        }
    }

    fn work_for(&mut self, _: &Film, size: (u32, u32)) -> Result<()> {
        ensure!(size == self.dots, "it is made for another size");
        Ok(())
    }

    fn changed(&mut self, wait: Duration) -> Result<News> {
        if self.looked.elapsed() >= LOOK_ANYWAY {
            self.looked = Instant::now();
            match about(self.monitor) {
                Some((a, d)) if d == self.dots && (a.2, a.3) == (self.area.2, self.area.3) => self.area = a,
                _ => return Ok(News::Resized),
            }
        }
        let mut l = self.latest.0.lock();
        if !l.new && l.over.is_none() {
            self.latest.1.wait_for(&mut l, wait);
        }
        if let Some(why) = l.over.take() {
            tracing::info!("pictures of the screen begin again: {why}");
            return Ok(News::Resized);
        }
        Ok(if l.new { News::Drawn } else { News::Nothing })
    }

    fn take(&mut self) -> Result<Option<Taken<'_>>> {
        let until = Instant::now() + TO_BEGIN;
        let mut l = self.latest.0.lock();
        while !self.begun && !l.new {
            if l.over.is_some() || self.latest.1.wait_until(&mut l, until).timed_out() {
                return Ok(None);
            }
        }
        if std::mem::take(&mut l.new) {
            self.now = l.picture.take();
        }
        self.begun = true;
        Ok(self.now.as_ref().map(Taken))
    }
}
