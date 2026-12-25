//! Video made by the graphics chip, through VA-API, which the drivers of Intel and AMD offer.
//!
//! It takes a few milliseconds, whatever else the computer does, and the pictures come out much
//! smaller than what a processor manages in time. The chip only does the hard part: which
//! picture follows on which, and the headers that say so, are up to us. That way a picture that
//! came out too large can simply be made again.

mod bits;
mod sys;

use std::{
    ffi::{c_int, c_uint, c_void},
    fs::File,
    ops::Range,
    os::fd::{AsRawFd, RawFd},
    ptr::null_mut,
    sync::{Arc, OnceLock},
};

use anyhow::{Result, bail};

use bits::Bits;
use sys::*;

/// What the numbers in the headers are relative to.
const MIDDLE_QP: i32 = 26;
/// For what shows pictures without knowing better: colours as on every screen.
const BT709: u32 = 1;
/// How light they are is meant for a screen. Phones believe what is said here, and would show
/// everything too pale if it was called television.
const SRGB: u32 = 13;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Hevc,
    H264,
}

fn lib() -> Option<&'static Lib> {
    static LIB: OnceLock<Option<Lib>> = OnceLock::new();
    LIB.get_or_init(|| Lib::load().inspect_err(|e| tracing::info!("no video from the graphics chip: {e:#}")).ok()).as_ref()
}

/// The part of a graphics card that makes video.
pub struct Chip {
    lib: &'static Lib,
    dpy: Display,
    _card: File,
}
// SAFETY: the library may be used from any thread.
unsafe impl Send for Chip {}
unsafe impl Sync for Chip {}

impl Chip {
    /// All that can be used, in the order of the system.
    pub fn all() -> impl Iterator<Item = Arc<Self>> {
        (128..136).filter_map(|n| {
            let lib = lib()?;
            let card = File::options().read(true).write(true).open(format!("/dev/dri/renderD{n}")).ok()?;
            // SAFETY: the card stays open for as long as its display is used.
            unsafe {
                let dpy = (lib.vaGetDisplayDRM)(card.as_raw_fd());
                if dpy.is_null() {
                    return None;
                }
                // It is talkative.
                (lib.vaSetInfoCallback)(dpy, None, null_mut());
                (lib.vaSetErrorCallback)(dpy, None, null_mut());
                let me = Self { lib, dpy, _card: card };
                let (mut a, mut b) = (0, 0);
                lib.check("begin", (lib.vaInitialize)(dpy, &mut a, &mut b)).ok()?;
                Some(Arc::new(me))
            }
        })
    }

    fn check(&self, what: &'static str, s: Status) -> Result<()> {
        self.lib.check(what, s)
    }

    /// `None` where there is no such thing.
    fn attributes<const N: usize>(&self, profile: c_int, entry: c_int, kinds: [c_int; N]) -> Option<[c_uint; N]> {
        let mut a = kinds.map(|kind| Attribute { kind, value: 0 });
        // SAFETY: as many as it is told.
        let s = unsafe { (self.lib.vaGetConfigAttributes)(self.dpy, profile, entry, a.as_mut_ptr(), N as c_int) };
        (s == 0).then(|| a.map(|a| if a.value == NOT_SUPPORTED { 0 } else { a.value }))
    }

    fn surface(self: &Arc<Self>, format: c_uint, size: (u32, u32), extra: &mut [SurfaceAttribute]) -> Result<Surface> {
        let mut id = NONE;
        // SAFETY: one surface, and what the attributes point to is there until it returns.
        let s = unsafe {
            (self.lib.vaCreateSurfaces)(self.dpy, format, size.0, size.1, &mut id, 1, extra.as_mut_ptr(), extra.len() as c_uint)
        };
        self.check("room for a picture", s)?;
        Ok(Surface { chip: self.clone(), id, size, format })
    }

    /// Room for a picture of a screen, filled with [`Surface::fill`].
    pub fn canvas(self: &Arc<Self>, size: (u32, u32)) -> Result<Surface> {
        self.surface(FORMAT_RGB32, size, &mut [SurfaceAttribute::number(SURFACE_PIXELS, BGRX as usize)])
    }

    /// A picture that another program, which draws the screen, keeps in the memory of the card.
    /// `fd` is only borrowed.
    pub fn shared(self: &Arc<Self>, size: (u32, u32), fd: RawFd, bytes: u32, modifier: u64, planes: &[(u32, u32)]) -> Result<Surface> {
        if planes.is_empty() || planes.len() > 4 {
            bail!("a picture in {} parts", planes.len());
        }
        let mut d = Dmabuf { fourcc: BGRX, width: size.0, height: size.1, num_objects: 1, num_layers: 1, ..Default::default() };
        d.objects[0] = DmabufObject { fd, size: bytes, modifier };
        // As the kernel calls them.
        d.layers[0].format = u32::from_le_bytes(*b"XR24");
        d.layers[0].num_planes = planes.len() as u32;
        for (i, (offset, pitch)) in planes.iter().enumerate() {
            (d.layers[0].offset[i], d.layers[0].pitch[i]) = (*offset, *pitch);
        }
        self.surface(FORMAT_RGB32, size, &mut [
            SurfaceAttribute::number(SURFACE_PIXELS, BGRX as usize),
            SurfaceAttribute::number(SURFACE_MEMORY, MEMORY_DMABUF),
            SurfaceAttribute::pointer(SURFACE_EXTERNAL, &d),
        ])
    }

    /// Room for a picture that takes less than half of that.
    #[cfg(test)]
    pub fn small_canvas(self: &Arc<Self>, size: (u32, u32)) -> Result<Surface> {
        self.surface(FORMAT_YUV420, size, &mut [SurfaceAttribute::number(SURFACE_PIXELS, NV12 as usize)])
    }

    #[cfg(test)]
    pub fn copy(self: &Arc<Self>, from: &Surface, to: &Surface) -> Result<()> {
        let mut set = [Attribute { kind: ATTRIBUTE_FORMAT, value: FORMAT_RGB32 }];
        let w = self.work(PROFILE_NONE, ENTRY_CONVERT, &mut set, to.size, &mut [to.id])?;
        // SAFETY: numbers, and pointers to nothing.
        let mut p: Convert = unsafe { std::mem::zeroed() };
        p.surface = from.id;
        let b = w.buffer(BUFFER_CONVERT, &[p])?;
        w.run(to.id, vec![b])?;
        // SAFETY: it is ours.
        self.check("wait", unsafe { (self.lib.vaSyncSurface)(self.dpy, to.id) })
    }

