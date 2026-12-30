//! Pictures of the video that comes from another device.
//!
//! The graphics chip makes them out of it, if it can. That takes it a millisecond, however much
//! there is to see and whatever else the computer does. A processor needs ten times as long for a
//! page that has only moved, and for one that is new as long as several pictures may take.

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr::{null, null_mut},
    slice::{from_raw_parts, from_raw_parts_mut},
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, bail};
use openh264::{decoder::Decoder, formats::YUVSource};
use parking_lot::Mutex;
use yuv::{YuvBiPlanarImage, YuvConversionMode, YuvPlanarImage, YuvRange, YuvStandardMatrix};

use crate::linux::load::functions;

#[derive(Default)]
pub struct Eyes {
    /// And whether it is for HEVC.
    decoder: Option<(bool, Box<dyn Decode>)>,
    /// The graphics chip may be what failed, so it is not asked again.
    alone: bool,
}

/// As a processor makes them, and as graphics chips do: with both colours in one.
pub enum Planes<'a> {
    Three(YuvPlanarImage<'a, u8>),
    Two(YuvBiPlanarImage<'a, u8>),
}

/// A picture that can be shown.
pub struct Shot {
    kept: Kept,
    pub width: u32,
    pub height: u32,
    /// All there is to see is in the upper left quarter of it.
    pub half: bool,
    /// What its numbers stand for: whether they use all of their range, and the colours of
    /// television as it was before.
    pub all: bool,
    pub old: bool,
}

enum Kept {
    /// By the library. It goes back to the others when it has been shown.
    Frame { frame: Owned, two: bool, back: Arc<Mutex<Vec<Owned>>> },
    /// Three planes in a row, and how long their lines are.
    Own(Vec<u8>, [usize; 3]),
    Gone,
}

impl Shot {
    /// How much of it there is to see.
    pub fn seen(&self) -> (u32, u32) {
        let part = if self.half { 2 } else { 1 };
        (self.width / part, self.height / part)
    }

    /// Only what there is to see of them.
    pub fn planes(&self) -> Planes<'_> {
        let (width, height) = self.seen();
        let rows = [height, height.div_ceil(2), height.div_ceil(2)].map(|r| r as usize);
        let (planes, strides, two) = match &self.kept {
            Kept::Frame { frame, two, .. } => {
                // SAFETY: it is ours until it goes back, and as large as it says.
                let f = unsafe { &*frame.0 };
                let strides = [0, 1, 2].map(|i| f.strides[i] as usize);
                let plane = |i: usize| match f.data[i] {
                    p if p.is_null() => &[][..],
                    p => unsafe { from_raw_parts(p, strides[i] * rows[i]) },
                };
                ([0, 1, 2].map(plane), strides, *two)
            }
            Kept::Own(data, strides) => {
                let (high, half) = (self.height as usize, self.height.div_ceil(2) as usize);
                let (y, colours) = data.split_at(strides[0] * high);
                let (u, v) = colours.split_at(strides[1] * half);
                ([&y[..strides[0] * rows[0]], &u[..strides[1] * rows[1]], &v[..strides[2] * rows[2]]], *strides, false)
            }
            Kept::Gone => unreachable!("only when it is dropped"),
        };
        let ([y_plane, u_plane, v_plane], [y_stride, u_stride, v_stride]) = (planes, strides.map(|s| s as u32));
        if two {
            Planes::Two(YuvBiPlanarImage { y_plane, y_stride, uv_plane: u_plane, uv_stride: u_stride, width, height })
        } else {
            Planes::Three(YuvPlanarImage { y_plane, y_stride, u_plane, u_stride, v_plane, v_stride, width, height })
        }
    }

    /// The same for what cannot do that itself.
    pub fn to_rgba(&self, to: &mut [u8]) -> Result<()> {
        let range = if self.all { YuvRange::Full } else { YuvRange::Limited };
        let matrix = if self.old { YuvStandardMatrix::Bt601 } else { YuvStandardMatrix::Bt709 };
        Ok(match self.planes() {
            Planes::Three(i) => yuv::yuv420_to_rgba(&i, to, i.width * 4, range, matrix),
            Planes::Two(i) => yuv::yuv_nv12_to_rgba(&i, to, i.width * 4, range, matrix, YuvConversionMode::Balanced),
        }?)
    }
}

