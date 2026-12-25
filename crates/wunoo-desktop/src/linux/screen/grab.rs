//! Pictures of one monitor, from X11.

use std::{
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::{Arc, atomic::{AtomicI32, Ordering::SeqCst}},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use x11rb::{
    connection::Connection,
    protocol::{
        Event, damage::{ConnectionExt as _, ReportLevel}, dri3::ConnectionExt as _, randr::ConnectionExt as _,
        shm::{self, ConnectionExt as _}, sync::ConnectionExt as _, xfixes::ConnectionExt as _,
        xproto::{ConnectionExt as _, CreateGCAux, ImageFormat, SubwindowMode},
    },
    rust_connection::RustConnection,
};

use super::{Source, va::{Chip, Surface}};

/// Not everything that draws says so, and monitors may be turned or changed.
const LOOK_ANYWAY: Duration = Duration::from_millis(500);

pub type Area = (i16, i16, u16, u16);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum News {
    Nothing,
    Drawn,
    /// Nobody said so, but it is time to look.
    Perhaps,
    /// The monitor has another size, and all has to begin again.
    Resized,
}

/// How the picture of the screen gets here.
enum Way {
    /// The display server copies it to where the graphics chip reaches it. The processor has
    /// nothing to do with that, and other programs do not have to wait for it.
    Card { surface: Surface, pixmap: u32, gc: u32, fence: Fence },
    Memory(Shared),
}

pub struct Grabber {
    conn: RustConnection,
    root: u32,
    depth: u8,
    damage: u32,
    drawn: u32,
    area: Area,
    /// Not before anyone has said who it is for.
    way: Option<Way>,
    looked: Instant,
}

impl Grabber {
    pub fn new() -> Result<Self> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
            bail!("This computer cannot show its screen yet, because it uses Wayland");
        }
        let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
        let s = &conn.setup().roots[screen];
        let (root, depth) = (s.root, s.root_depth);
        if !conn.setup().pixmap_formats.iter().any(|f| f.depth == depth && f.bits_per_pixel == 32) {
            bail!("This computer cannot show its screen with so few colours");
        }
        conn.xfixes_query_version(5, 0)?.reply()?;
        conn.damage_query_version(1, 1)?.reply()?;
        let (damage, drawn) = (conn.generate_id()?, conn.generate_id()?);
        conn.damage_create(damage, root, ReportLevel::NON_EMPTY)?.check()?;
        conn.xfixes_create_region(drawn, &[])?;
        let area = monitor(&conn, root)?;
        Ok(Self { conn, root, depth, damage, drawn, area, way: None, looked: Instant::now() })
    }

    pub fn area(&self) -> Area {
        self.area
    }
}

impl Source for Grabber {
    fn size(&self) -> (u32, u32) {
        (self.area.2.into(), self.area.3.into())
    }

    /// Makes pictures for `chip`, if it is the one that also draws the screen. Otherwise, or
    /// without one, they are for anyone.
    fn work_for(&mut self, chip: Option<&Arc<Chip>>) -> Result<()> {
        self.way = Some(Way::new(&self.conn, self.root, self.depth, self.area, chip)?);
        Ok(())
    }

    /// Waits until something on the monitor was drawn, but not longer than that.
    fn changed(&mut self, wait: Duration) -> Result<News> {
        let until = Instant::now() + wait;
        loop {
            let mut told = false;
            while let Some(e) = self.conn.poll_for_event()? {
                told |= matches!(e, Event::DamageNotify(_));
            }
            if told {
                self.conn.damage_subtract(self.damage, 0u32, self.drawn)?;
                let r = self.conn.xfixes_fetch_region(self.drawn)?.reply()?;
                let (x, y, w, h) = self.area;
                let (left, top) = (x as i32, y as i32);
                let here = |r: &x11rb::protocol::xproto::Rectangle| {
                    (r.x as i32) < left + w as i32 && r.x as i32 + r.width as i32 > left
                        && (r.y as i32) < top + h as i32 && r.y as i32 + r.height as i32 > top
                };
                if r.rectangles.iter().any(here) {
                    return Ok(News::Drawn);
                }
            }
            let now = Instant::now();
            if now.duration_since(self.looked) >= LOOK_ANYWAY {
                self.looked = now;
                let area = again(&self.conn, self.root, self.area)?;
                if (area.2, area.3) != (self.area.2, self.area.3) {
                    return Ok(News::Resized);
                }
                self.area = area;
                return Ok(News::Perhaps);
            }
            if now >= until {
                return Ok(News::Nothing);
            }
            let rest = (until - now).min(LOOK_ANYWAY);
            let mut p = libc::pollfd { fd: self.conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one of them.
            unsafe { libc::poll(&mut p, 1, rest.as_micros().div_ceil(1000) as i32) };
        }
    }

    /// The screen as it is now.
    fn take(&mut self) -> Result<Taken<'_>> {
        self.looked = Instant::now();
        let (x, y, w, h) = self.area;
        match self.way.as_mut().context("nobody to take pictures for")? {
            Way::Card { surface, pixmap, gc, fence } => {
                fence.reset();
                self.conn.copy_area(self.root, *pixmap, *gc, x, y, 0, 0, w, h)?;
                self.conn.sync_trigger_fence(fence.id)?;
                self.conn.flush()?;
                if !fence.wait(Duration::from_secs(1)) {
                    bail!("the display does not answer");
                }
                Ok(Taken::Card(surface))
            }
            Way::Memory(s) => {
                let all = ImageFormat::Z_PIXMAP.into();
                self.conn.shm_get_image(self.root, x, y, w, h, !0, all, s.seg, 0)?.reply()?;
                Ok(Taken::Memory(s.bytes()))
            }
        }
    }
}