    fn work(self: &Arc<Self>, profile: c_int, entry: c_int, set: &mut [Attribute], size: (u32, u32), onto: &mut [Id]) -> Result<Work> {
        let mut w = Work { chip: self.clone(), config: NONE, context: NONE };
        // SAFETY: as many of each as it is told.
        unsafe {
            let s = (self.lib.vaCreateConfig)(self.dpy, profile, entry, set.as_mut_ptr(), set.len() as c_int, &mut w.config);
            self.check("a way to work", s)?;
            let (a, b) = (size.0 as c_int, size.1 as c_int);
            let s = (self.lib.vaCreateContext)(self.dpy, w.config, a, b, 1, onto.as_mut_ptr(), onto.len() as c_int, &mut w.context);
            self.check("begin to work", s)?;
        }
        Ok(w)
    }
}

impl Drop for Chip {
    fn drop(&mut self) {
        // SAFETY: nothing of it is left: all that is made with it holds on to it.
        unsafe { (self.lib.vaTerminate)(self.dpy) };
    }
}

/// A picture in the memory of the card.
pub struct Surface {
    chip: Arc<Chip>,
    id: Id,
    size: (u32, u32),
    format: c_uint,
}

impl Surface {
    /// Puts pixels there, four bytes each: blue, green, red and one that does not count.
    pub fn fill(&self, bgrx: &[u8]) -> Result<()> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        assert!(bgrx.len() >= w * h * 4);
        let (c, mut image) = (&self.chip, Image::default());
        let mut format = ImageFormat { fourcc: BGRX, byte_order: 1, bits_per_pixel: 32, depth: 24, masks: [0xff_0000, 0xff00, 0xff, 0], ..Default::default() };
        // SAFETY: the image is ours until it is destroyed, and is written within its size.
        unsafe {
            c.check("a picture to fill", (c.lib.vaCreateImage)(c.dpy, &mut format, w as c_int, h as c_int, &mut image))?;
            let filled = (|| {
                let mut at = null_mut();
                c.check("reach the picture", (c.lib.vaMapBuffer)(c.dpy, image.buf, &mut at))?;
                let to = at.cast::<u8>().add(image.offsets[0] as usize);
                for (y, row) in bgrx.chunks_exact(w * 4).take(h).enumerate() {
                    std::ptr::copy_nonoverlapping(row.as_ptr(), to.add(y * image.pitches[0] as usize), w * 4);
                }
                c.check("leave the picture", (c.lib.vaUnmapBuffer)(c.dpy, image.buf))?;
                let (w, h) = (w as c_uint, h as c_uint);
                c.check("put the picture", (c.lib.vaPutImage)(c.dpy, self.id, image.id, 0, 0, w, h, 0, 0, w, h))
            })();
            (c.lib.vaDestroyImage)(c.dpy, image.id);
            filled
        }
    }

    /// The pixels that are there, as for [`fill`](Self::fill).
    #[cfg(test)]
    pub fn read(&self) -> Result<Vec<u8>> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let (c, mut image) = (&self.chip, Image::default());
        let mut format = ImageFormat { fourcc: BGRX, byte_order: 1, bits_per_pixel: 32, depth: 24, masks: [0xff_0000, 0xff00, 0xff, 0], ..Default::default() };
        let mut all = vec![];
        // SAFETY: the image is ours until it is destroyed, and is read within its size.
        unsafe {
            c.check("room to read", (c.lib.vaCreateImage)(c.dpy, &mut format, w as c_int, h as c_int, &mut image))?;
            c.check("read", (c.lib.vaGetImage)(c.dpy, self.id, 0, 0, w as c_uint, h as c_uint, image.id))?;
            let mut at = null_mut();
            c.check("reach the picture", (c.lib.vaMapBuffer)(c.dpy, image.buf, &mut at))?;
            for y in 0..h {
                let row = at.cast::<u8>().add(image.offsets[0] as usize + y * image.pitches[0] as usize);
                all.extend_from_slice(std::slice::from_raw_parts(row, w * 4));
            }
            (c.lib.vaUnmapBuffer)(c.dpy, image.buf);
            (c.lib.vaDestroyImage)(c.dpy, image.id);
        }
        Ok(all)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: made by us, and not used any more.
        unsafe { (self.chip.lib.vaDestroySurfaces)(self.chip.dpy, &mut self.id, 1) };
    }
}

/// One of the things that the chip does.
struct Work {
    chip: Arc<Chip>,
    config: Id,
    context: Id,
}

impl Work {
    fn buffer<T>(&self, kind: c_int, of: &[T]) -> Result<Id> {
        self.room(kind, size_of_val(of), of.as_ptr().cast())
    }

    fn room(&self, kind: c_int, size: usize, data: *const c_void) -> Result<Id> {
        let (c, mut id) = (&self.chip, NONE);
        // SAFETY: it copies `size` bytes from there, if that is somewhere.
        let s = unsafe { (c.lib.vaCreateBuffer)(c.dpy, self.context, kind, size as c_uint, 1, data, &mut id) };
        c.check("tell what to do", s).map(|_| id)
    }

    /// Does what the buffers say, with or to a surface, and is done with them.
    fn run(&self, on: Id, mut what: Vec<Id>) -> Result<()> {
        let c = &self.chip;
        // SAFETY: all of these are ours.
        unsafe {
            let done = (|| {
                c.check("begin a picture", (c.lib.vaBeginPicture)(c.dpy, self.context, on))?;
                let told = c.check("describe a picture", (c.lib.vaRenderPicture)(c.dpy, self.context, what.as_mut_ptr(), what.len() as c_int));
                // It has to end in any case.
                let ended = c.check("make a picture", (c.lib.vaEndPicture)(c.dpy, self.context));
                told.and(ended)
            })();
            for b in what {
                (c.lib.vaDestroyBuffer)(c.dpy, b);
            }
            done
        }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let c = &self.chip;
        // SAFETY: made by us, if at all, and not used any more.
        unsafe {
            if self.context != NONE {
                (c.lib.vaDestroyContext)(c.dpy, self.context);
            }
            if self.config != NONE {
                (c.lib.vaDestroyConfig)(c.dpy, self.config);
            }
        }
    }
}

/// What to make video of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Part<'a> {
    All,
    /// Only this. The rest stays as it is over there, which takes next to nothing.
    Only(&'a [Patch]),
    /// The same, and up to three patches of it as fine as that. See [`Maker::mixes`].
    Finer(&'a [Patch], &'a [Patch], i32),
}

/// Some of the tiles of a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    pub cols: Range<usize>,
    pub rows: Range<usize>,
}

