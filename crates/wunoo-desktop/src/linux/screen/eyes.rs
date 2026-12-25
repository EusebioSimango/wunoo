//! Pictures of the video that comes from another device.

use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr::null_mut,
    slice::{from_raw_parts, from_raw_parts_mut},
    sync::OnceLock,
};

use anyhow::{Context, Result, bail};
use openh264::{decoder::Decoder, formats::YUVSource};
use yuv::{YuvPlanarImage, YuvRange, YuvStandardMatrix};

use super::load::functions;

#[derive(Default)]
pub struct Eyes {
    /// And whether it is for HEVC.
    decoder: Option<(bool, Box<dyn Decode>)>,
}

/// Told what there is to see, and what its numbers stand for.
type Then<'a> = &'a mut dyn FnMut(&YuvPlanarImage<u8>, YuvRange, YuvStandardMatrix);

trait Decode: Send {
    /// `then` is not called while there is nothing to see yet.
    fn decode(&mut self, data: &[u8], then: Then) -> Result<()>;
}

impl Eyes {
    /// As on a computer that has nothing else for it.
    #[cfg(test)]
    pub fn plain() -> Self {
        Self { decoder: Some((false, Box::new(Decoder::new().unwrap()))) }
    }

    /// Whether HEVC can be seen, too.
    pub fn know_hevc() -> bool {
        Common::knows(true)
    }

    /// `None` if it takes a key picture to go on. Otherwise whatever there is to see: nothing
    /// yet, or the picture in what `room` makes for that size. `show` is false for one that only
    /// has to be known for the next.
    pub fn see<T>(
        &mut self,
        p: &wunoo_core::Picture,
        show: bool,
        room: impl FnOnce(u32, u32) -> T,
        bytes: impl FnOnce(&mut T) -> &mut [u8],
    ) -> Option<Option<T>> {
        if p.key && self.decoder.as_ref().is_none_or(|d| d.0 != p.hevc) {
            let d = begin(p.hevc).inspect_err(|e| tracing::warn!("no way to see video: {e:#}"));
            self.decoder = Some((p.hevc, d.ok()?));
        }
        let d = self.decoder.as_mut().filter(|d| d.0 == p.hevc)?;
        let (mut seen, mut once) = (None, Some((room, bytes)));
        let r = d.1.decode(&p.data, &mut |image, range, matrix| {
            let Some((room, bytes)) = once.take().filter(|_| show) else { return };
            let mut to = room(image.width, image.height);
            match yuv::yuv420_to_rgba(image, bytes(&mut to), image.width * 4, range, matrix) {
                Ok(()) => seen = Some(to),
                Err(e) => tracing::warn!("cannot convert a picture: {e}"),
            }
        });
        if let Err(e) = r {
            tracing::debug!("cannot make sense of a picture: {e:#}");
            self.decoder = None;
            return None;
        }
        Some(seen)
    }
}

fn begin(hevc: bool) -> Result<Box<dyn Decode>> {
    match Common::new(hevc) {
        Ok(c) => Ok(Box::new(c)),
        Err(e) if hevc => Err(e),
        Err(_) => Ok(Box::new(Decoder::new()?)),
    }
}

/// Comes with Wunoo, for H.264 only.
impl Decode for Decoder {
    fn decode(&mut self, data: &[u8], then: Then) -> Result<()> {
        let Some(p) = Decoder::decode(self, data)? else { return Ok(()) };
        let ((w, h), (y, u, v)) = (p.dimensions(), p.strides());
        let image = YuvPlanarImage {
            y_plane: p.y(),
            y_stride: y as u32,
            u_plane: p.u(),
            u_stride: u as u32,
            v_plane: p.v(),
            v_stride: v as u32,
            width: w as u32,
            height: h as u32,
        };
        then(&image, YuvRange::Limited, YuvStandardMatrix::Bt709);
        Ok(())
    }
}

/// The library that most computers have for films. It is faster, knows HEVC, and what colours
/// the numbers stand for.
struct Common {
    lib: &'static Lib,
    context: *mut c_void,
    packet: *mut Packet,
    /// The newest one, and one for the next.
    frames: [*mut Frame; 2],
}

// SAFETY: nothing in it belongs to a thread.
unsafe impl Send for Common {}

// The beginnings of theirs, which have been the same in all these versions.
#[repr(C)]
pub struct Packet {
    buffer: *mut c_void,
    times: [i64; 2],
    data: *mut u8,
}

#[repr(C)]
pub struct Frame {
    data: [*mut u8; 8],
    strides: [c_int; 8],
    more: *mut c_void,
    width: c_int,
    height: c_int,
    samples: c_int,
    format: c_int,
}

#[rustfmt::skip]
functions! {
    "libavcodec.so.62" | "libavcodec.so.61" | "libavcodec.so.60" | "libavcodec.so.59" | "libavcodec.so.58" {
        avcodec_find_decoder_by_name(*const c_char) -> *const c_void;
        avcodec_alloc_context3(*const c_void) -> *mut c_void;
        avcodec_free_context(*mut *mut c_void) -> ();
        avcodec_open2(*mut c_void, *const c_void, *mut c_void) -> c_int;
        avcodec_send_packet(*mut c_void, *const Packet) -> c_int;
        avcodec_receive_frame(*mut c_void, *mut Frame) -> c_int;
        av_packet_alloc() -> *mut Packet;
        av_packet_free(*mut *mut Packet) -> ();
        av_packet_unref(*mut Packet) -> ();
        av_new_packet(*mut Packet, c_int) -> c_int;
        av_frame_alloc() -> *mut Frame;
        av_frame_free(*mut *mut Frame) -> ();
        av_opt_set(*mut c_void, *const c_char, *const c_char, c_int) -> c_int;
        av_opt_get_int(*mut c_void, *const c_char, c_int, *mut i64) -> c_int;
        av_log_set_level(c_int) -> ();
    }
}

