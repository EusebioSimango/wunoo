//! The camera of a phone for the programs of this computer: in a call in the browser it is one of
//! those that can be chosen.
//!
//! A module of the kernel has a device for that. What one program writes to it, all others see as
//! the pictures of a camera. It also tells how many of them look, so that a phone is only asked
//! for its camera when somebody needs it.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::{fd::{AsRawFd, FromRawFd, OwnedFd}, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, OnceLock, Weak, atomic::{AtomicBool, Ordering::Relaxed}},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use wunoo_core::{Picture, PointerShape, Viewer};

use super::screen::{Eyes, Planes, Shot};

/// What other programs call it.
pub const NAME: &str = "Wunoo camera";

/// What calls have. A program has to take what there is.
const WIDE: usize = 1280;
const HIGH: usize = 720;
const LINE: usize = WIDE * 2;
/// A picture is written again if nothing new comes for so long. Some programs give up on a camera
/// that has nothing to say for seconds.
const AGAIN: Duration = Duration::from_millis(200);
/// A camera always has something new to say. So the link is broken after this long, though it
/// takes much longer until that is certain.
const LOST: Duration = Duration::from_secs(3);

/// What there is to see while no phone shows anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    /// Somebody has to say yes there.
    Asks,
    /// None is within reach.
    Away,
    /// It was refused, or has ended.
    Over,
    /// The phone has not been heard of for a while.
    Lost,
}

impl Card {
    fn picture(self) -> &'static [u8] {
        static ALL: [OnceLock<Vec<u8>>; 4] = [const { OnceLock::new() }; 4];
        let (i, png): (_, &[u8]) = match self {
            Self::Asks => (0, include_bytes!("../../ui/webcam/asks.png")),
            Self::Away => (1, include_bytes!("../../ui/webcam/away.png")),
            Self::Over => (2, include_bytes!("../../ui/webcam/over.png")),
            Self::Lost => (3, include_bytes!("../../ui/webcam/lost.png")),
        };
        ALL[i].get_or_init(|| {
            let p = image::load_from_memory(png).expect("they come with Wunoo").to_rgb8();
            drawn(&p)
        })
    }
}

/// The device, for as long as this lives. Without it no program finds that camera.
pub struct Webcam(Arc<Inner>);

struct Inner {
    device: File,
    path: PathBuf,
    now: Mutex<Now>,
    /// Rings when it is over.
    bell: OwnedFd,
    over: AtomicBool,
}

struct Now {
    picture: Vec<u8>,
    written: Instant,
    /// When it came from a phone.
    came: Option<Instant>,
    /// Somebody looks.
    seen: bool,
}

impl Now {
    fn show(&mut self, card: Card) {
        self.picture.copy_from_slice(card.picture());
        self.came = None;
    }
}