/// How wide and high a tile is.
const TILE: u32 = 64;

/// How this chip cuts HEVC pictures into blocks, and what it does with them.
#[derive(Clone, Copy)]
struct Blocks {
    /// The size of the largest and the smallest ones, as powers of two.
    largest: u32,
    smallest: u32,
    transform: (u32, u32),
    depth: (u32, u32),
    amp: bool,
    sao: bool,
    follow: bool,
    smooth: bool,
    skip: bool,
}

impl Blocks {
    const KINDS: [c_int; 2] = [50, 51];

    fn read([can, sizes]: [c_uint; 2]) -> Option<Self> {
        let (can, size) = (|i: u32| can >> (i * 2) & 3 != 0, |i: u32| sizes >> (i * 2) & 3);
        (sizes != 0).then(|| Self {
            largest: size(0) + 3,
            smallest: size(2) + 3,
            transform: (size(4) + 2, size(3) + 2),
            depth: (size(5), size(7)),
            amp: can(2),
            sao: can(3),
            follow: can(5),
            smooth: can(6),
            skip: can(10),
        })
    }
}

/// A picture that the next one follows on.
#[derive(Clone, Copy)]
struct Known {
    at: usize,
    order: u32,
}

/// Makes video of pictures.
pub struct Maker {
    pub kind: Kind,
    /// Of the video, and with what is needed to fill its blocks.
    size: (u32, u32),
    whole: (u32, u32),
    /// Another shape or other colours for a picture, and then video from that.
    convert: Work,
    encode: Work,
    /// The picture that becomes video, and one that only is so in part.
    now: Surface,
    mixed: Surface,
    /// Pictures as they look where the video is seen.
    seen: Vec<Surface>,
    out: Id,
    blocks: Option<Blocks>,
    mixes: bool,
    small: Small,
    /// Only makes pictures that follow on two others, which may be the same one.
    twice: bool,
    headers: c_uint,
    last: Option<Known>,
    /// What was made, but nobody has yet.
    made: Option<Known>,
    keys: u16,
}

impl Maker {
    /// For screens of that size, with the best kind of video that both sides know.
    pub fn new(size: (u32, u32), kinds: &[Kind]) -> Result<Self> {
        let mut why = None;
        for chip in Chip::all() {
            match Self::with(&chip, size, kinds) {
                Ok(m) => return Ok(m),
                Err(e) => why = Some(e),
            }
        }
        Err(why.unwrap_or_else(|| anyhow::anyhow!("no graphics chip")))
    }

    pub fn with(chip: &Arc<Chip>, size: (u32, u32), kinds: &[Kind]) -> Result<Self> {
        let mut why = None;
        for &kind in kinds {
            for entry in [ENTRY_ENCODE_LOW_POWER, ENTRY_ENCODE] {
                match Self::on(chip, kind, entry, size) {
                    Ok(Some(m)) => return Ok(m),
                    Ok(None) => {}
                    Err(e) => why = Some(e),
                }
            }
        }
        Err(why.unwrap_or_else(|| anyhow::anyhow!("the graphics chip makes no video")))
    }

    pub fn chip(&self) -> &Arc<Chip> {
        &self.encode.chip
    }

    fn on(chip: &Arc<Chip>, kind: Kind, entry: c_int, size: (u32, u32)) -> Result<Option<Self>> {
        let profile = match kind {
            Kind::Hevc => PROFILE_HEVC_MAIN,
            Kind::H264 => PROFILE_H264_HIGH,
        };
        let kinds = [ATTRIBUTE_FORMAT, ATTRIBUTE_RATE_CONTROL, ATTRIBUTE_HEADERS, ATTRIBUTE_DIRECTION, ATTRIBUTE_REGIONS];
        let Some([format, control, headers, direction, regions]) = chip.attributes(profile, entry, kinds) else {
            return Ok(None);
        };
        if format & FORMAT_YUV420 == 0 || control & RATE_CONTROL_OFF == 0 {
            return Ok(None);
        }
        let blocks = match kind {
            Kind::H264 => None,
            Kind::Hevc => match chip.attributes(profile, entry, Blocks::KINDS).and_then(Blocks::read) {
                Some(b) => Some(b),
                None => return Ok(None),
            },
        };
        let block = blocks.map_or(16, |b| 1 << b.smallest);
        let whole = (size.0.next_multiple_of(block), size.1.next_multiple_of(block));
        let headers = headers & (HEADERS_SEQUENCE | HEADERS_SLICE);
        let picture = || chip.surface(FORMAT_YUV420, whole, &mut [SurfaceAttribute::number(SURFACE_PIXELS, NV12 as usize)]);
        let (now, mixed) = (picture()?, picture()?);
        let seen = (0..2).map(|_| chip.surface(FORMAT_YUV420, whole, &mut [])).collect::<Result<Vec<_>>>()?;
        let mut set = [
            Attribute { kind: ATTRIBUTE_FORMAT, value: FORMAT_YUV420 },
            Attribute { kind: ATTRIBUTE_RATE_CONTROL, value: RATE_CONTROL_OFF },
            Attribute { kind: ATTRIBUTE_HEADERS, value: headers },
        ];
        let set = if headers == 0 { &mut set[..2] } else { &mut set[..] };
        let mut onto = [now.id, mixed.id, seen[0].id, seen[1].id];
        let encode = chip.work(profile, entry, set, whole, &mut onto)?;
        let mut set = [Attribute { kind: ATTRIBUTE_FORMAT, value: FORMAT_YUV420 }];
        let convert = chip.work(PROFILE_NONE, ENTRY_CONVERT, &mut set, whole, &mut onto[..2])?;
        let out = encode.room(BUFFER_CODED, (whole.0 * whole.1 * 3 / 2 + 65536) as usize, null_mut())?;
        let twice = direction & DIRECTION_BOTH != 0;
        // Blocks have to say how fine they are, and that is told in headers of ours.
        let mixes = headers & HEADERS_SEQUENCE != 0 && regions & 0xff >= 3;
        let small = Small::new(chip, (whole.0 / Small::PART, whole.1 / Small::PART))?;
        Ok(Some(Self {
            kind, size, whole, convert, encode, now, mixed, seen, out, blocks, mixes, small, twice, headers,
            last: None, made: None, keys: 0,
        }))
    }

    /// How many tiles there are next to each other, and on top of each other.
    pub fn tiles(&self) -> (usize, usize) {
        (self.whole.0.div_ceil(TILE) as usize, self.whole.1.div_ceil(TILE) as usize)
    }

    /// Whether it can do [`Part::Finer`].
    pub fn mixes(&self) -> bool {
        self.mixes
    }

