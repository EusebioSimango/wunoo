//! Pictures of one monitor, as the Mac hands them out: with the right size and the right colours for video,
//! which its graphics chip sees to.

use std::{
    ffi::c_void,
    slice,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use objc2_core_foundation::CGRect;
use objc2_core_graphics::{CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_screen_capture_kit::{SCStreamConfiguration, SCStreamOutputType};
use parking_lot::{Condvar, Mutex};

use super::{Film, stream::Stream};
use crate::{film::{Area, News, Source, fit}, system::input};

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
    fn CVPixelBufferGetPlaneCount(p: *mut c_void) -> usize;
    fn CVPixelBufferGetBaseAddressOfPlane(p: *mut c_void, n: usize) -> *const u8;
    fn CVPixelBufferGetBytesPerRowOfPlane(p: *mut c_void, n: usize) -> usize;
    fn CVPixelBufferGetHeightOfPlane(p: *mut c_void, n: usize) -> usize;
}

/// A picture, for as long as no other one is taken.
pub struct Taken<'a>(pub &'a Kept);

/// How bright its dots are, then the two colours in turns, each with the length of its lines.
#[derive(Default)]
pub struct Kept([(Vec<u8>, usize); 2]);

impl Kept {
    pub fn planes(&self) -> [(&[u8], usize); 2] {
        [0, 1].map(|i| (&self.0[i].0[..], self.0[i].1))
    }

    /// Keeps a picture of the Mac. False if it has none, as when nothing has changed.
    fn keep(&mut self, of: &CMSampleBuffer) -> bool {
        // SAFETY: it is only read while it is held.
        unsafe {
            let p = CMSampleBufferGetImageBuffer(of);
            // 1: only to read.
            if p.is_null() || CVPixelBufferGetPlaneCount(p) != 2 || CVPixelBufferLockBaseAddress(p, 1) != 0 {
                return false;
            }
            for (n, (to, line)) in self.0.iter_mut().enumerate() {
                *line = CVPixelBufferGetBytesPerRowOfPlane(p, n);
                to.clear();
                to.extend_from_slice(slice::from_raw_parts(CVPixelBufferGetBaseAddressOfPlane(p, n), *line * CVPixelBufferGetHeightOfPlane(p, n)));
            }
            CVPixelBufferUnlockBaseAddress(p, 1);
        }
        true
    }
}

#[derive(Default)]
struct Latest {
    picture: Kept,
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
    now: Kept,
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
            c.setQueueDepth(4);
            c.setShowsCursor(false);
            c
        };
        let latest = Shared::default();
        let (to, end) = (latest.clone(), latest.clone());
        let came = Box::new(move |b: &CMSampleBuffer| {
            let mut l = to.0.lock();
            if l.picture.keep(b) {
                l.new = true;
                to.1.notify_all();
            }
        });
        let over = move |why| {
            end.0.lock().over = Some(why);
            end.1.notify_all();
        };
        let stream = Stream::open(monitor, &how, SCStreamOutputType::Screen, came, over)?;
        Ok(Self { monitor, area, dots, latest, now: Kept::default(), begun: false, looked: Instant::now(), _stream: stream })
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
            std::mem::swap(&mut l.picture, &mut self.now);
        }
        self.begun = true;
        Ok(Some(Taken(&self.now)))
    }
}