/// A picture, for as long as no other one is taken.
pub enum Taken<'a> {
    Card(&'a Surface),
    /// Blue, green, red and one byte that does not count for each pixel.
    Memory(&'a [u8]),
}

impl Way {
    fn new(conn: &RustConnection, root: u32, depth: u8, area: Area, chip: Option<&Arc<Chip>>) -> Result<Self> {
        if let Some(chip) = chip {
            match Self::card(conn, root, depth, area, chip) {
                Ok(w) => return Ok(w),
                Err(e) => tracing::info!("pictures of the screen take the long way: {e:#}"),
            }
        }
        conn.shm_query_version()?.reply().context("no shared pictures")?;
        Ok(Self::Memory(Shared::new(conn, area.2 as usize * area.3 as usize * 4)?))
    }

    fn card(conn: &RustConnection, root: u32, depth: u8, (.., w, h): Area, chip: &Arc<Chip>) -> Result<Self> {
        if depth != 24 {
            bail!("{depth} bits for each pixel");
        }
        // The version says what all cards can do, so only trying tells about this one.
        conn.dri3_query_version(1, 2)?.reply().context("no pictures shared by the card")?;
        conn.sync_initialize(3, 1)?.reply()?;
        let (pixmap, gc) = (conn.generate_id()?, conn.generate_id()?);
        conn.create_pixmap(depth, pixmap, root, w, h)?.check()?;
        // With the windows that are on it.
        let with = CreateGCAux::new().subwindow_mode(SubwindowMode::INCLUDE_INFERIORS).graphics_exposures(0);
        conn.create_gc(gc, root, &with)?.check()?;
        let r = conn.dri3_buffers_from_pixmap(pixmap)?.reply()?;
        let [fd] = &r.buffers[..] else { bail!("a picture in {} buffers", r.buffers.len()) };
        // SAFETY: it only asks for the size.
        let bytes = unsafe { libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_END) }.max(0) as u32;
        let planes: Vec<_> = r.offsets.iter().copied().zip(r.strides.iter().copied()).collect();
        tracing::debug!(modifier = format!("{:x}", r.modifier), planes = planes.len(), "screen: shared with the graphics chip");
        let surface = chip.shared((w.into(), h.into()), fd.as_raw_fd(), bytes, r.modifier, &planes)?;
        let fence = Fence::new(conn, root)?;
        Ok(Self::Card { surface, pixmap, gc, fence })
    }
}

/// Tells when the display server has done something, without asking it.
struct Fence {
    id: u32,
    at: *mut AtomicI32,
}
// SAFETY: a number in shared memory.
unsafe impl Send for Fence {}

impl Fence {
    const SIZE: usize = 4096;
    const DONE: i32 = 1;
    const WAITED_FOR: i32 = -1;