    /// The next picture.
    pub fn look_at(&mut self, from: &Surface) -> Result<()> {
        let whole = |s: (u32, u32)| Rectangle { x: 0, y: 0, width: s.0 as u16, height: s.1 as u16 };
        let (all, to) = (whole(from.size), whole(self.size));
        // SAFETY: numbers, and pointers to nothing.
        let mut p: Convert = unsafe { std::mem::zeroed() };
        (p.surface, p.surface_region, p.output_region) = (from.id, &all, &to);
        let (colours, range) = if from.format == FORMAT_RGB32 { (COLOURS_SRGB, RANGE_FULL) } else { (COLOURS_BT709, RANGE_REDUCED) };
        (p.surface_colours, p.output_colours, p.output_background) = (colours, COLOURS_BT709, 0xff00_0000);
        (p.input_properties.range, p.output_properties.range) = (range, RANGE_REDUCED);
        p.filter_flags = if from.size == self.size { 0 } else { SCALE_WELL };
        let b = self.convert.buffer(BUFFER_CONVERT, &[p])?;
        self.convert.run(self.now.id, vec![b])
    }

    /// Which tiles are not as they were when this was called last. Only what nobody could see
    /// is missing.
    pub fn changed(&mut self) -> Result<Vec<bool>> {
        let (size, wide) = (self.small.size, self.tiles().0);
        let new = self.small.look_at(&self.now)?;
        let mut changed = vec![false; wide * self.tiles().1];
        const EACH: usize = (TILE / Small::PART) as usize;
        // The colours come after the light, with half as many lines.
        let row = |y: usize| if y < size.1 as usize { y / EACH } else { (y - size.1 as usize) / (EACH / 2) };
        for (y, (a, b)) in new.chunks_exact(size.0 as usize).zip(self.small.known.chunks_exact(size.0 as usize)).enumerate() {
            for (x, (a, b)) in a.chunks(EACH).zip(b.chunks(EACH)).enumerate() {
                changed[row(y) * wide + x] |= a != b;
            }
        }
        // Not the others: they may change a little again and again.
        for (y, (a, b)) in new.chunks_exact(size.0 as usize).zip(self.small.known.chunks_exact_mut(size.0 as usize)).enumerate() {
            for (x, (a, b)) in a.chunks(EACH).zip(b.chunks_mut(EACH)).enumerate() {
                if changed[row(y) * wide + x] {
                    b.copy_from_slice(a);
                }
            }
        }
        Ok(changed)
    }

    /// How much there is to see on each tile: how different its pixels are from the next ones.
    pub fn detail(&self) -> Vec<u32> {
        let ((w, h), wide) = (self.small.size, self.tiles().0);
        let (w, h) = (w as usize, h as usize);
        const EACH: usize = (TILE / Small::PART) as usize;
        let mut all = vec![0; wide * self.tiles().1];
        let light = &self.small.known[..w * h];
        for (y, line) in light.chunks_exact(w).enumerate() {
            let below = light.get((y + 1) * w..(y + 2) * w).unwrap_or(line);
            for (x, (a, b)) in line.chunks(EACH).zip(below.chunks(EACH)).enumerate() {
                let next = a.windows(2).map(|p| u32::from(p[0].abs_diff(p[1]))).sum::<u32>();
                all[y / EACH * wide + x] += next + a.iter().zip(b).map(|(a, b)| u32::from(a.abs_diff(*b))).sum::<u32>();
            }
        }
        all
    }

    fn area(&self, p: &Patch) -> Rectangle {
        let of = |r: &Range<usize>, all: u32| (r.start as u32 * TILE, (r.end as u32 * TILE).min(all));
        let ((x, right), (y, bottom)) = (of(&p.cols, self.whole.0), of(&p.rows, self.whole.1));
        Rectangle { x: x as i16, y: y as i16, width: (right - x) as u16, height: (bottom - y) as u16 }
    }

    /// Puts parts of the picture on top of what is seen over there.
    fn mix(&self, only: &[Patch], seen: Id) -> Result<()> {
        let c = self.chip();
        let (mut from, mut to) = (CopyObject::surface(seen), CopyObject::surface(self.mixed.id));
        // Exactly, so that there is nothing to do for the encoder.
        // SAFETY: both are ours, and have the same size.
        c.check("copy a picture", unsafe { (c.lib.vaCopy)(c.dpy, &mut to, &mut from, 0) })?;
        for p in only {
            let area = self.area(p);
            // SAFETY: numbers, and pointers to nothing.
            let mut p: Convert = unsafe { std::mem::zeroed() };
            (p.surface, p.surface_region, p.output_region) = (self.now.id, &area, &area);
            (p.surface_colours, p.output_colours) = (COLOURS_BT709, COLOURS_BT709);
            (p.input_properties.range, p.output_properties.range) = (RANGE_REDUCED, RANGE_REDUCED);
            let b = self.convert.buffer(BUFFER_CONVERT, &[p])?;
            self.convert.run(self.mixed.id, vec![b])?;
        }
        Ok(())
    }

    /// Video of the picture last looked at. From 0 to 51, less is better. May be done again
    /// with another `qp` or part of it; the one that is sent has to be told to
    /// [`keep`](Self::keep).
    pub fn make(&mut self, key: bool, qp: i32, part: Part) -> Result<Vec<u8>> {
        let last = self.last.filter(|_| !key);
        let from = match (part, last) {
            (Part::Only(only) | Part::Finer(only, ..), Some(l)) => {
                self.mix(only, self.seen[l.at].id)?;
                self.mixed.id
            }
            _ => self.now.id,
        };
        let at = self.last.map_or(0, |l| 1 - l.at);
        let to = Known { at, order: last.map_or(0, |l| l.order + 1) };
        let e = &self.encode;
        let mut what = match self.kind {
            Kind::Hevc => self.hevc(last, to, qp),
            Kind::H264 => self.h264(last, to, qp),
        }?;
        let regions = match part {
            Part::Finer(_, finer, to) => {
                finer.iter().map(|p| Region { area: self.area(p), qp_delta: (to - qp) as i8 }).collect()
            }
            _ => vec![],
        };
        if !regions.is_empty() {
            what.push(e.buffer(BUFFER_MORE, &[Regions::new(&regions)])?);
        }
        e.run(from, what)?;
        self.made = Some(to);
        let (c, mut data) = (&e.chip, vec![]);
        // SAFETY: what the chip has written is there until it is unmapped.
        unsafe {
            c.check("wait for a picture", (c.lib.vaSyncSurface)(c.dpy, from))?;
            let mut at = null_mut();
            c.check("get a picture", (c.lib.vaMapBuffer)(c.dpy, self.out, &mut at))?;
            let mut s = at.cast::<Segment>().cast_const();
            let mut bad = false;
            while let Some(seg) = s.as_ref() {
                bad |= seg.status & 0x8000 != 0;
                data.extend_from_slice(std::slice::from_raw_parts(seg.buf, seg.size as usize));
                s = seg.next;
            }
            c.check("take a picture", (c.lib.vaUnmapBuffer)(c.dpy, self.out))?;
            if bad || data.is_empty() {
                bail!("the graphics chip made no picture");
            }
        }
        Ok(data)
    }

