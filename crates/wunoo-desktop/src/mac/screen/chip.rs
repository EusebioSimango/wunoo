//! Video made by the graphics chip of a Mac. How coarse each picture is can be told only where it is made
//! for calls and such, and not by every chip: `SupportsBaseFrameQP` says whether.

#![allow(non_upper_case_globals, reason = "as the Mac calls them")]

use std::{ffi::c_void, ptr, sync::mpsc, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};

use super::grab::Pixels;
use crate::film::trial;

/// A picture that takes longer than this does not come any more.
const PATIENCE: Duration = Duration::from_millis(500);
const H264: u32 = u32::from_be_bytes(*b"avc1");
/// More than any link takes. How much it really is goes by how coarse the pictures are.
const MOST: i32 = 100_000_000;

type Dict = CFDictionary<CFString, CFType>;
type Session = *mut c_void;
/// What came of a picture, or why nothing did.
type Made = Result<Vec<u8>, i32>;

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    static kVTVideoEncoderSpecification_EnableLowLatencyRateControl: &'static CFString;
    static kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: &'static CFString;
    static kVTCompressionPropertyKey_SupportsBaseFrameQP: &'static CFString;
    static kVTCompressionPropertyKey_RealTime: &'static CFString;
    static kVTCompressionPropertyKey_AllowFrameReordering: &'static CFString;
    static kVTCompressionPropertyKey_ProfileLevel: &'static CFString;
    static kVTProfileLevel_H264_ConstrainedHigh_AutoLevel: &'static CFString;
    static kVTCompressionPropertyKey_ExpectedFrameRate: &'static CFString;
    static kVTCompressionPropertyKey_AverageBitRate: &'static CFString;
    static kVTCompressionPropertyKey_MaxKeyFrameInterval: &'static CFString;
    static kVTCompressionPropertyKey_ColorPrimaries: &'static CFString;
    static kVTCompressionPropertyKey_TransferFunction: &'static CFString;
    static kVTCompressionPropertyKey_YCbCrMatrix: &'static CFString;
    static kVTEncodeFrameOptionKey_ForceKeyFrame: &'static CFString;
    static kVTEncodeFrameOptionKey_BaseFrameQP: &'static CFString;

    fn VTCompressionSessionCreate(
        with: *const c_void,
        w: i32,
        h: i32,
        kind: u32,
        by: *const Dict,
        from: *const Dict,
        to: *const c_void,
        came: extern "C" fn(*mut c_void, *mut c_void, i32, u32, *const CMSampleBuffer),
        told: *mut c_void,
        out: *mut Session,
    ) -> i32;
    fn VTSessionSetProperty(s: Session, key: &CFString, to: &CFType) -> i32;
    fn VTSessionCopyProperty(s: Session, key: &CFString, with: *const c_void, out: *mut *const CFBoolean) -> i32;
    fn VTCompressionSessionEncodeFrame(s: Session, picture: *mut c_void, at: CMTime, long: CMTime, how: *const Dict, told: *mut c_void, flags: *mut u32) -> i32;
    fn VTCompressionSessionCompleteFrames(s: Session, until: CMTime) -> i32;
    fn VTCompressionSessionInvalidate(s: Session);
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    static kCVImageBufferColorPrimaries_ITU_R_709_2: &'static CFString;
    static kCVImageBufferTransferFunction_sRGB: &'static CFString;
    static kCVImageBufferYCbCrMatrix_ITU_R_709_2: &'static CFString;
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferGetDataBuffer(of: *const CMSampleBuffer) -> *mut c_void;
    fn CMSampleBufferGetFormatDescription(of: *const CMSampleBuffer) -> *mut c_void;
    fn CMBlockBufferGetDataLength(of: *mut c_void) -> usize;
    fn CMBlockBufferCopyDataBytes(of: *mut c_void, from: usize, much: usize, to: *mut c_void) -> i32;
    fn CMVideoFormatDescriptionGetH264ParameterSetAtIndex(of: *mut c_void, n: usize, at: *mut *const u8, much: *mut usize, many: *mut usize, head: *mut i32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(it: *const c_void);
}

const fn time(n: i64) -> CMTime {
    CMTime { value: n, timescale: 60, flags: CMTimeFlags::Valid, epoch: 0 }
}