/// There is no more for now.
const LATER: c_int = -libc::EAGAIN;
const ONLY_FATAL: c_int = 8;
// Kinds of pictures: three planes, and the same with all of the range.
const YUV420: c_int = 0;
const YUVJ420: c_int = 12;

impl Common {
    fn lib() -> Option<&'static Lib> {
        static LIB: OnceLock<Option<Lib>> = OnceLock::new();
        let load = || {
            let l = Lib::load().inspect_err(|e| tracing::info!("only H.264 can be seen: {e:#}")).ok()?;
            // SAFETY: may be called at any time.
            unsafe { (l.av_log_set_level)(ONLY_FATAL) };
            Some(l)
        };
        LIB.get_or_init(load).as_ref()
    }

    fn name(hevc: bool) -> &'static CStr {
        if hevc { c"hevc" } else { c"h264" }
    }

    fn knows(hevc: bool) -> bool {
        // SAFETY: only looks into its list.
        Self::lib().is_some_and(|l| unsafe { !(l.avcodec_find_decoder_by_name)(Self::name(hevc).as_ptr()).is_null() })
    }

    fn new(hevc: bool) -> Result<Self> {
        let lib = Self::lib().context("the library for it is not there")?;
        // SAFETY: as its documentation says. What is null ends in an error, or is freed as such.
        unsafe {
            let codec = (lib.avcodec_find_decoder_by_name)(Self::name(hevc).as_ptr());
            if codec.is_null() {
                bail!("the library does not know it");
            }
            let me = Self {
                lib,
                context: (lib.avcodec_alloc_context3)(codec),
                packet: (lib.av_packet_alloc)(),
                frames: [(lib.av_frame_alloc)(), (lib.av_frame_alloc)()],
            };
            if me.context.is_null() || me.packet.is_null() || me.frames.iter().any(|f| f.is_null()) {
                bail!("no memory");
            }
            // Each picture as soon as it is here. Threads for one after the other would hold them back.
            for (name, value) in [(c"flags", c"low_delay"), (c"threads", c"4"), (c"thread_type", c"slice")] {
                (lib.av_opt_set)(me.context, name.as_ptr(), value.as_ptr(), 0);
            }
            match (lib.avcodec_open2)(me.context, codec, null_mut()) {
                0.. => Ok(me),
                e => bail!("it does not begin ({e})"),
            }
        }
    }

    fn option(&self, name: &CStr) -> i64 {
        let mut v = 0;
        // SAFETY: leaves it as it is if there is none of that name.
        unsafe { (self.lib.av_opt_get_int)(self.context, name.as_ptr(), 0, &mut v) };
        v
    }
}

impl Decode for Common {
    fn decode(&mut self, data: &[u8], then: Then) -> Result<()> {
        let l = self.lib;
        // SAFETY: a new packet has room for as much as it was asked for. What a frame points to
        // stays until the next one is received into it, and is as large as it says.
        unsafe {
            if (l.av_new_packet)(self.packet, data.len().try_into()?) < 0 {
                bail!("no memory");
            }
            from_raw_parts_mut((*self.packet).data, data.len()).copy_from_slice(data);
            let sent = (l.avcodec_send_packet)(self.context, self.packet);
            (l.av_packet_unref)(self.packet);
            if sent < 0 {
                bail!("not taken ({sent})");
            }
            let mut any = false;
            loop {
                match (l.avcodec_receive_frame)(self.context, self.frames[1]) {
                    0.. => self.frames.swap(0, 1),
                    LATER => break,
                    e => bail!("nothing to see ({e})"),
                }
                any = true;
            }
            if !any {
                return Ok(());
            }
            let f = &*self.frames[0];
            if ![YUV420, YUVJ420].contains(&f.format) {
                bail!("pictures of another kind ({})", f.format);
            }
            let (w, h) = (f.width as u32, f.height as u32);
            let plane = |i: usize, rows: u32| from_raw_parts(f.data[i], f.strides[i] as usize * rows as usize);
            let image = YuvPlanarImage {
                y_plane: plane(0, h),
                y_stride: f.strides[0] as u32,
                u_plane: plane(1, h.div_ceil(2)),
                u_stride: f.strides[1] as u32,
                v_plane: plane(2, h.div_ceil(2)),
                v_stride: f.strides[2] as u32,
                width: w,
                height: h,
            };
            let all = f.format == YUVJ420 || self.option(c"color_range") == 2;
            // What does not say so is made as it was asked for.
            let old = matches!(self.option(c"colorspace"), 5 | 6);
            then(
                &image,
                if all { YuvRange::Full } else { YuvRange::Limited },
                if old { YuvStandardMatrix::Bt601 } else { YuvStandardMatrix::Bt709 },
            );
        }
        Ok(())
    }
}

impl Drop for Common {
    fn drop(&mut self) {
        // SAFETY: they are ours, and those that are null are left alone.
        unsafe {
            self.frames.iter_mut().for_each(|f| (self.lib.av_frame_free)(f));
            (self.lib.av_packet_free)(&mut self.packet);
            (self.lib.avcodec_free_context)(&mut self.context);
        }
    }
}