    /// The picture made last is on its way: the next one follows on it.
    pub fn keep(&mut self) {
        self.last = self.made.take().or(self.last);
        if self.last.is_some_and(|l| l.order == 0) {
            self.keys = self.keys.wrapping_add(1);
        }
    }

    fn header(&self, kind: u32, units: &[Bits], what: &mut Vec<Id>) -> Result<()> {
        let mut data = vec![];
        let mut bits = 0;
        for u in units {
            let (d, n) = u.unit();
            bits = data.len() as u32 * 8 + n;
            data.extend(d);
        }
        let h = Header { kind, bit_length: bits, has_emulation_bytes: 1, reserved: [0; 4] };
        what.push(self.encode.buffer(BUFFER_HEADER, &[h])?);
        what.push(self.encode.buffer(BUFFER_HEADER_DATA, &data)?);
        Ok(())
    }

    fn level(&self) -> u32 {
        // Ten times the level: 4.1 is for the usual screens, 5.1 for the largest that come here.
        if self.whole.0 * self.whole.1 <= 1920 * 1088 { 41 } else { 51 }
    }

    fn hevc(&self, last: Option<Known>, to: Known, qp: i32) -> Result<Vec<Id>> {
        let (b, level, key) = (self.blocks.unwrap(), self.level() * 3, last.is_none());
        let (w, h) = self.whole;
        let mut what = vec![];
        if key {
            let s = SequenceHevc {
                general_profile_idc: 1,
                general_level_idc: level as u8,
                general_tier_flag: 0,
                intra_period: 1 << 30,
                intra_idr_period: 1 << 30,
                ip_period: 1,
                bits_per_second: 0,
                pic_width_in_luma_samples: w as u16,
                pic_height_in_luma_samples: h as u16,
                seq_fields: 1 | (b.smooth as u32) << 10 | (b.amp as u32) << 11 | (b.sao as u32) << 12 | (b.follow as u32) << 15,
                log2_min_luma_coding_block_size_minus3: b.smallest as u8 - 3,
                log2_diff_max_min_luma_coding_block_size: (b.largest - b.smallest) as u8,
                log2_min_transform_block_size_minus2: b.transform.0 as u8 - 2,
                log2_diff_max_min_transform_block_size: (b.transform.1 - b.transform.0) as u8,
                max_transform_hierarchy_depth_inter: b.depth.0 as u8,
                max_transform_hierarchy_depth_intra: b.depth.1 as u8,
                pcm: [0; 4],
                vui_parameters_present_flag: 0,
                vui_fields: 0,
                aspect_ratio_idc: 0,
                sar_width: 0,
                sar_height: 0,
                vui_num_units_in_tick: 0,
                vui_time_scale: 0,
                min_spatial_segmentation_idc: 0,
                max_bytes_per_pic_denom: 0,
                max_bits_per_min_cu_denom: 0,
                scc_fields: 0,
                reserved: [0; 7],
            };
            what.push(self.encode.buffer(BUFFER_SEQUENCE, &[s])?);
        }
        let mut refs = [PictureHevc::NONE; 15];
        if let Some(l) = last {
            refs[0] = PictureHevc { id: self.seen[l.at].id, order: l.order as i32, flags: PictureHevc::BEFORE, reserved: [0; 4] };
        }
        // Follows on none, on one before it, or on two.
        let coding = if key { 1 } else if self.twice { 3 } else { 2 };
        let p = PictureParametersHevc {
            decoded_curr_pic: PictureHevc { id: self.seen[to.at].id, order: to.order as i32, flags: 0, reserved: [0; 4] },
            reference_frames: refs,
            coded_buf: self.out,
            collocated_ref_pic_index: if key || !b.follow { 0xff } else { 0 },
            last_picture: 0,
            pic_init_qp: MIDDLE_QP as u8,
            diff_cu_qp_delta_depth: 0,
            pps_cb_qp_offset: 0,
            pps_cr_qp_offset: 0,
            num_tile_columns_minus1: 0,
            num_tile_rows_minus1: 0,
            column_width_minus1: [0; 19],
            row_height_minus1: [0; 21],
            log2_parallel_merge_level_minus2: 0,
            ctu_max_bitsize_allowed: 0,
            num_ref_idx_l0_default_active_minus1: 0,
            num_ref_idx_l1_default_active_minus1: 0,
            slice_pic_parameter_set_id: 0,
            nal_unit_type: if key { 19 } else { 1 },
            pic_fields: key as u32 | coding << 1 | 1 << 4 | (b.skip as u32) << 8 | (self.mixes as u32) << 9 | 1 << 16,
            hierarchical_level_plus1: 0,
            byte_reserved: 0,
            scc_fields: 0,
            reserved: [0; 15],
        };
        what.push(self.encode.buffer(BUFFER_PICTURE, std::slice::from_ref(&p))?);
        if key && self.headers & HEADERS_SEQUENCE != 0 {
            self.header(HEADER_SEQUENCE, &self.hevc_sets(level), &mut what)?;
        }
        let kind = if key { 2 } else if self.twice { 0 } else { 1 };
        let none = [PictureHevc::NONE; 15];
        let blank = WeightsHevc { delta_luma_weight: [0; 15], luma_offset: [0; 15], delta_chroma_weight: [[0; 2]; 15], chroma_offset: [[0; 2]; 15] };
        let ctu = 1 << b.largest;
        if self.headers & HEADERS_SLICE != 0 {
            let mut s = Bits::default();
            // What it is, and that it is all of a picture.
            s.u(1, 0).u(6, p.nal_unit_type.into()).u(6, 0).u(3, 1).u(1, 1);
            if key {
                s.u(1, 0);
            }
            s.ue(0);
            s.ue(kind);
            if !key {
                // Its number, and that the one before is all it follows on.
                s.u(8, to.order & 255).u(1, 0).ue(1).ue(0).ue(0).u(1, 1);
                if b.follow {
                    s.u(1, 1);
                }
            }
            if b.sao {
                s.u(2, 3);
            }
            if !key {
                s.u(1, 0);
                if self.twice {
                    s.u(1, 0);
                    if b.follow {
                        s.u(1, 1);
                    }
                }
                s.ue(0);
            }
            s.se(qp - MIDDLE_QP).u(1, 0).align();
            self.header(HEADER_SLICE, &[s], &mut what)?;
        }
        let s = SliceHevc {
            slice_segment_address: 0,
            num_ctu_in_slice: w.div_ceil(ctu) * h.div_ceil(ctu),
            slice_type: kind as u8,
            slice_pic_parameter_set_id: 0,
            num_ref_idx_l0_active_minus1: 0,
            num_ref_idx_l1_active_minus1: 0,
            list0: if key { none } else { refs },
            list1: if self.twice && !key { refs } else { none },
            luma_log2_weight_denom: 0,
            delta_chroma_log2_weight_denom: 0,
            weights: [blank; 2],
            max_num_merge_cand: 5,
            slice_qp_delta: (qp - MIDDLE_QP) as i8,
            slice_cb_qp_offset: 0,
            slice_cr_qp_offset: 0,
            slice_beta_offset_div2: 0,
            slice_tc_offset_div2: 0,
            slice_fields: 1 | ((b.follow && !key) as u32) << 4 | (b.sao as u32 * 3) << 5 | ((self.twice && !key) as u32) << 13,
            pred_weight_table: [0; 2],
            reserved: [0; 6],
        };
        what.push(self.encode.buffer(BUFFER_SLICE, &[s])?);
        Ok(what)
    }