impl Webcam {
    /// `None` if this computer has no such device, see [`set_up`]. `news` is told which program
    /// looks when the first one begins to, with an empty name if that cannot be known, and of
    /// none when the last one is done.
    pub fn open(news: impl Fn(Option<String>) + Send + 'static) -> Result<Option<Self>> {
        let Some(path) = find() else { return Ok(None) };
        let device = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(&path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        let mut pace = [0u32; 51];
        pace[..5].copy_from_slice(&[OUTPUT, 0, 0, 1, 30]);
        // It is only what programs are told, and not all versions want to know.
        let _ = ask(&device, S_PARM, &mut pace);
        let mut form = [0u32; 52];
        form[0] = OUTPUT;
        form[2..9].copy_from_slice(&[WIDE as u32, HIGH as u32, YUYV, NO_FIELDS, LINE as u32, (LINE * HIGH) as u32, SRGB]);
        ask(&device, S_FMT, &mut form).context("it takes no such pictures")?;
        if form[2..5] != [WIDE as u32, HIGH as u32, YUYV] {
            bail!("another program has it already");
        }
        // SAFETY: a new one, that nobody else has.
        let bell = unsafe {
            let fd = libc::eventfd(0, libc::EFD_CLOEXEC);
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            OwnedFd::from_raw_fd(fd)
        };
        // Older versions have another number for it.
        let tells = USED.iter().any(|kind| ask(&device, SUBSCRIBE_EVENT, &mut [*kind, 0, SEND_INITIAL, 0, 0, 0, 0, 0]).is_ok());
        if !tells {
            bail!("this version of v4l2loopback does not tell when a program looks");
        }
        let now = Now { picture: Card::Away.picture().to_vec(), written: Instant::now(), came: None, seen: false };
        tracing::info!("programs can choose \"{NAME}\", at {}", path.display());
        let inner = Arc::new(Inner { device, path, now: Mutex::new(now), bell, over: false.into() });
        // From the first picture on, others see a camera.
        inner.write(&mut inner.now.lock()).context("cannot write to it")?;
        let i = inner.clone();
        thread::Builder::new().name("webcam".into()).spawn(move || i.watch(news))?;
        Ok(Some(Self(inner)))
    }

    pub fn say(&self, card: Card) {
        let mut now = self.0.now.lock();
        now.show(card);
        now.written = Instant::now();
        if now.seen {
            let _ = self.0.write(&mut now);
        }
    }

    /// Puts the pictures of a phone there. `begun` is told of the first one, and `over` when no
    /// more will come.
    pub fn feed(&self, begun: impl Fn() + Send + Sync + 'static, over: impl Fn() + Send + Sync + 'static) -> Arc<dyn Viewer> {
        Arc::new(Feed { to: Arc::downgrade(&self.0), eyes: Default::default(), any: false.into(), begun: Box::new(begun), over: Box::new(over) })
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        self.0.over.store(true, Relaxed);
        // SAFETY: it is open, and takes eight bytes.
        unsafe { libc::write(self.0.bell.as_raw_fd(), (&raw const ONE).cast(), 8) };
    }
}

static ONE: u64 = 1;

impl Inner {
    fn write(&self, now: &mut Now) -> std::io::Result<()> {
        now.written = Instant::now();
        (&self.device).write_all(&now.picture)
    }

    fn watch(&self, news: impl Fn(Option<String>)) {
        let mut seen = false;
        loop {
            let mut on = [(self.device.as_raw_fd(), libc::POLLPRI), (self.bell.as_raw_fd(), libc::POLLIN)]
                .map(|(fd, events)| libc::pollfd { fd, events, revents: 0 });
            // SAFETY: both are open for as long as this runs.
            unsafe { libc::poll(on.as_mut_ptr(), 2, if seen { AGAIN.as_millis() as i32 } else { -1 }) };
            if self.over.load(Relaxed) {
                return;
            }
            if on[0].revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                return tracing::warn!("the device for the camera is gone");
            }
            let before = seen;
            let mut event = [0u32; 34];
            while on[0].revents & libc::POLLPRI != 0 && ask(&self.device, DQEVENT, &mut event).is_ok() {
                if USED.contains(&event[0]) {
                    // How many look now.
                    seen = event[2] > 0;
                }
            }
            let mut now = self.now.lock();
            now.seen = seen;
            if now.came.is_some_and(|t| t.elapsed() > LOST) {
                now.show(Card::Lost);
            }
            if seen && (!before || now.written.elapsed() >= AGAIN)
                && let Err(e) = self.write(&mut now)
            {
                tracing::debug!("cannot write to the camera: {e}");
            }
            drop(now);
            if seen != before {
                let who = seen.then(|| who(&self.path));
                tracing::debug!(who, "looks at the camera for other programs");
                news(who);
            }
        }
    }
}

struct Feed {
    /// As long as anybody has the device open it cannot be taken away.
    to: Weak<Inner>,
    eyes: Mutex<Eyes>,
    any: AtomicBool,
    begun: Box<dyn Fn() + Send + Sync>,
    over: Box<dyn Fn() + Send + Sync>,
}