impl Drop for Shot {
    fn drop(&mut self) {
        if let Kept::Frame { frame, back, .. } = std::mem::replace(&mut self.kept, Kept::Gone) {
            back.lock().push(frame);
        }
    }
}

trait Decode: Send {
    /// `None` while there is nothing to see yet, or if it does not have to be shown, but only to
    /// be known for the next.
    fn decode(&mut self, data: &[u8], show: bool) -> Result<Option<Shot>>;
}

impl Eyes {
    /// As on a computer that has nothing else for it.
    #[cfg(test)]
    pub fn plain() -> Self {
        Self { decoder: Some((false, Box::new(Decoder::new().unwrap()))), alone: true }
    }

    /// Whether HEVC can be seen, too.
    pub fn know_hevc() -> bool {
        Common::knows(true)
    }

    /// `None` if it takes a key picture to go on. Otherwise whatever there is to see. `show` is
    /// false for one that only has to be known for the next.
    pub fn see(&mut self, p: &wunoo_core::Picture, show: bool) -> Option<Option<Shot>> {
        if p.key && self.decoder.as_ref().is_none_or(|d| d.0 != p.hevc) {
            let d = begin(p.hevc, !self.alone).inspect_err(|e| tracing::warn!("no way to see video: {e:#}"));
            self.decoder = Some((p.hevc, d.ok()?));
        }
        let d = self.decoder.as_mut().filter(|d| d.0 == p.hevc)?;
        let mut seen = d.1.decode(&p.data, show);
        if let Ok(Some(s)) = &mut seen {
            s.half = p.half;
        }
        if let Err(e) = &seen {
            tracing::debug!("cannot make sense of a picture: {e:#}");
            (self.decoder, self.alone) = (None, true);
        }
        seen.ok()
    }
}

fn begin(hevc: bool, chip: bool) -> Result<Box<dyn Decode>> {
    match Common::new(hevc, chip) {
        Ok(c) => Ok(Box::new(c)),
        Err(e) if hevc => Err(e),
        Err(_) => Ok(Box::new(Decoder::new()?)),
    }
}

/// Comes with Wunoo, for H.264 only.
impl Decode for Decoder {
    fn decode(&mut self, data: &[u8], show: bool) -> Result<Option<Shot>> {
        let Some(p) = Decoder::decode(self, data)?.filter(|_| show) else { return Ok(None) };
        let ((w, h), (y, u, v)) = (p.dimensions(), p.strides());
        let rows = h.div_ceil(2);
        let data = [&p.y()[..y * h], &p.u()[..u * rows], &p.v()[..v * rows]].concat();
        Ok(Some(Shot { kept: Kept::Own(data, [y, u, v]), width: w as u32, height: h as u32, half: false, all: false, old: false }))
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
    /// Those that have been shown, for new ones: to make room for one takes longer than to fill it.
    used: Arc<Mutex<Vec<Owned>>>,
    chip: Option<Chip>,
}

/// One that nobody else has.
struct Owned(*mut Frame, &'static Lib);
// SAFETY: nothing in it belongs to a thread.
unsafe impl Send for Owned {}
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: it is ours.
        unsafe { (self.1.av_frame_free)(&mut self.0) };
    }
}

/// A graphics chip that knows video.
#[derive(Clone, Copy)]
struct Chip {
    /// The library counts who uses it, and it stays for as long as the program runs.
    device: *mut c_void,
    /// Its name for a picture that the chip keeps.
    kept: c_int,
    /// And for one with both colours in one plane.
    two: c_int,
}
// SAFETY: the library may use a device from any thread.
unsafe impl Send for Chip {}
unsafe impl Sync for Chip {}

