//! The folders of another device as a folder of this Mac, so every program can open what is there. The Mac
//! takes them from a small server in Wunoo itself, see `nfs.rs`, for which it needs no driver and nobody's
//! password. They can only be read here so far.

use std::{
    ffi::CStr,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail};
use objc2_foundation::NSString;
use parking_lot::Mutex;
use wunoo_core::Node;

use crate::nfs::{From, PIECE, Serves, is_name};

/// The Mac may say a moment later that something is no longer there.
const MOMENT: Duration = Duration::from_millis(400);
const PATIENCE: Duration = Duration::from_secs(10);

/// All that comes from this computer begins so.
const HERE: &str = "127.0.0.1:/";
/// What this program has put there and not taken away yet.
static OURS: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

/// Whose folders they are.
pub struct Device {
    pub id: String,
    pub name: String,
    #[expect(dead_code, reason = "the Finder shows all of them the same way")]
    pub sign: &'static str,
    #[expect(dead_code, reason = "nothing can be changed there yet")]
    pub changes: bool,
    /// Only this is to be seen, with all that is hidden in it, see `paste.rs`. If it says nothing, it is what
    /// the others may look through there.
    pub top: String,
}

/// It is there as long as this is.
pub struct Mount {
    at: PathBuf,
    serves: Serves,
    /// Whether it is this program that takes it away.
    over: Arc<AtomicBool>,
}

impl Mount {
    /// In the folder `within`. `gone` is called if somebody else takes it away, such as the Finder.
    pub fn new(node: Arc<Node>, d: Device, within: &Path, gone: impl FnOnce() + Send + 'static) -> Result<Self> {
        let at = place(within, &d.name)?;
        // The Finder shows it beside other disks, but not what is only there to be pasted.
        let hidden = if d.top.is_empty() { "" } else { ",nobrowse" };
        let over = Arc::new(AtomicBool::new(true));
        let gone = Arc::new(Mutex::new(Some(gone)));
        let (o, a) = (over.clone(), at.clone());
        let left = move || {
            let (over, at, gone) = (o.clone(), a.clone(), gone.clone());
            std::thread::spawn(move || {
                std::thread::sleep(MOMENT);
                if !over.load(SeqCst) && !is_mounted(&at) && let Some(g) = gone.lock().take() {
                    g();
                }
            });
        };
        let alike = |n: &str| NSString::from_str(n).precomposedStringWithCanonicalMapping().to_string();
        let up = Serves::new(node, From { peer: d.id, top: d.top, alike }, left).context("nobody can ask for them").and_then(|s| {
            let port = s.port();
            // It is asked again only after half a minute, as a slow link is no reason to. If this program is
            // gone, the Mac takes the folder away by itself.
            let how = format!(
                "ro,nosuid,nodev,vers=3,tcp,port={port},mountport={port},locallocks,soft,intr,timeo=300,retrans=4,deadtimeout=45,\
                 mutejukebox,rsize={PIECE},readahead=4,rdirplus,actimeo=2,nonegnamecache{hidden}"
            );
            let o = Command::new("/sbin/mount_nfs").args(["-o", &how, &format!("127.0.0.1:{}", s.word())]).arg(&at).output()?;
            if !o.status.success() {
                bail!("the Mac does not take them: {}", String::from_utf8_lossy(&o.stderr).trim());
            }
            Ok(s)
        });
        let serves = up.inspect_err(|_| tidy(&at))?;
        over.store(false, SeqCst);
        OURS.lock().push(at.clone());
        tracing::debug!("its folders are at {}", at.display());
        Ok(Self { at, serves, over })
    }

    pub fn path(&self) -> &Path {
        &self.at
    }

    /// Where it is here, by its place on the other device.
    pub fn file(&self, place: &str) -> PathBuf {
        self.at.join(place)
    }

    /// For how long nobody has read a file of it.
    pub fn unused(&self) -> Duration {
        self.serves.unused()
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        if !self.over.swap(true, SeqCst) && is_mounted(&self.at) {
            unmount(&self.at);
        }
        OURS.lock().retain(|a| *a != self.at);
        tidy(&self.at);
    }
}