    /// What to know before the first picture.
    fn hevc_sets(&self, level: u32) -> [Bits; 3] {
        let b = self.blocks.unwrap();
        let begin = |kind: u32| {
            let mut s = Bits::default();
            s.u(1, 0).u(6, kind).u(6, 0).u(3, 1);
            s
        };
        let profile = |s: &mut Bits| {
            // Main, whole pictures, one after the other.
            s.u(8, 1).u(32, 0x6000_0000).u(4, 0b1011).zeros(44).u(8, level);
        };
        // One picture is kept, and each is shown at once.
        let keeps = |s: &mut Bits| {
            s.ue(1).ue(0).ue(0);
        };
        let mut video = begin(32);
        video.u(4, 0).u(2, 3).u(6, 0).u(3, 0).u(1, 1).u(16, 0xffff);
        profile(&mut video);
        video.u(1, 1);
        keeps(&mut video);
        video.u(6, 0).ue(0).u(1, 0).u(1, 0).align();

        let mut seq = begin(33);
        seq.u(4, 0).u(3, 0).u(1, 1);
        profile(&mut seq);
        seq.ue(0).ue(1).ue(self.whole.0).ue(self.whole.1);
        let cut = ((self.whole.0 - self.size.0) / 2, (self.whole.1 - self.size.1) / 2);
        seq.flag(cut != (0, 0));
        if cut != (0, 0) {
            seq.ue(0).ue(cut.0).ue(0).ue(cut.1);
        }
        seq.ue(0).ue(0).ue(4).u(1, 1);
        keeps(&mut seq);
        seq.ue(b.smallest - 3).ue(b.largest - b.smallest).ue(b.transform.0 - 2).ue(b.transform.1 - b.transform.0);
        seq.ue(b.depth.0).ue(b.depth.1).u(1, 0).flag(b.amp).flag(b.sao).u(1, 0);
        seq.ue(0).u(1, 0).flag(b.follow).flag(b.smooth).u(1, 1);
        // Neither shape nor edges of the pixels; the colours; nothing of fields, windows and time.
        seq.u(2, 0).u(1, 1).u(3, 5).u(1, 0).u(1, 1).u(8, BT709).u(8, SRGB).u(8, BT709).u(1, 0).u(3, 0).u(1, 0).u(1, 0);
        // How far things move at most.
        seq.u(1, 1).u(1, 0).u(1, 1).u(1, 1).ue(0).ue(0).ue(0).ue(15).ue(15);
        seq.u(1, 0).align();

        let mut pic = begin(34);
        pic.ue(0).ue(0).u(1, 0).u(1, 0).u(3, 0).u(1, 0).u(1, 0).ue(0).ue(0).se(0).u(1, 0).flag(b.skip).flag(self.mixes);
        if self.mixes {
            pic.ue(0);
        }
        pic.se(0).se(0).u(1, 0).u(2, 0).u(1, 0).u(2, 0).u(1, 1).u(1, 0).u(1, 0).u(1, 0).ue(0).u(1, 0).u(1, 0).align();
        [video, seq, pic]
    }