/// How the library lets itself be told things by name.
#[repr(C)]
pub struct Named {
    name: *const c_char,
    help: *const c_char,
    /// Where in the context it is.
    offset: c_int,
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
        av_frame_unref(*mut Frame) -> ();
        av_frame_move_ref(*mut Frame, *mut Frame) -> ();
        av_opt_set(*mut c_void, *const c_char, *const c_char, c_int) -> c_int;
        av_opt_get_int(*mut c_void, *const c_char, c_int, *mut i64) -> c_int;
        av_opt_find(*mut c_void, *const c_char, *const c_char, c_int, c_int) -> *const Named;
        av_log_set_level(c_int) -> ();
        av_get_pix_fmt(*const c_char) -> c_int;
        av_hwdevice_find_type_by_name(*const c_char) -> c_int;
        av_hwdevice_ctx_create(*mut *mut c_void, c_int, *const c_char, *mut c_void, c_int) -> c_int;
        av_hwframe_transfer_data(*mut Frame, *const Frame, c_int) -> c_int;
        av_buffer_ref(*const c_void) -> *mut c_void;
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

    /// The first graphics chip that works: those of Intel and AMD, then those of Nvidia.
    fn chip() -> Option<Chip> {
        static CHIP: OnceLock<Option<Chip>> = OnceLock::new();
        *CHIP.get_or_init(|| {
            let lib = Self::lib()?;
            let cards = (128..136).map(|n| (c"vaapi", CString::new(format!("/dev/dri/renderD{n}")).ok()));
            // SAFETY: as its documentation says. What it makes is never given back.
            let chip = cards.chain([(c"cuda", None)]).find_map(|(kind, card)| unsafe {
                let t = (lib.av_hwdevice_find_type_by_name)(kind.as_ptr());
                let mut device = null_mut();
                let card = card.as_ref().map_or(null(), |c| c.as_ptr());
                (t != 0 && (lib.av_hwdevice_ctx_create)(&mut device, t, card, null_mut(), 0) >= 0).then(|| Chip {
                    device,
                    kept: (lib.av_get_pix_fmt)(kind.as_ptr()),
                    two: (lib.av_get_pix_fmt)(c"nv12".as_ptr()),
                })
            });
            if chip.is_none() {
                tracing::info!("the processor has to make sense of video");
            }
            chip
        })
    }

    /// `chip`: whether the graphics chip should do it, if there is one that can.
    fn new(hevc: bool, chip: bool) -> Result<Self> {
        Self::of(Self::name(hevc), chip)
    }