/// What is in `there` of that device, as it is called at `at`. The Mac would ask the user first if this
/// program looked there by itself.
pub fn inside(node: &Node, peer: &str, there: &str, at: &Path) -> io::Result<Vec<PathBuf>> {
    let seen = node.runtime().block_on(node.look_there(peer, there, 0, PATIENCE)).map_err(io::Error::other)?;
    Ok(seen.unwrap_or_default().entries.iter().filter(|e| is_name(&e.name)).map(|e| at.join(&e.name)).collect())
}

/// Also if somebody still has something open there.
fn unmount(at: &Path) {
    match Command::new("/sbin/umount").arg("-f").arg(at).output() {
        Ok(o) if o.status.success() => {}
        Ok(o) => tracing::warn!("{} stays: {}", at.display(), String::from_utf8_lossy(&o.stderr).trim()),
        Err(e) => tracing::warn!("{} stays: {e}", at.display()),
    }
}

/// An empty folder with that name. If there is something else, it gets a number.
fn place(within: &Path, name: &str) -> Result<PathBuf> {
    let name: String = name.chars().map(|c| if c == '/' || c == ':' || c.is_control() { ' ' } else { c }).collect();
    let name = name.trim_start_matches(|c: char| c == '.' || c.is_whitespace()).trim_end();
    let name = if name.is_empty() { "Device" } else { name };
    fs::create_dir_all(within).with_context(|| format!("{} cannot be made", within.display()))?;
    // As the Mac calls it, which is not always as others do.
    let within = within.canonicalize()?;
    for i in 1..20 {
        let at = within.join(if i == 1 { name.to_string() } else { format!("{name} {i}") });
        // One that is left from another time, if this program was ended in the middle of it.
        if let Some((_, from)) = mounted().into_iter().find(|m| m.0 == at) {
            if OURS.lock().contains(&at) || !from.starts_with(HERE) {
                continue;
            }
            unmount(&at);
        }
        match fs::create_dir(&at) {
            Ok(()) => return Ok(at),
            // An empty one is as good.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read_dir(&at).is_ok_and(|mut d| d.next().is_none()) {
                    return Ok(at);
                }
            }
            Err(e) => return Err(e).with_context(|| format!("{} cannot be made", at.display())),
        }
    }
    bail!("there is no place for it in {}", within.display())
}

/// Where something is mounted, and what. This asks no disk and no server.
fn mounted() -> Vec<(PathBuf, String)> {
    // SAFETY: with no room it only says how many there are, and then it fills in no more than there is room for.
    let all = unsafe {
        let n = libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT);
        let mut all: Vec<libc::statfs> = vec![std::mem::zeroed(); usize::try_from(n).unwrap_or_default() + 8];
        let n = libc::getfsstat(all.as_mut_ptr(), size_of_val(&all[..]) as i32, libc::MNT_NOWAIT);
        all.truncate(usize::try_from(n).unwrap_or_default());
        all
    };
    // SAFETY: both end with a zero.
    let text = |t: &[libc::c_char]| unsafe { CStr::from_ptr(t.as_ptr()) }.to_string_lossy().into_owned();
    all.iter().map(|m| (text(&m.f_mntonname).into(), text(&m.f_mntfromname))).collect()
}

fn is_mounted(at: &Path) -> bool {
    mounted().iter().any(|m| m.0 == at)
}