    fn h264(&self, last: Option<Known>, to: Known, qp: i32) -> Result<Vec<Id>> {
        let (key, level) = (last.is_none(), self.level());
        let (w, h) = (self.whole.0 / 16, self.whole.1 / 16);
        let cut = ((self.whole.0 - self.size.0) / 2, (self.whole.1 - self.size.1) / 2);
        let mut what = vec![];
        if key {
            let s = SequenceH264 {
                seq_parameter_set_id: 0,
                level_idc: level as u8,
                intra_period: 1 << 30,
                intra_idr_period: 1 << 30,
                ip_period: 1,
                bits_per_second: 0,
                max_num_ref_frames: 1,
                picture_width_in_mbs: w as u16,
                picture_height_in_mbs: h as u16,
                // 4:2:0, whole pictures, eight bits for their number, which is also their order.
                seq_fields: 1 | 1 << 2 | 1 << 5 | 4 << 6 | 2 << 10,
                bit_depth_luma_minus8: 0,
                bit_depth_chroma_minus8: 0,
                num_ref_frames_in_pic_order_cnt_cycle: 0,
                offset_for_non_ref_pic: 0,
                offset_for_top_to_bottom_field: 0,
                offset_for_ref_frame: [0; 256],
                frame_cropping_flag: (cut != (0, 0)) as u8,
                frame_crop: [0, cut.0, 0, cut.1],
                vui_parameters_present_flag: 0,
                vui_fields: 0,
                aspect_ratio_idc: 0,
                sar_width: 0,
                sar_height: 0,
                num_units_in_tick: 0,
                time_scale: 0,
                reserved: [0; 4],
            };
            what.push(self.encode.buffer(BUFFER_SEQUENCE, &[s])?);
        }
        let picture = |k: Known, flags| {
            let order = k.order as i32 * 2;
            PictureH264 { id: self.seen[k.at].id, frame_idx: k.order & 255, flags, top: order, bottom: order, reserved: [0; 4] }
        };
        let mut refs = [PictureH264::NONE; 32];
        if let Some(l) = last {
            refs[0] = picture(l, PictureH264::SHORT_TERM);
        }
        let p = PictureParametersH264 {
            curr_pic: picture(to, 0),
            reference_frames: refs[..16].try_into().unwrap(),
            coded_buf: self.out,
            pic_parameter_set_id: 0,
            seq_parameter_set_id: 0,
            last_picture: 0,
            frame_num: to.order as u16 & 255,
            pic_init_qp: MIDDLE_QP as u8,
            num_ref_idx_l0_active_minus1: 0,
            num_ref_idx_l1_active_minus1: 0,
            chroma_qp_index_offset: 0,
            second_chroma_qp_index_offset: 0,
            // CABAC and larger blocks.
            pic_fields: key as u32 | 1 << 1 | 1 << 3 | 1 << 8,
            reserved: [0; 4],
        };
        what.push(self.encode.buffer(BUFFER_PICTURE, std::slice::from_ref(&p))?);
        if key && self.headers & HEADERS_SEQUENCE != 0 {
            let mut seq = Bits::default();
            // High, without what only makes it slow.
            seq.u(8, 0x67).u(8, 100).u(8, 0x0c).u(8, level);
            seq.ue(0).ue(1).ue(0).ue(0).u(2, 0).ue(4).ue(2).ue(1).u(1, 0).ue(w - 1).ue(h - 1).u(2, 3);
            seq.flag(cut != (0, 0));
            if cut != (0, 0) {
                seq.ue(0).ue(cut.0).ue(0).ue(cut.1);
            }
            seq.u(1, 1).u(2, 0).u(1, 1).u(3, 5).u(1, 0).u(1, 1).u(8, BT709).u(8, SRGB).u(8, BT709).u(1, 0).u(1, 0).u(2, 0).u(1, 0);
            // Each picture is shown at once.
            seq.u(1, 1).u(1, 1).ue(0).ue(0).ue(15).ue(15).ue(0).ue(1).align();
            let mut pic = Bits::default();
            pic.u(8, 0x68).ue(0).ue(0).u(1, 1).u(1, 0).ue(0).ue(0).ue(0).u(3, 0).se(0).se(0).se(0).u(3, 0).u(1, 1).u(1, 0).se(0).align();
            self.header(HEADER_SEQUENCE, &[seq, pic], &mut what)?;
        }
        let blank = || WeightsH264 { luma_flag: 0, luma_weight: [0; 32], luma_offset: [0; 32], chroma_flag: 0, chroma_weight: [[0; 2]; 32], chroma_offset: [[0; 2]; 32] };
        if self.headers & HEADERS_SLICE != 0 {
            let mut s = Bits::default();
            s.u(8, if key { 0x65 } else { 0x41 }).ue(0).ue(if key { 7 } else { 5 }).ue(0).u(8, to.order & 255);
            if key {
                s.ue(u32::from(self.keys & 1)).u(2, 0);
            } else {
                s.u(1, 0).u(1, 0).u(1, 0).ue(0);
            }
            s.se(qp - MIDDLE_QP);
            self.header(HEADER_SLICE, &[s], &mut what)?;
        }
        let s = SliceH264 {
            macroblock_address: 0,
            num_macroblocks: w * h,
            macroblock_info: NONE,
            slice_type: if key { 2 } else { 0 },
            pic_parameter_set_id: 0,
            idr_pic_id: self.keys & 1,
            pic_order_cnt_lsb: 0,
            delta_pic_order_cnt_bottom: 0,
            delta_pic_order_cnt: [0; 2],
            direct_spatial_mv_pred_flag: 0,
            num_ref_idx_active_override_flag: 0,
            num_ref_idx_l0_active_minus1: 0,
            num_ref_idx_l1_active_minus1: 0,
            list0: refs,
            list1: [PictureH264::NONE; 32],
            luma_log2_weight_denom: 0,
            chroma_log2_weight_denom: 0,
            weights: [blank(), blank()],
            cabac_init_idc: 0,
            slice_qp_delta: (qp - MIDDLE_QP) as i8,
            disable_deblocking_filter_idc: 0,
            slice_alpha_c0_offset_div2: 0,
            slice_beta_offset_div2: 0,
            reserved: [0; 4],
        };
        what.push(self.encode.buffer(BUFFER_SLICE, &[s])?);
        Ok(what)
    }
}

/// A picture so small that it does not take long to look at all of it.
struct Small {
    size: (u32, u32),
    there: Surface,
    here: Image,
    scale: Work,
    known: Vec<u8>,
}

impl Small {
    /// Each of its pixels is what so many by so many are on average.
    const PART: u32 = 4;

    fn new(chip: &Arc<Chip>, size: (u32, u32)) -> Result<Self> {
        let there = chip.surface(FORMAT_YUV420, size, &mut [SurfaceAttribute::number(SURFACE_PIXELS, NV12 as usize)])?;
        let mut set = [Attribute { kind: ATTRIBUTE_FORMAT, value: FORMAT_YUV420 }];
        let scale = chip.work(PROFILE_NONE, ENTRY_CONVERT, &mut set, size, &mut [there.id])?;
        let mut here = Image::default();
        let mut format = ImageFormat { fourcc: NV12, byte_order: 1, bits_per_pixel: 12, ..Default::default() };
        let (w, h) = (size.0 as c_int, size.1 as c_int);
        // SAFETY: only makes room.
        chip.check("room for a small picture", unsafe { (chip.lib.vaCreateImage)(chip.dpy, &mut format, w, h, &mut here) })?;
        Ok(Self { size, there, here, scale, known: vec![0; (size.0 * size.1 * 3 / 2) as usize] })
    }

    /// How light it is, line by line, and then its colours.
    fn look_at(&self, from: &Surface) -> Result<Vec<u8>> {
        let (c, (w, h)) = (&self.scale.chip, self.size);
        // SAFETY: numbers, and pointers to nothing.
        let mut p: Convert = unsafe { std::mem::zeroed() };
        p.surface = from.id;
        let b = self.scale.buffer(BUFFER_CONVERT, &[p])?;
        self.scale.run(self.there.id, vec![b])?;
        let mut all = Vec::with_capacity(self.known.len());
        // SAFETY: the image is ours, and is read within its size.
        unsafe {
            c.check("read a small picture", (c.lib.vaGetImage)(c.dpy, self.there.id, 0, 0, w, h, self.here.id))?;
            let mut at = null_mut();
            c.check("reach a small picture", (c.lib.vaMapBuffer)(c.dpy, self.here.buf, &mut at))?;
            for (plane, lines) in [h, h / 2].into_iter().enumerate() {
                let from = at.cast::<u8>().add(self.here.offsets[plane] as usize);
                for y in 0..lines as usize {
                    let line = std::slice::from_raw_parts(from.add(y * self.here.pitches[plane] as usize), w as usize);
                    all.extend_from_slice(line);
                }
            }
            c.check("leave a small picture", (c.lib.vaUnmapBuffer)(c.dpy, self.here.buf))?;
        }
        Ok(all)
    }
}