    fn of(name: &CStr, chip: bool) -> Result<Self> {
        let lib = Self::lib().context("the library for it is not there")?;
        // SAFETY: as its documentation says. What is null ends in an error, or is freed as such.
        unsafe {
            let codec = (lib.avcodec_find_decoder_by_name)(name.as_ptr());
            if codec.is_null() {
                bail!("the library does not know it");
            }
            let me = Self {
                lib,
                context: (lib.avcodec_alloc_context3)(codec),
                packet: (lib.av_packet_alloc)(),
                frames: [(lib.av_frame_alloc)(), (lib.av_frame_alloc)()],
                used: Default::default(),
                chip: Self::chip().filter(|_| chip),
            };
            if me.context.is_null() || me.packet.is_null() || me.frames.iter().any(|f| f.is_null()) {
                bail!("no memory");
            }
            if let Some(c) = &me.chip {
                me.work_on(c);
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

    /// Lets it do what it can. The rest, or all if it breaks, is done as without it.
    fn work_on(&self, chip: &Chip) {
        // The place for the device has no name, but the one after it does, in all these versions.
        // SAFETY: the context is there, and has not begun: the place is empty.
        unsafe {
            let next = (self.lib.av_opt_find)(self.context, c"hwaccel_flags".as_ptr(), null(), 0, 0);
            if next.is_null() || (*next).offset < size_of::<*mut c_void>() as c_int {
                return;
            }
            let place = self.context.byte_add((*next).offset as usize).cast::<*mut c_void>().sub(1);
            if place.is_aligned() && (*place).is_null() {
                *place = (self.lib.av_buffer_ref)(chip.device);
            }
        }
    }

    fn send(&self, data: &[u8]) -> Result<()> {
        let l = self.lib;
        // SAFETY: a new packet has room for as much as it was asked for.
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
        }
        Ok(())
    }

    fn option(&self, name: &CStr) -> i64 {
        let mut v = 0;
        // SAFETY: leaves it as it is if there is none of that name.
        unsafe { (self.lib.av_opt_get_int)(self.context, name.as_ptr(), 0, &mut v) };
        v
    }
}

impl Decode for Common {
    fn decode(&mut self, data: &[u8], show: bool) -> Result<Option<Shot>> {
        let l = self.lib;
        self.send(data)?;
        // SAFETY: what is received stays with whoever has the frame.
        unsafe {
            let mut any = false;
            loop {
                match (l.avcodec_receive_frame)(self.context, self.frames[1]) {
                    0.. => self.frames.swap(0, 1),
                    LATER => break,
                    e => bail!("nothing to see ({e})"),
                }
                any = true;
            }
            if !any || !show {
                return Ok(None);
            }
            let f = &*self.frames[0];
            let to = self.used.lock().pop().unwrap_or_else(|| Owned((l.av_frame_alloc)(), l));
            if to.0.is_null() {
                bail!("no memory");
            }
            let two = self.chip.filter(|c| c.kept == f.format).map(|c| c.two);
            if two.is_some() {
                if ((*to.0).width, (*to.0).height) != (f.width, f.height) {
                    (l.av_frame_unref)(to.0);
                }
                let e = (l.av_hwframe_transfer_data)(to.0, f, 0);
                if e < 0 {
                    bail!("the graphics chip does not give it away ({e})");
                }
            } else {
                (l.av_frame_unref)(to.0);
                (l.av_frame_move_ref)(to.0, self.frames[0]);
            }
            let f = &*to.0;
            let two = two == Some(f.format);
            if !two && ![YUV420, YUVJ420].contains(&f.format) {
                bail!("pictures of another kind ({})", f.format);
            }
            Ok(Some(Shot {
                width: f.width as u32,
                height: f.height as u32,
                half: false,
                all: f.format == YUVJ420 || self.option(c"color_range") == 2,
                // What does not say so is made as it was asked for.
                old: matches!(self.option(c"colorspace"), 5 | 6),
                kept: Kept::Frame { frame: to, two, back: self.used.clone() },
            }))
        }
    }
}

/// The same library knows sound, too: AAC, as a wireless display gets it.
pub struct Tones(Common);

impl Tones {
    pub fn aac() -> Result<Self> {
        Ok(Self(Common::of(c"aac", false)?))
    }

    pub fn know_aac() -> bool {
        // SAFETY: only looks into its list.
        Common::lib().is_some_and(|l| unsafe { !(l.avcodec_find_decoder_by_name)(c"aac".as_ptr()).is_null() })
    }

    /// Adds what is in `data` to `out`: left and right in turns, 16 bits each, little-endian.
    pub fn hear(&mut self, data: &[u8], out: &mut Vec<u8>) -> Result<()> {
        /// One plane for each side, from -1 to 1.
        const PLANES: c_int = 8;
        self.0.send(data)?;
        let l = self.0.lib;
        // SAFETY: a frame of this kind has as many numbers in each plane as it says. Those that are
        // not there are null, as the second one of a sound with only one side.
        unsafe {
            loop {
                match (l.avcodec_receive_frame)(self.0.context, self.0.frames[0]) {
                    0.. => {}
                    LATER => return Ok(()),
                    e => bail!("nothing to hear ({e})"),
                }
                let f = &*self.0.frames[0];
                let Ok(n) = usize::try_from(f.samples) else { bail!("no samples") };
                if f.format != PLANES || f.data[0].is_null() {
                    bail!("sound of another kind ({})", f.format);
                }
                let left = from_raw_parts(f.data[0].cast::<f32>(), n);
                let right = if f.data[1].is_null() { left } else { from_raw_parts(f.data[1].cast::<f32>(), n) };
                for v in left.iter().zip(right).flat_map(|(l, r)| [l, r]) {
                    out.extend(((v * 32767.0) as i16).to_le_bytes());
                }
            }
        }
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{super::{Film, Kind, Part, Taken}, *};

    /// A page of small print, from this line on.
    fn page((w, h): (u32, u32), line: u32) -> Vec<u8> {
        let mix = |a: u32, b: u32| (a.wrapping_mul(0x9e37_79b9) ^ b.wrapping_mul(0x85eb_ca6b)).wrapping_mul(0xc2b2_ae35);
        let pixel = |x: u32, y: u32| {
            let (letter, at) = (mix(x / 8, y / 14), (x % 8, y % 14));
            let ink = at.0 < 6 && at.1 < 9 && letter >> 28 > 2 && mix(letter, at.0 / 2 * 8 + at.1 / 2) >> 31 == 1;
            if !ink { [250, 250, 250, 255] } else if y / 14 % 9 == 0 { [217, 71, 43, 255] } else { [40, 24, 20, 255] }
        };
        (0..h).flat_map(|y| (0..w).flat_map(move |x| pixel(x, y + line))).collect()
    }

    /// Some of it scrolled a little, some so far that all is new. Then the phone is turned.
    fn film(hevc: bool, qp: i32) -> Vec<wunoo_core::Picture> {
        let mut v = vec![];
        for size in [(720, 1600), (1600, 720)] {
            let mut f = Film::new(size, &[if hevc { Kind::Hevc } else { Kind::H264 }], true).unwrap();
            for (n, line) in [0, 10, 25, 60, 700, 1900, 3100, 4300, 5500, 5510].into_iter().enumerate() {
                f.look_at(Taken::Memory(&page(size, line))).unwrap();
                let data = f.make(n == 0, qp, Part::All).unwrap();
                f.keep();
                v.push(wunoo_core::Picture { width: size.0 as u16, height: size.1 as u16, key: n == 0, hevc, half: false, data });
            }
        }
        v
    }

    type Seen = (u32, u32, Vec<u8>);

    fn see(e: &mut Eyes, p: &wunoo_core::Picture) -> Seen {
        let s = e.see(p, true).expect("no sense in it").expect("not at once");
        let mut v = vec![0; (s.width * s.height * 4) as usize];
        s.to_rgba(&mut v).unwrap();
        (s.width, s.height, v)
    }

    #[test]
    #[ignore = "needs a graphics chip that makes video"]
    fn the_chip_sees_what_the_processor_sees() {
        for hevc in [true, false] {
            let (mut chip, mut processor) = (Eyes::default(), Eyes { decoder: None, alone: true });
            for (n, p) in film(hevc, 24).iter().enumerate() {
                let (a, b) = (see(&mut chip, p), see(&mut processor, p));
                assert_eq!((a.0, a.1), (b.0, b.1));
                let most = a.2.iter().zip(&b.2).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(most <= 3, "picture {n}, HEVC {hevc}: {most} apart");
            }
            assert!(!chip.alone);
            let mut c = Common::new(hevc, true).unwrap();
            c.decode(&film(hevc, 24)[0].data, false).unwrap();
            // SAFETY: it has received one.
            assert_eq!(unsafe { (*c.frames[0]).format }, Common::chip().unwrap().kept, "the processor did it");
        }
    }

    /// `cargo test --profile fast … -- --ignored --nocapture how_long_it_takes`
    #[test]
    #[ignore = "measures"]
    fn how_long_it_takes() {
        for hevc in [true, false] {
            for qp in [22, 34] {
                let film = film(hevc, qp);
                for alone in [false, true] {
                    let mut e = Eyes { decoder: None, alone };
                    let mut took: Vec<(usize, Duration)> = vec![];
                    for _ in 0..5 {
                        for p in &film {
                            let t = Instant::now();
                            assert!(e.see(p, true).unwrap().is_some());
                            took.push((p.data.len(), t.elapsed()));
                        }
                    }
                    let mean = |v: Vec<&(usize, Duration)>| {
                        let n = v.len().max(1);
                        (v.iter().map(|p| p.0).sum::<usize>() / n / 1000, v.iter().map(|p| p.1.as_secs_f64() * 1e3).sum::<f64>() / n as f64)
                    };
                    let (large, small): (Vec<_>, Vec<_>) = took[20..].iter().partition(|p| p.0 > 40_000);
                    let ((a, b), (c, d)) = (mean(large), mean(small));
                    println!("HEVC {hevc}, {}: {b:.1} ms for {a} KB, {d:.1} ms for {c} KB", if alone { "processor" } else { "chip" });
                }
            }
        }
    }
}