    fn new(conn: &RustConnection, root: u32) -> Result<Self> {
        // SAFETY: new memory of that size, which is ours until it is unmapped.
        let (fd, at) = unsafe {
            let fd = libc::memfd_create(c"wunoo".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                bail!("no shared memory: {}", std::io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(fd);
            libc::ftruncate(fd.as_raw_fd(), Self::SIZE as i64);
            let at = libc::mmap(std::ptr::null_mut(), Self::SIZE, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd.as_raw_fd(), 0);
            if at == libc::MAP_FAILED {
                bail!("no shared memory: {}", std::io::Error::last_os_error());
            }
            (fd, at)
        };
        let me = Self { id: conn.generate_id()?, at: at.cast() };
        conn.dri3_fence_from_fd(root, me.id, false, fd)?.check()?;
        Ok(me)
    }

    fn state(&self) -> &AtomicI32 {
        // SAFETY: mapped until it is dropped.
        unsafe { &*self.at }
    }

    fn reset(&self) {
        self.state().store(0, SeqCst);
    }

    fn wait(&self, at_most: Duration) -> bool {
        let until = Instant::now() + at_most;
        loop {
            if self.state().compare_exchange(0, Self::WAITED_FOR, SeqCst, SeqCst) == Err(Self::DONE) {
                return true;
            }
            let Some(rest) = until.checked_duration_since(Instant::now()) else { return false };
            let t = libc::timespec { tv_sec: rest.as_secs() as i64, tv_nsec: rest.subsec_nanos().into() };
            // SAFETY: it only waits for that number to change.
            unsafe { libc::syscall(libc::SYS_futex, self.at, libc::FUTEX_WAIT, Self::WAITED_FOR, &t) };
        }
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        // SAFETY: mapped in `new`.
        unsafe { libc::munmap(self.at.cast(), Self::SIZE) };
    }
}

/// A piece of memory that the display server writes pictures to.
struct Shared {
    at: *mut u8,
    len: usize,
    seg: shm::Seg,
}
// SAFETY: used by one thread at a time.
unsafe impl Send for Shared {}

impl Shared {
    fn new(conn: &RustConnection, len: usize) -> Result<Self> {
        // SAFETY: the segment is ours, and is attached for as long as `at` is used. Marking
        // it as removed only makes it go away with the last one attached.
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | 0o600);
            if id < 0 {
                bail!("no shared memory: {}", std::io::Error::last_os_error());
            }
            let at = libc::shmat(id, std::ptr::null(), 0);
            let seg = conn.generate_id()?;
            let attached = conn.shm_attach(seg, id as u32, false)?.check();
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            if at as isize == -1 {
                bail!("no shared memory: {}", std::io::Error::last_os_error());
            }
            let me = Self { at: at.cast(), len, seg };
            attached.context("the display is on another machine")?;
            Ok(me)
        }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: attached with this length, and the server only writes during a request that
        // we wait for.
        unsafe { std::slice::from_raw_parts(self.at, self.len) }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: attached in `new`.
        unsafe { libc::shmdt(self.at.cast()) };
    }
}

/// The monitor with the pointer on it: that is where the user is.
fn monitor(conn: &RustConnection, root: u32) -> Result<Area> {
    let p = conn.query_pointer(root)?.reply()?;
    let all = monitors(conn, root)?;
    let on = |a: &&Area| {
        let (x, y) = (p.root_x as i32 - a.0 as i32, p.root_y as i32 - a.1 as i32);
        (0..a.2 as i32).contains(&x) && (0..a.3 as i32).contains(&y)
    };
    all.iter().find(on).or(all.first()).copied().context("no monitor")
}

/// The same monitor as before, if it is still there.
fn again(conn: &RustConnection, root: u32, was: Area) -> Result<Area> {
    let all = monitors(conn, root)?;
    let same = all.iter().find(|a| (a.0, a.1) == (was.0, was.1));
    same.or(all.first()).copied().context("no monitor")
}

fn monitors(conn: &RustConnection, root: u32) -> Result<Vec<Area>> {
    let r = conn.randr_get_monitors(root, true)?.reply()?;
    let all: Vec<_> = r.monitors.iter().map(|m| (m.x, m.y, m.width, m.height)).collect();
    if !all.is_empty() {
        return Ok(all);
    }
    let g = conn.get_geometry(root)?.reply()?;
    Ok(vec![(0, 0, g.width, g.height)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a display"]
    fn both_ways_show_the_same() {
        let chip = Chip::all().next().unwrap();
        let mut card = Grabber::new().unwrap();
        card.work_for(Some(&chip)).unwrap();
        assert!(matches!(card.way, Some(Way::Card { .. })));
        let mut memory = Grabber::new().unwrap();
        memory.work_for(None).unwrap();
        let copy = chip.canvas(card.size()).unwrap();
        let (mut same, mut best) = (0, usize::MAX);
        let mut t = Duration::ZERO;
        for _ in 0..40 {
            let Taken::Memory(a) = memory.take().unwrap() else { panic!() };
            let a = a.to_vec();
            let began = Instant::now();
            let Taken::Card(s) = card.take().unwrap() else { panic!() };
            t += began.elapsed();
            // Read by the chip itself, as for a video: it is the one that knows how it is stored.
            chip.copy(s, &copy).unwrap();
            let s = copy.read().unwrap();
            let Taken::Memory(b) = memory.take().unwrap() else { panic!() };
            // Nothing moved in between.
            if a == b {
                let differ = a.chunks_exact(4).zip(s.chunks_exact(4)).filter(|(a, b)| a[..3] != b[..3]).count();
                best = best.min(differ);
                same += 1;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("{same} pictures compared, at best {best} pixels differ; {:?} for each", t / 40);
        assert!(same > 0 && best == 0);
    }
}
