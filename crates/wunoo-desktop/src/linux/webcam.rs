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
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use wunoo_core::{Viewer, say};

use super::programs;
pub use crate::webcam::Card;
use crate::webcam::{AGAIN, HIGH, LINE, NAME, Stage, WIDE};

/// The device, for as long as this lives. Without it no program finds that camera.
pub struct Webcam(Arc<Inner>);

struct Inner {
    device: Arc<File>,
    path: PathBuf,
    stage: Arc<Stage>,
    /// Rings when it is over.
    bell: OwnedFd,
    over: AtomicBool,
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
        tracing::info!("programs can choose \"{NAME}\", at {}", path.display());
        let device = Arc::new(device);
        let to = device.clone();
        // From the first picture on, others see a camera.
        let stage = Stage::new(move |picture| (&*to).write_all(picture)).context("cannot write to it")?;
        let inner = Arc::new(Inner { device, path, stage, bell, over: false.into() });
        let i = inner.clone();
        thread::Builder::new().name("webcam".into()).spawn(move || i.watch(news))?;
        Ok(Some(Self(inner)))
    }

    pub fn say(&self, card: Card) {
        self.0.stage.say(card);
    }

    /// See [`Stage::feed`].
    pub fn feed(&self, begun: impl Fn() + Send + Sync + 'static, over: impl Fn() + Send + Sync + 'static, still: impl Fn(bool) + Send + Sync + 'static) -> Arc<dyn Viewer> {
        self.0.stage.feed(begun, over, still)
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
            self.stage.tick(seen);
            if seen != before {
                let who = seen.then(|| who(&self.path));
                tracing::debug!(who, "looks at the camera for other programs");
                news(who);
            }
        }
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
    looks.find_map(|n| fs::read_link(format!("/proc/{n}/exe")).ok()).map(|exe| programs::called(&exe)).unwrap_or_default()
}

/// Makes such a device, now and whenever the computer starts. The system asks for the password of
/// an administrator.
pub async fn set_up() -> Result<()> {
    // Before anybody types a password in vain.
    let there = tokio::process::Command::new("modinfo").arg("v4l2loopback").stdout(Stdio::null()).stderr(Stdio::null()).status().await;
    if !there.is_ok_and(|s| s.success()) {
        bail!(needs());
    }
    run(SET_UP).await?;
    // It takes a moment until it may be used.
    for _ in 0..30 {
        if find().is_some_and(|p| OpenOptions::new().read(true).write(true).open(p).is_ok()) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!(say!("The camera was set up, but cannot be used yet. Restart the computer"))
}

/// As if it had never been there.
pub async fn take_away() -> Result<()> {
    run(TAKE_AWAY).await
}

fn needs() -> String {
    say!("This computer needs v4l2loopback first. It is in the package v4l2loopback-dkms")
}

async fn run(script: &str) -> Result<()> {
    let out = tokio::process::Command::new("pkexec").args(["/bin/sh", "-c", script]).stdin(Stdio::null()).output().await
        .with_context(|| say!("This computer has no way to ask for an administrator's password (pkexec)"))?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(3) => bail!(needs()),
        Some(4) => bail!(say!("Another program uses a virtual camera. Close it, such as OBS, and try again")),
        Some(5) => bail!(say!("Another program has set up v4l2loopback already, in /etc/modprobe.d. Add \"{}\" to its card_label", NAME)),
        Some(126 | 127) => bail!(say!("Not set up, as nobody agreed")),
        _ => bail!(say!("That did not work: {}", String::from_utf8_lossy(&out.stderr).trim())),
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

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use wunoo_core::Picture;

    use super::*;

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
        let viewer = cam.feed(move || tx.send("begun").unwrap(), move || tx2.send("over").unwrap(), |_| ());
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
}