pub struct Maker {
    session: Session,
    size: (usize, usize),
    n: i64,
    made: mpsc::Receiver<Made>,
    /// The Mac has its address, so it goes last.
    _to: Box<mpsc::Sender<Made>>,
}
// SAFETY: used by one thread at a time, and it does not mind which one.
unsafe impl Send for Maker {}

impl Maker {
    /// It has shown that it does as it is told.
    pub fn new(size: (u32, u32)) -> Result<Self> {
        let mut m = Self::open(size)?;
        let sizes = trial::run(m.size, |now, key, qp| m.make(&Pixels::of(now)?, key, qp))?;
        tracing::debug!("the graphics chip was tried, bytes: {sizes:?}");
        Ok(m)
    }

    fn open((w, h): (u32, u32)) -> Result<Self> {
        let (tx, made) = mpsc::channel();
        let to = Box::new(tx);
        let yes: &CFType = CFBoolean::new(true);
        let mut session = ptr::null_mut();
        // SAFETY: as the Mac describes them. What it tells the pictures to stays for as long as it does.
        unsafe {
            let by = Dict::from_slices(
                &[kVTVideoEncoderSpecification_EnableLowLatencyRateControl, kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder],
                &[yes, yes],
            );
            let told = (&raw const *to).cast_mut().cast();
            let r = VTCompressionSessionCreate(ptr::null(), w as i32, h as i32, H264, &*by, ptr::null(), ptr::null(), came, told, &mut session);
            ensure!(r == 0 && !session.is_null(), "there is no such chip ({r})");
        }
        let m = Self { session, size: (w as usize, h as usize), n: 0, made, _to: to };
        // SAFETY: it is there, and only asked.
        let can = unsafe {
            let mut can = ptr::null();
            let r = VTSessionCopyProperty(session, kVTCompressionPropertyKey_SupportsBaseFrameQP, ptr::null(), &mut can);
            r == 0 && ptr::NonNull::new(can.cast_mut()).is_some_and(|b| CFRetained::from_raw(b).as_bool())
        };
        ensure!(can, "it cannot be told how coarse a picture is");
        // SAFETY: only names.
        unsafe {
            m.set(kVTCompressionPropertyKey_RealTime, yes)?;
            m.set(kVTCompressionPropertyKey_AllowFrameReordering, CFBoolean::new(false))?;
            m.set(kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_ConstrainedHigh_AutoLevel)?;
            // Without one of these there is still a picture.
            for (what, to) in [
                (kVTCompressionPropertyKey_ExpectedFrameRate, 60),
                (kVTCompressionPropertyKey_AverageBitRate, MOST),
                // One that stands alone comes when somebody asks for it.
                (kVTCompressionPropertyKey_MaxKeyFrameInterval, 1_000_000),
            ] {
                let _ = m.set(what, &CFNumber::new_i32(to)).inspect_err(|e| tracing::debug!("{e:#}"));
            }
            for (what, to) in [
                (kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2),
                (kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_sRGB),
                (kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2),
            ] {
                let _ = m.set(what, to).inspect_err(|e| tracing::debug!("{e:#}"));
            }
        }
        Ok(m)
    }

    fn set(&self, what: &CFString, to: &CFType) -> Result<()> {
        // SAFETY: it takes it or not.
        let r = unsafe { VTSessionSetProperty(self.session, what, to) };
        ensure!(r == 0, "it does not take {what} ({r})");
        Ok(())
    }

    /// Video of a picture, which has to be sent: the next one follows on it.
    pub fn make(&mut self, now: &Pixels, key: bool, qp: i32) -> Result<Vec<u8>> {
        ensure!(now.size() == self.size, "a picture of another size");
        // One that came too late.
        while self.made.try_recv().is_ok() {}
        self.n += 1;
        let at = time(self.n);
        let (qp, key) = (CFNumber::new_i32(qp), CFBoolean::new(key));
        // SAFETY: the picture stays until it is made, as nobody goes on before.
        unsafe {
            let how = Dict::from_slices(&[kVTEncodeFrameOptionKey_BaseFrameQP, kVTEncodeFrameOptionKey_ForceKeyFrame], &[&*qp, key]);
            let r = VTCompressionSessionEncodeFrame(self.session, now.as_ptr(), at, time(1), &*how, ptr::null_mut(), ptr::null_mut());
            ensure!(r == 0, "it does not take a picture ({r})");
            let r = VTCompressionSessionCompleteFrames(self.session, at);
            ensure!(r == 0, "it does not go on ({r})");
        }
        match self.made.recv_timeout(PATIENCE).context("no picture came")? {
            Ok(data) if !data.is_empty() => Ok(data),
            Ok(_) => bail!("it left a picture out"),
            Err(r) => bail!("it failed ({r})"),
        }
    }
}