impl Drop for Small {
    fn drop(&mut self) {
        let c = &self.scale.chip;
        // SAFETY: made by us, and not used any more.
        unsafe { (c.lib.vaDestroyImage)(c.dpy, self.here.id) };
    }
}

impl Drop for Maker {
    fn drop(&mut self) {
        // SAFETY: made by us, and not used any more.
        unsafe { (self.encode.chip.lib.vaDestroyBuffer)(self.encode.chip.dpy, self.out) };
    }
}

#[cfg(test)]
mod tests {
    use std::{io::Read, time::{Duration, Instant}};

    use super::{super::grain::patches, *};

    #[test]
    #[ignore = "needs a graphics chip that makes video"]
    fn pixels_come_back_as_they_were() {
        let chip = Chip::all().next().unwrap();
        for (w, h) in [(1920, 1080), (1366, 768)] {
            let px: Vec<u8> = (0..w * h).flat_map(|i| { let (x, y) = (i % w, i / w); [x as u8, y as u8, (x / 256 + y / 256 * 16) as u8, 0] }).collect();
            let s = chip.canvas((w, h)).unwrap();
            s.fill(&px).unwrap();
            let back = s.read().unwrap();
            let wrong = px.chunks_exact(4).zip(back.chunks_exact(4)).filter(|(a, b)| a[..3] != b[..3]).count();
            println!("{w}x{h}: {wrong} wrong; {:?} became {:?}", &px[4000..4008], &back[4000..4008]);
            assert_eq!(wrong, 0);
        }
    }

    #[test]
    #[ignore = "needs a graphics chip that makes video"]
    fn a_pixel_that_changes_is_noticed() {
        let (w, h) = (1366usize, 768usize);
        let mut px: Vec<u8> = (0..w * h).flat_map(|i| [if (i % w / 7 + i / w / 11) % 2 == 0 { 250 } else { (i * 7919 % 251) as u8 }; 4]).collect();
        let mut m = Maker::new((w as u32, h as u32), &[Kind::H264]).unwrap();
        let canvas = m.chip().canvas((w as u32, h as u32)).unwrap();
        let mut look = |px: &[u8]| {
            canvas.fill(px).unwrap();
            let t = Instant::now();
            m.look_at(&canvas).unwrap();
            (m.changed().unwrap().iter().enumerate().filter(|c| *c.1).map(|c| c.0).collect::<Vec<_>>(), t.elapsed())
        };
        assert_eq!(look(&px).0.len(), 22 * 12, "all of it is new");
        let mut time = Duration::ZERO;
        for n in 0..50 {
            assert!(look(&px).0.is_empty(), "nothing has changed");
            // Lighter or darker, or another colour, which takes a few more to be seen.
            let (x, y) = (n * 7919 % (w - 4), n * 5003 % (h - 4));
            for i in 0..if n % 2 == 0 { 1 } else { 16 } {
                let at = ((y + i / 4) * w + x + i % 4) * 4;
                let to = if px[at] > 128 { px[at] - 50 } else { px[at] + 50 };
                if n % 2 == 0 { px[at..at + 3].fill(to) } else { px[at + 2] ^= 128 }
            }
            let (new, t) = look(&px);
            assert!(new.contains(&(y / 64 * 22 + x / 64)) && new.len() <= 4, "{x} {y}: {new:?}");
            time += t;
        }
        println!("{:.2} ms each", time.as_secs_f64() * 1e3 / 50.0);
    }

    /// How well the detail tells what a part takes. `SCENE` is a recording, 1920x1080.
    #[test]
    #[ignore = "needs a graphics chip and a recording"]
    fn detail_tells_the_size() {
        let file = std::env::var("SCENE").unwrap();
        let args = ["-loglevel", "error", "-i", &file, "-f", "rawvideo", "-pix_fmt", "bgr0", "-"];
        let mut p = std::process::Command::new("ffmpeg").args(args).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut out = p.stdout.take().unwrap();
        for kind in [Kind::Hevc, Kind::H264] {
            let mut m = Maker::new((1920, 1080), &[kind]).unwrap();
            let canvas = m.chip().canvas((1920, 1080)).unwrap();
            let (mut px, mut n) = (vec![0u8; 1920 * 1080 * 4], 0);
            while n < 600 && out.read_exact(&mut px).is_ok() {
                n += 1;
                if ![10, 150, 300, 400, 500].contains(&n) {
                    continue;
                }
                canvas.fill(&px).unwrap();
                m.look_at(&canvas).unwrap();
                m.changed().unwrap();
                let detail = m.detail();
                m.make(true, 48, Part::All).unwrap();
                m.keep();
                let nothing = m.make(false, 27, Part::Only(&[])).unwrap().len();
                let mut rows = vec![];
                for from in (0..510).step_by(15) {
                    let to = (from + 15).min(510);
                    let of = |qp, m: &mut Maker| m.make(false, qp, Part::Only(&patches(from..to, 30))).unwrap().len() - nothing;
                    rows.push((detail[from..to].iter().sum::<u32>() as f64, of(27, &mut m) as f64, of(20, &mut m) as f64));
                }
                let all = m.make(false, 27, Part::All).unwrap().len();
                let k = rows.iter().map(|r| r.1).sum::<f64>() / rows.iter().map(|r| r.0).sum::<f64>();
                let fine = rows.iter().map(|r| r.2).sum::<f64>() / rows.iter().map(|r| r.1).sum::<f64>();
                println!("{kind:?} {n}: {k:.3} bytes each, {fine:.2} times that to be fine; all of it at once {all}, in parts {}", rows.iter().map(|r| r.1).sum::<f64>());
                println!("   {}", rows.iter().map(|r| format!("{:.0}/{:.0}", r.0 * k, r.1)).collect::<Vec<_>>().join(" "));
            }
            p = std::process::Command::new("ffmpeg").args(args).stdout(std::process::Stdio::piped()).spawn().unwrap();
            out = p.stdout.take().unwrap();
        }
        let _ = p.kill();
        let _ = p.wait();
    }
}