impl Viewer for Feed {
    fn on_picture(&self, p: Picture, last: bool) -> bool {
        let Some(seen) = self.eyes.lock().see(&p, last) else { return false };
        let Some(shot) = seen else { return true };
        let Some(to) = self.to.upgrade() else { return true };
        let mut now = to.now.lock();
        fill(&shot, &mut now.picture);
        now.came = Some(Instant::now());
        if now.seen {
            let _ = to.write(&mut now);
        }
        drop(now);
        if !self.any.swap(true, Relaxed) {
            (self.begun)();
        }
        true
    }

    fn on_shape(&self, _: PointerShape) {}
    fn on_pointer(&self, _: f32, _: f32, _: u32) {}
    fn on_quiet(&self, _: bool) {}

    fn on_end(&self) {
        (self.over)();
    }
}

/// The device that belongs to Wunoo, if there is one.
pub fn find() -> Option<PathBuf> {
    let all = fs::read_dir("/sys/class/video4linux").ok()?;
    let own = all.flatten().find(|d| fs::read_to_string(d.path().join("name")).is_ok_and(|n| n.trim() == NAME))?;
    Some(PathBuf::from("/dev").join(own.file_name()))
}

/// The program that has it open, by the name that people know. Empty if nobody can tell: it
/// may belong to another user, or have it from a service that looks for all.
fn who(device: &Path) -> String {
    let numbers = fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|d| d.file_name().to_str()?.parse::<u32>().ok());
    let mut looks = numbers.filter(|n| *n != std::process::id()).filter(|n| {
        let open = fs::read_dir(format!("/proc/{n}/fd")).into_iter().flatten().flatten();
        open.filter_map(|f| fs::read_link(f.path()).ok()).any(|f| f == device)
    });
    looks.find_map(|n| fs::read_link(format!("/proc/{n}/exe")).ok()).map(|exe| name_of(&exe)).unwrap_or_default()
}

fn name_of(exe: &Path) -> String {
    let file = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let name = file(exe);
    if ["pipewire", "wireplumber", "xdg-desktop-portal"].iter().any(|s| name.starts_with(s)) {
        return String::new();
    }
    let common = ["/bin", "/usr/bin", "/usr/local/bin"].contains(&exe.parent().and_then(Path::to_str).unwrap_or_default());
    let own = dirs::data_dir().map(|d| d.join("applications"));
    let places = ["/usr/share/applications", "/usr/local/share/applications", "/var/lib/snapd/desktop/applications", "/var/lib/flatpak/exports/share/applications"];
    let entries = places.iter().map(PathBuf::from).chain(own).filter_map(|d| fs::read_dir(d).ok()).flatten().flatten();
    let mut known: Vec<(bool, String)> = entries
        .filter_map(|e| {
            let text = fs::read_to_string(e.path()).ok()?;
            let line = |key: &str| text.lines().take_while(|l| !l.starts_with("[Desktop Action")).find_map(|l| l.strip_prefix(key));
            // A page that looks like a program of its own is not the browser.
            let exec = line("Exec=").filter(|e| !e.contains("--app"))?;
            let run = exec.split_whitespace().map(|w| w.trim_matches('"')).find(|w| !w.contains('=') && file(Path::new(w)) != "env")?;
            // What is started is often only a script beside the program.
            let beside = !common && fs::canonicalize(run).is_ok_and(|r| r.parent() == exe.parent());
            let same = file(Path::new(run)) == name;
            (same || beside).then(|| Some((!same, line("Name=")?.trim().to_string()))).flatten()
        })
        .collect();
    known.sort();
    // Better than nothing, and most often right.
    let plain = || name.chars().take(1).flat_map(char::to_uppercase).chain(name.chars().skip(1)).collect();
    known.into_iter().next().map_or_else(plain, |k| k.1)
}