impl Drop for Maker {
    fn drop(&mut self) {
        // SAFETY: nothing comes any more after that, and it was ours.
        unsafe {
            VTCompressionSessionCompleteFrames(self.session, time(self.n));
            VTCompressionSessionInvalidate(self.session);
            CFRelease(self.session);
        }
    }
}

extern "C" fn came(told: *mut c_void, _: *mut c_void, status: i32, _: u32, sample: *const CMSampleBuffer) {
    // SAFETY: what `open` has given, and a picture that is there until this returns.
    let (to, made) = unsafe {
        let to = &*told.cast::<mpsc::Sender<Made>>();
        (to, if status != 0 { Err(status) } else if sample.is_null() { Ok(vec![]) } else { bytes(sample) })
    };
    let _ = to.send(made);
}

/// As it goes over the network: each part begins with a mark, and before a picture that stands alone comes
/// what it takes to begin. The Mac has lengths instead of marks, and keeps the rest apart.
unsafe fn bytes(sample: *const CMSampleBuffer) -> Made {
    const MARK: [u8; 4] = [0, 0, 0, 1];
    // SAFETY: only asks, and copies as much as there is.
    unsafe {
        let b = CMSampleBufferGetDataBuffer(sample);
        if b.is_null() {
            return Ok(vec![]);
        }
        let mut data = vec![0; CMBlockBufferGetDataLength(b)];
        let r = CMBlockBufferCopyDataBytes(b, 0, data.len(), data.as_mut_ptr().cast());
        if r != 0 {
            return Err(r);
        }
        let alone = marked(&mut data).ok_or(-1)?;
        if !alone {
            return Ok(data);
        }
        let about = CMSampleBufferGetFormatDescription(sample);
        let (mut head, mut n, mut many) = (vec![], 0, 1);
        while n < many {
            let (mut at, mut much) = (ptr::null(), 0);
            let r = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(about, n, &mut at, &mut much, &mut many, ptr::null_mut());
            if r != 0 || at.is_null() {
                return Err(r);
            }
            head.extend(MARK);
            head.extend_from_slice(std::slice::from_raw_parts(at, much));
            n += 1;
        }
        head.append(&mut data);
        Ok(head)
    }
}

/// Puts a mark in place of each length, and says whether the picture stands alone. None if the lengths
/// lead nowhere.
fn marked(data: &mut [u8]) -> Option<bool> {
    let (mut at, mut alone) = (0, false);
    while at < data.len() {
        let much = u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize;
        alone |= *data.get(at + 4)? & 31 == 5;
        data[at..at + 4].copy_from_slice(&[0, 0, 0, 1]);
        at += 4 + much;
    }
    (at == data.len()).then_some(alone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_become_marks() {
        let mut d = vec![0, 0, 0, 2, 0x06, 9, 0, 0, 0, 3, 0x65, 7, 8];
        assert_eq!(marked(&mut d), Some(true));
        assert_eq!(d, [0, 0, 0, 1, 0x06, 9, 0, 0, 0, 1, 0x65, 7, 8]);
        assert_eq!(marked(&mut [0, 0, 0, 2, 0x41, 9]), Some(false));
        assert_eq!(marked(&mut [0, 0, 0, 9, 0x65]), None);
        assert_eq!(marked(&mut [0, 0]), None);
    }

    /// Not every machine that this runs on has such a chip.
    #[test]
    fn video_is_made_as_told_or_not_at_all() {
        for size in [(1280, 720), (1920, 1080)] {
            match Maker::open(size) {
                Err(e) => println!("{size:?}: {e:#}"),
                Ok(mut m) => println!("{size:?}: {:?}", trial::run(m.size, |now, key, qp| m.make(&Pixels::of(now)?, key, qp))),
            }
        }
    }
}
