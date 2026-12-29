//! Files that were copied on another device, for whoever pastes them here. Nothing comes over before
//! that. Then they are put up as a folder, see `mount.rs`, where no file manager shows it. A Mac does the same. The one
//! in which somebody pastes them copies them from there, as it copies any others.

use std::{
    path::PathBuf,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use parking_lot::Mutex;
use wunoo_core::{Node, copied_place, say};

use super::{
    mount::{Device, Mount, inside},
    offer::Files,
};

/// Whoever pastes a file into a mail that is not sent yet needs it later, too.
const UNUSED: Duration = Duration::from_secs(12 * 60 * 60);
const LOOKS: Duration = Duration::from_secs(10 * 60);
/// A file manager that is open asks for them each time something is copied, just to see.
const MOST: usize = 8;
/// Whoever copies from one now has used it since.
const IN_USE: Duration = Duration::from_secs(60);

/// Which files, and on which device.
#[derive(Clone, PartialEq)]
pub struct There {
    pub peer: String,
    pub device: String,
    pub id: String,
}

/// Whether somebody else has taken it away, comes last.
type Up = (There, Mount, Arc<AtomicBool>);

pub struct Pasted {
    node: Arc<Node>,
    within: PathBuf,
    all: Mutex<Vec<Up>>,
    /// This computer is about to sleep.
    asleep: AtomicBool,
}

impl Pasted {
    /// They get their place `within` that folder.
    pub fn new(node: Arc<Node>, within: PathBuf) -> Arc<Self> {
        Arc::new(Self { node, within, all: Mutex::default(), asleep: AtomicBool::new(false) })
    }

    /// For the clipboard.
    pub fn promise(self: &Arc<Self>, there: There) -> Files {
        let me = self.clone();
        Arc::new(move || me.files(&there))
    }

    /// Where they are here now.
    pub fn files(self: &Arc<Self>, there: &There) -> Result<Vec<PathBuf>> {
        let at = self.place(there)?;
        self.keep_few();
        let files = inside(&self.node, &there.peer, &copied_place(&there.id), &at);
        if !files.as_ref().is_ok_and(|f| !f.is_empty()) {
            self.take_away(|(t, ..)| t == there);
        }
        let files = files.with_context(|| say!("{} does not have them any more", there.device))?;
        ensure!(!files.is_empty(), "nothing is there any more");
        Ok(files)
    }

    fn place(self: &Arc<Self>, there: &There) -> Result<PathBuf> {
        let mut all = self.all.lock();
        ensure!(!self.asleep.load(Relaxed), "this computer is about to sleep");
        // Somebody else may have taken one away.
        all.retain(|(_, _, gone)| !gone.load(Relaxed));
        if let Some((_, m, _)) = all.iter().find(|(t, ..)| t == there) {
            return Ok(m.path().into());
        }
        ensure!(self.node.reaches(&there.peer), "{} is out of reach", there.device);
        let gone = Arc::new(AtomicBool::new(false));
        let d = Device { id: there.peer.clone(), name: there.device.clone(), sign: "folder", changes: false, top: copied_place(&there.id) };
        let g = gone.clone();
        let m = Mount::new(self.node.clone(), d, &self.within, move || g.store(true, Relaxed)).context("what was copied there has no place here")?;
        let at = m.path().to_path_buf();
        if all.is_empty() {
            self.node.runtime().spawn(look_after(Arc::downgrade(self)));
        }
        all.push((there.clone(), m, gone));
        Ok(at)
    }

    fn keep_few(&self) {
        let mut all = self.all.lock();
        let few = all.len() <= MOST;
        let over = all.iter().enumerate().map(|(i, u)| (u.1.unused(), i)).max().filter(|(time, _)| !few && *time > IN_USE);
        let over = over.map(|(_, i)| all.remove(i));
        drop(all);
        drop(over);
    }

    /// False if none is left.
    fn take_away(&self, which: impl Fn(&Up) -> bool) -> bool {
        let mut all = self.all.lock();
        let over: Vec<_> = all.extract_if(.., |u| which(u)).collect();
        let left = !all.is_empty();
        // It waits for programs, and others may want to paste something.
        drop(all);
        drop(over);
        left
    }

    /// All of them go before this computer sleeps, or a program that waits for one would keep it
    /// awake. If somebody pastes them later they are put up again.
    pub fn sleeps(&self, on: bool) {
        self.asleep.store(on, Relaxed);
        if on {
            self.take_away(|_| true);
        }
    }
}

async fn look_after(p: Weak<Pasted>) {
    loop {
        tokio::time::sleep(LOOKS).await;
        let Some(p) = p.upgrade() else { return };
        let tidy = move || p.take_away(|(_, m, gone)| m.unused() >= UNUSED || gone.load(Relaxed));
        if !tokio::task::spawn_blocking(tidy).await.is_ok_and(|left| left) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    use super::*;
    use crate::pair::two;

    /// Puts real folders there. Needs `fusermount3` on Linux.
    #[test]
    #[cfg_attr(target_os = "linux", ignore)]
    fn what_was_copied_there_can_be_copied_here() {
        let t = std::env::temp_dir().join(format!("wunoo-paste-{}", std::process::id()));
        fs::create_dir_all(&t).unwrap();
        let t = t.canonicalize().unwrap();
        let work = t.join("work");
        fs::create_dir_all(work.join(".git/refs")).unwrap();
        fs::create_dir_all(t.join("shared")).unwrap();
        fs::write(work.join(".git/head"), "main").unwrap();
        fs::write(work.join("a b.txt"), vec![b'x'; 3_000_000]).unwrap();
        let (a, b) = two(&t, false);
        let copy = |names: &[&str]| {
            let files: Vec<_> = names.iter().map(|n| t.join(n)).collect();
            There { peer: b.id(), device: "Desk".into(), id: b.copy_files(&files).unwrap() }
        };
        let within = t.join("run/wunoo");
        let p = Pasted::new(a.clone(), within.clone());
        let first = copy(&["work", "work/a b.txt"]);
        assert!(!within.exists());
        let files = p.files(&first).unwrap();
        assert_eq!(files, [within.join("Desk/work"), within.join("Desk/a b.txt")]);
        assert_eq!(p.files(&first).unwrap(), files);

        // As a file manager does it. What is hidden comes, too, and all of it can be changed here.
        let to = t.join("to");
        fs::create_dir(&to).unwrap();
        assert!(Command::new("cp").arg("-r").args(&files).arg(&to).status().unwrap().success());
        assert!(Command::new("diff").arg("-r").args([&work, &to.join("work")]).status().unwrap().success());
        for (f, mode) in [("work", 0o700), ("work/.git/refs", 0o700), ("work/.git/head", 0o600), ("a b.txt", 0o600)] {
            assert_eq!(fs::metadata(to.join(f)).unwrap().permissions().mode() & 0o700, mode, "{f}");
        }
        assert!(fs::write(within.join("Desk/a b.txt"), "").is_err() && fs::remove_file(within.join("Desk/a b.txt")).is_err());

        // Somebody may still copy these, while the next ones are there already.
        let second = copy(&["work/a b.txt"]);
        assert_eq!(p.files(&second).unwrap(), [within.join("Desk 2/a b.txt")]);
        assert_eq!(fs::read_to_string(within.join("Desk/work/.git/head")).unwrap(), "main");

        // Nothing holds up a computer that is about to sleep, and later they are there again.
        p.sleeps(true);
        assert!(!within.exists() && p.files(&second).is_err());
        p.sleeps(false);
        assert_eq!(p.files(&second).unwrap(), [within.join("Desk/a b.txt")]);
        assert_eq!(fs::read(within.join("Desk/a b.txt")).unwrap().len(), 3_000_000);

        // What nobody knows leaves nothing behind, nor does the end.
        assert!(p.files(&There { id: "other".into(), ..second.clone() }).is_err());
        assert_eq!(fs::read_dir(&within).unwrap().count(), 1);
        drop(p);
        assert!(!within.exists());
        fs::remove_dir_all(t).unwrap();
    }
}