/// Makes such a device, now and whenever the computer starts. The system asks for the password of
/// an administrator.
pub async fn set_up() -> Result<()> {
    // Before anybody types a password in vain.
    let there = tokio::process::Command::new("modinfo").arg("v4l2loopback").stdout(Stdio::null()).stderr(Stdio::null()).status().await;
    if !there.is_ok_and(|s| s.success()) {
        bail!(NEEDS);
    }
    run(SET_UP).await?;
    // It takes a moment until it may be used.
    for _ in 0..30 {
        if find().is_some_and(|p| OpenOptions::new().read(true).write(true).open(p).is_ok()) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!("The camera was set up, but cannot be used yet. Restart the computer")
}

/// As if it had never been there.
pub async fn take_away() -> Result<()> {
    run(TAKE_AWAY).await
}

const NEEDS: &str = "This computer needs v4l2loopback first. It is in the package v4l2loopback-dkms";

async fn run(script: &str) -> Result<()> {
    let out = tokio::process::Command::new("pkexec").args(["/bin/sh", "-c", script]).stdin(Stdio::null()).output().await
        .context("This computer has no way to ask for an administrator's password (pkexec)")?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(3) => bail!(NEEDS),
        Some(4) => bail!("Another program uses a virtual camera. Close it, such as OBS, and try again"),
        Some(5) => bail!("Another program has set up v4l2loopback already, in /etc/modprobe.d. Add \"{NAME}\" to its card_label"),
        Some(126 | 127) => bail!("Not set up, as nobody agreed"),
        _ => bail!("That did not work: {}", String::from_utf8_lossy(&out.stderr).trim()),
    }
}