/// Takes away the folder, and the one it is in if that was the last. Never one with something in it.
fn tidy(at: &Path) {
    if fs::remove_dir(at).is_ok() && let Some(p) = at.parent() {
        let _ = fs::remove_dir(p);
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Instant};

    use super::*;
    use crate::pair::two;

    #[test]
    fn programs_of_a_mac_can_open_what_is_there() {
        let t = std::env::temp_dir().join(format!("wunoo-folders-{}", std::process::id()));
        let shared = t.join("shared");
        fs::create_dir_all(shared.join("DCIM/Camera")).unwrap();
        let film: Vec<u8> = (0..20_000_003u64).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8).collect();
        fs::write(shared.join("DCIM/film.mp4"), &film).unwrap();
        fs::write(shared.join("ol\u{e1}.txt"), "hello").unwrap();
        for i in 0..3000 {
            fs::write(shared.join(format!("DCIM/Camera/IMG_{i:04}.jpg")), format!("{i}")).unwrap();
        }
        let (a, b) = two(&t, false);
        let (gone, is_gone) = mpsc::channel();
        let within = t.join("home/Wunoo");
        let new = || {
            let gone = gone.clone();
            let d = Device { id: b.id(), name: "Ana's phone".into(), sign: "phone", changes: false, top: String::new() };
            Mount::new(a.clone(), d, &within, move || gone.send(()).unwrap_or_default()).unwrap()
        };
        let start = Instant::now();
        let m = new();
        println!("there after {:?}", start.elapsed());
        let at = m.path().to_path_buf();
        assert!(at.ends_with("home/Wunoo/Ana's phone") && is_mounted(&at));
        let run = |program: &str, with: &[&str]| {
            let o = Command::new(program).args(with).current_dir(&at).output().unwrap();
            (o.status.success(), String::from_utf8_lossy(&o.stdout).trim().to_string(), String::from_utf8_lossy(&o.stderr).trim().to_string())
        };
        assert_eq!(run("/bin/ls", &["DCIM"]).1, "Camera\nfilm.mp4");
        let start = Instant::now();
        assert_eq!(run("/bin/ls", &["-l", "DCIM/Camera"]).1.lines().count(), 3001);
        println!("3000 names after {:?}", start.elapsed());
        assert_eq!(run("/bin/cat", &["DCIM/Camera/IMG_1234.jpg"]).1, "1234");
        // However the letter is put together.
        assert_eq!(run("/bin/cat", &["ola\u{301}.txt"]).1, "hello");
        assert_eq!(run("/bin/cat", &["ol\u{e1}.txt"]).1, "hello");
        let copy = t.join("copy.mp4");
        let start = Instant::now();
        assert!(run("/bin/cp", &["DCIM/film.mp4", copy.to_str().unwrap()]).0);
        println!("{:.0} MB/s", film.len() as f64 / 1e6 / start.elapsed().as_secs_f64());
        assert!(fs::read(&copy).unwrap() == film);
        assert!(!fs::metadata(&copy).unwrap().permissions().readonly());
        assert!(!run("/usr/bin/touch", &["new"]).0 && !run("/bin/rm", &["-f", "DCIM/film.mp4"]).0);
        assert!(!run("/bin/cat", &["none"]).0);

        fs::write(shared.join("DCIM/new.txt"), "new").unwrap();
        let end = Instant::now() + Duration::from_secs(12);
        while run("/bin/ls", &["DCIM"]).1 != "Camera\nfilm.mp4\nnew.txt" {
            assert!(Instant::now() < end, "what is new there is not seen: {:?}", run("/bin/ls", &["DCIM"]));
            std::thread::sleep(Duration::from_millis(300));
        }
        assert_eq!(run("/bin/cat", &["DCIM/new.txt"]).1, "new");

        // A second one has another place, and does not take that one away.
        let other = new();
        assert!(other.path().ends_with("Ana's phone 2"));
        drop(other);
        assert_eq!(run("/bin/cat", &["DCIM/new.txt"]).1, "new");

        // Somebody takes it away, and then it is put there again.
        assert!(is_gone.try_recv().is_err());
        assert!(Command::new("/sbin/umount").arg("-f").arg(&at).status().unwrap().success());
        is_gone.recv_timeout(Duration::from_secs(8)).unwrap();
        drop(m);
        assert!(!within.exists());
        let m = new();
        assert!(is_mounted(m.path()));
        // Without the other device nobody waits for ever.
        b.shutdown();
        let start = Instant::now();
        // It may not even get into that folder any more.
        let o = Command::new("/bin/cat").arg("DCIM/Camera/IMG_0001.jpg").current_dir(&at).output();
        assert!(o.map_or_else(|e| e.kind() == io::ErrorKind::TimedOut, |o| !o.status.success()));
        println!("given up after {:?}", start.elapsed());
        let start = Instant::now();
        drop(m);
        assert!(!within.exists() && start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
        assert!(is_gone.try_recv().is_err());
        fs::remove_dir_all(&t).unwrap();
    }
}