/// OBS makes its own the first time it needs one, unless there is one already. So it gets a second.
/// The numbers are high, so that the camera of this computer stays the first.
pub const SET_UP: &str = r#"
set -e
modinfo v4l2loopback > /dev/null 2>&1 || exit 3
own=/etc/modprobe.d/wunoo-camera.conf
load=/etc/modules-load.d/wunoo-camera.conf
for f in /etc/modprobe.d/*.conf; do
    [ "$f" = "$own" ] || ! grep -qs '^[[:space:]]*options[[:space:]]*v4l2loopback' "$f" || exit 5
done
if [ -e /sys/module/v4l2loopback ]; then modprobe -r v4l2loopback 2> /dev/null || exit 4; fi
if command -v obs > /dev/null; then
    how='devices=2 video_nr=47,48 exclusive_caps=1,1 card_label="Wunoo camera,OBS Virtual Camera"'
else
    how='devices=1 video_nr=47 exclusive_caps=1 card_label="Wunoo camera"'
fi
echo '# The camera of a phone for the programs of this computer. From Wunoo.' > "$own"
echo "options v4l2loopback $how" >> "$own"
echo v4l2loopback > "$load"
modprobe v4l2loopback || { rm -f "$own" "$load"; exit 1; }
"#;

const TAKE_AWAY: &str = r#"
rm -f /etc/modprobe.d/wunoo-camera.conf /etc/modules-load.d/wunoo-camera.conf
modprobe -r v4l2loopback 2> /dev/null || true
"#;

// The interface of cameras, as numbers: linux/videodev2.h, on computers with 64 bits.

const S_FMT: libc::c_ulong = 0xc0d0_5605;
const S_PARM: libc::c_ulong = 0xc0cc_5616;
const SUBSCRIBE_EVENT: libc::c_ulong = 0x4020_565a;
const DQEVENT: libc::c_ulong = 0x8088_5659;
const OUTPUT: u32 = 2;
const YUYV: u32 = u32::from_le_bytes(*b"YUYV");
const NO_FIELDS: u32 = 1;
const SRGB: u32 = 8;
const SEND_INITIAL: u32 = 1;
/// "So many look", in the versions of the module.
const USED: [u32; 2] = [0x10e0_0001, 0x0800_0000];

fn ask<const N: usize>(device: &File, what: libc::c_ulong, about: &mut [u32; N]) -> std::io::Result<()> {
    // The size of what is asked about is part of its number.
    debug_assert_eq!((what >> 16 & 0x3fff) as usize, N * 4);
    // SAFETY: it is as large as the kernel expects.
    match unsafe { libc::ioctl(device.as_raw_fd(), what, about.as_mut_ptr()) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

// Colours. Phones send those of BT.709, but of a camera all programs expect those of BT.601.

/// What becomes of a pair of colours: what is added to the brightness, and the new pair.
fn older(u: u8, v: u8) -> (i32, u8, u8) {
    let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
    let round = |n: i32| (n + (1 << 15)) >> 16;
    let kept = |n: i32| (round(n) + 128).clamp(16, 240) as u8;
    (round(6508 * u + 12563 * v), kept(64871 * u - 7252 * v), kept(64448 * v - 4748 * u))
}

fn fill(shot: &Shot, to: &mut [u8]) {
    let (w, h) = shot.seen();
    let (w, h) = (w as usize, h as usize);
    match shot.planes() {
        Planes::Three(p) => place(w, h, to, p.y_plane, p.y_stride as usize, |x, y| {
            let (u, v) = (y * p.u_stride as usize + x, y * p.v_stride as usize + x);
            (p.u_plane[u], p.v_plane[v])
        }),
        Planes::Two(p) => place(w, h, to, p.y_plane, p.y_stride as usize, |x, y| {
            let at = y * p.uv_stride as usize + x * 2;
            (p.uv_plane[at], p.uv_plane[at + 1])
        }),
    }
}

/// Where each of so many points is in a row that has more or fewer: the one before it, the one
/// after, and how much of that, of 128.
fn between(points: usize, of: usize) -> Vec<(usize, usize, u32)> {
    let step = of as f32 / points as f32;
    let at = |i: usize| ((i as f32 + 0.5) * step - 0.5).clamp(0.0, (of - 1) as f32);
    (0..points).map(at).map(|a| (a as usize, (a as usize + 1).min(of - 1), (a.fract() * 128.0) as u32)).collect()
}

/// Puts a picture there, larger or smaller if it has another size. `colour` tells the one of each
/// pair of columns and pair of lines.
fn place(w: usize, h: usize, to: &mut [u8], light: &[u8], stride: usize, colour: impl Fn(usize, usize) -> (u8, u8)) {
    let same = (w, h) == (WIDE, HIGH);
    let (columns, rows) = if same { Default::default() } else { (between(WIDE, w), between(HIGH, h)) };
    let (mut two, mut row) = (vec![0u8; w], vec![0u8; WIDE]);
    let mix = |a: u8, b: u8, part: u32| ((u32::from(a) * (128 - part) + u32::from(b) * part + 64) >> 7) as u8;
    for (y, out) in to.chunks_exact_mut(LINE).enumerate() {
        let line = |y: usize| &light[y * stride..][..w];
        let bright: &[u8] = if same {
            line(y)
        } else {
            let (a, b, part) = rows[y];
            two.iter_mut().zip(line(a)).zip(line(b)).for_each(|((t, a), b)| *t = mix(*a, *b, part));
            row.iter_mut().zip(&columns).for_each(|(r, c)| *r = mix(two[c.0], two[c.1], c.2));
            &row
        };
        for (x, (out, l)) in out.as_chunks_mut::<4>().0.iter_mut().zip(bright.as_chunks::<2>().0).enumerate() {
            let (u, v) = if same { colour(x, y / 2) } else { colour(x * w / WIDE, y * h / HIGH / 2) };
            let (more, u, v) = older(u, v);
            let light = |l: u8| (i32::from(l) + more).clamp(16, 235) as u8;
            *out = [light(l[0]), u, light(l[1]), v];
        }
    }
}

/// The same for a picture that was drawn.
fn drawn(p: &image::RgbImage) -> Vec<u8> {
    assert_eq!((p.width() as usize, p.height() as usize), (WIDE, HIGH));
    let mut to = Vec::with_capacity(LINE * HIGH);
    for two in p.as_raw().as_chunks::<6>().0 {
        let at = |i: usize| f32::from(two[i]) / 255.0;
        let light = |i: usize| 0.299 * at(i) + 0.587 * at(i + 1) + 0.114 * at(i + 2);
        let (a, b) = (light(0), light(3));
        let (red, blue, all) = ((at(0) + at(3)) / 2.0, (at(2) + at(5)) / 2.0, (a + b) / 2.0);
        let y = |l: f32| (16.0 + 219.0 * l).round() as u8;
        let c = |c: f32| (128.0 + 224.0 * c).round() as u8;
        to.extend([y(a), c((blue - all) / 1.772), y(b), c((red - all) / 1.402)]);
    }
    to
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a program makes of it.
    fn rgb([y, u, v]: [u8; 3], kr: f32, kb: f32) -> [f32; 3] {
        let (y, u, v) = ((f32::from(y) - 16.0) / 219.0, (f32::from(u) - 128.0) / 224.0, (f32::from(v) - 128.0) / 224.0);
        let (r, b) = (y + 2.0 * (1.0 - kr) * v, y + 2.0 * (1.0 - kb) * u);
        [r, (y - kr * r - kb * b) / (1.0 - kr - kb), b].map(|c| c * 255.0)
    }

    #[test]
    fn colours_stay_what_they_are() {
        // Skin, sky, leaves, wood, white, grey.
        for (y, u, v) in [(160, 108, 146), (150, 150, 108), (90, 112, 116), (80, 116, 140), (235, 128, 128), (126, 128, 128)] {
            let (more, nu, nv) = older(u, v);
            let ny = (i32::from(y) + more).clamp(16, 235) as u8;
            let (a, b) = (rgb([y, u, v], 0.2126, 0.0722), rgb([ny, nu, nv], 0.299, 0.114));
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2.5), "{a:?} became {b:?}");
        }
    }

    #[test]
    fn a_picture_goes_where_it_belongs() {
        // A light upper half and a red right one, in both forms and in half the size.
        for (w, h) in [(WIDE, HIGH), (WIDE / 2, HIGH / 2)] {
            let stride = w + 32;
            let light: Vec<_> = (0..stride * h).map(|i| if i / stride < h / 2 { 200 } else { 60 }).collect();
            let mut to = vec![0; LINE * HIGH];
            place(w, h, &mut to, &light, stride, |x, _| if x < w / 4 { (128, 128) } else { (100, 200) });
            let at = |x: usize, y: usize| { let i = y * LINE + x / 2 * 4; [to[i], to[i + 1], to[i + 3]] };
            assert_eq!(at(10, 10), [200, 128, 128]);
            assert_eq!(at(10, HIGH - 10), [60, 128, 128]);
            assert_eq!(at(WIDE - 10, 10)[1..], { let (_, u, v) = older(100, 200); [u, v] });
            // The lines in between are a little of both if it is made larger.
            assert_eq!(at(WIDE / 2 - 2, HIGH / 2 - 3)[0], 200);
            assert_eq!(at(WIDE / 2 - 2, HIGH / 2 + 2)[0], 60);
        }
    }

    /// It runs thirty times a second beside a call.
    #[test]
    fn it_takes_little_time() {
        for (w, h) in [(WIDE, HIGH), (WIDE / 2, HIGH / 2)] {
            let light: Vec<_> = (0..w * h).map(|i| (i * 7 % 200) as u8).collect();
            let mut to = vec![0; LINE * HIGH];
            let begin = Instant::now();
            (0..20).for_each(|n| place(w, h, &mut to, &light, w, |x, y| ((x + n) as u8, y as u8)));
            println!("{w}x{h}: {:?} each", begin.elapsed() / 20);
        }
    }

    #[test]
    fn programs_have_names() {
        assert_eq!(name_of(Path::new("/usr/bin/wireplumber")), "");
        assert_eq!(name_of(Path::new("/opt/some-thing/unheardof")), "Unheardof");
    }

    /// To be run where [`SET_UP`] may be: `--ignored other_programs`.
    #[test]
    #[ignore = "needs the device"]
    fn other_programs_see_it() {
        use openh264::{OpenH264API, encoder::{Encoder, EncoderConfig}, formats::YUVBuffer};
        use std::{io::Read, process::Command, sync::mpsc::channel};
        let (tx, news) = channel();
        let cam = Webcam::open(move |who| drop(tx.send(who))).unwrap().expect("no device");
        let path = find().unwrap();
        let mut program = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "v4l2", "-i"]).arg(&path).args(["-f", "rawvideo", "-"])
            .stdout(Stdio::piped()).spawn().unwrap();
        let mut out = program.stdout.take().unwrap();
        let mut until = |what: &str, right: &dyn Fn(&[u8]) -> bool| {
            let (begin, mut n) = (Instant::now(), 0);
            loop {
                let mut p = vec![0; LINE * HIGH];
                out.read_exact(&mut p).unwrap();
                n += 1;
                if right(&p) {
                    println!("{what}: picture {n}, after {:?}", begin.elapsed());
                    return;
                }
                assert!(begin.elapsed() < Duration::from_secs(5), "{what}: not there, {:?}", &p[..8]);
            }
        };
        until("the first card", &|p| p == Card::Away.picture());
        assert_eq!(news.recv_timeout(Duration::from_secs(5)).unwrap().as_deref(), Some("Ffmpeg"));
        cam.say(Card::Asks);
        until("the next card", &|p| p == Card::Asks.picture());

        let (tx, told) = channel();
        let tx2 = tx.clone();
        let viewer = cam.feed(move || tx.send("begun").unwrap(), move || tx2.send("over").unwrap());
        let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), EncoderConfig::new()).unwrap();
        for light in [60u8, 180] {
            let mut yuv = vec![light; WIDE * HIGH];
            yuv.resize(WIDE * HIGH * 3 / 2, 128);
            let data = encoder.encode(&YUVBuffer::from_vec(yuv, WIDE, HIGH)).unwrap().to_vec();
            let p = Picture { width: WIDE as u16, height: HIGH as u16, key: light == 60, hevc: false, half: false, data };
            assert!(viewer.on_picture(p, true));
            until("a picture of the phone", &|p| p.as_chunks::<4>().0.iter().all(|p| p[0].abs_diff(light) < 4 && p[1].abs_diff(128) < 3));
        }
        assert_eq!(told.try_recv(), Ok("begun"));
        // Also if nothing new comes, there is always something to read.
        for _ in 0..8 {
            until("the same one again", &|_| true);
        }
        until("that the link broke", &|p| p == Card::Lost.picture());
        viewer.on_end();
        assert_eq!(told.try_recv(), Ok("over"));

        program.kill().unwrap();
        program.wait().unwrap();
        assert_eq!(news.recv_timeout(Duration::from_secs(5)).unwrap(), None);
        drop(cam);
        let begin = Instant::now();
        while OpenOptions::new().read(true).open(&path).is_ok_and(|f| form_of(&f)) {
            assert!(begin.elapsed() < Duration::from_secs(5), "it is still offered");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Whether programs take it for a camera: it can say what its pictures are like.
    fn form_of(f: &File) -> bool {
        let mut cap = [0u32; 26];
        ask(f, 0x8068_5600, &mut cap).unwrap();
        cap[22] & 1 != 0
    }

    #[test]
    fn cards_are_there() {
        for c in [Card::Asks, Card::Away, Card::Over] {
            assert_eq!(c.picture().len(), LINE * HIGH);
        }
    }
}
