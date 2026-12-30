//! What programs hide in the folders of another device: locks, what they have not yet written to
//! the end, and the bin of the file manager. That device never gets to see it, and once its folders
//! are gone from this computer nothing is left of it.
//!
//! Whatever else is hidden is refused, so that nobody takes for copied what never arrived.

use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::Arc,
    time::UNIX_EPOCH,
};

use parking_lot::Mutex;

use super::fuse::{About, Said};

#[derive(Clone)]
pub enum Thing {
    File(Arc<File>),
    Folder,
    /// It is in the bin of the other device, which has this name for it, and it was like that.
    Binned(String, About),
}

impl Thing {
    pub fn about(&self) -> About {
        let (folder, size, modified_ms) = match self {
            Self::Binned(_, a) => (a.folder, a.size, a.modified_ms),
            Self::Folder => (true, 0, 0),
            Self::File(f) => {
                let m = f.metadata().ok();
                let modified = m.as_ref().and_then(|m| m.modified().ok()?.duration_since(UNIX_EPOCH).ok());
                (false, m.map_or(0, |m| m.len()), modified.map_or(0, |d| d.as_millis() as u64))
            }
        };
        About { folder, size, modified_ms, changes: true, own: true }
    }
}

/// By its place in the folders of the other device.
#[derive(Default)]
pub struct Own(Mutex<BTreeMap<String, Thing>>);

impl Own {
    pub fn get(&self, place: &str) -> Option<Thing> {
        self.0.lock().get(place).cloned()
    }

    pub fn put(&self, place: String, t: Thing) {
        self.0.lock().insert(place, t);
    }

    pub fn remove(&self, place: &str, folder: bool) -> Said<()> {
        let mut all = self.0.lock();
        let is_folder = all.get(place).ok_or(libc::ENOENT)?.about().folder;
        match (is_folder, folder) {
            (true, false) => return Err(libc::EISDIR),
            (false, true) => return Err(libc::ENOTDIR),
            _ if all.keys().any(|p| p != place && below(p, place)) => return Err(libc::ENOTEMPTY),
            _ => all.remove(place),
        };
        Ok(())
    }

    /// It has that place from now on, with all that is in it.
    pub fn rename(&self, from: &str, to: &str, over: bool) -> Said<()> {
        if !over && self.get(to).is_some() {
            return Err(libc::EEXIST);
        }
        if from != to {
            self.take(to);
            self.moved(from, to);
        }
        Ok(())
    }

    /// The folder it is in has another place now.
    pub fn moved(&self, from: &str, to: &str) {
        let all = self.take(from);
        self.0.lock().extend(all.into_iter().map(|(p, t)| (format!("{to}{}", &p[from.len()..]), t)));
    }

    /// What is there and below it: a folder comes before what is in it.
    pub fn all(&self, place: &str) -> Vec<(String, Thing)> {
        self.0.lock().iter().filter(|(p, _)| below(p, place)).map(|(p, t)| (p.clone(), t.clone())).collect()
    }

    /// The same, and it is no longer there.
    pub fn take(&self, place: &str) -> Vec<(String, Thing)> {
        let all = self.all(place);
        self.0.lock().retain(|p, _| !below(p, place));
        all
    }

    /// The names of what is in that folder.
    pub fn list(&self, folder: &str) -> Vec<(String, About)> {
        let all = self.0.lock();
        let within = all.iter().filter_map(|(p, t)| Some((p.strip_prefix(folder)?.strip_prefix('/')?, t)));
        within.filter(|(name, _)| !name.contains('/')).map(|(name, t)| (name.into(), t.about())).collect()
    }
}

/// Whether that is this place, or one in it.
pub fn below(place: &str, folder: &str) -> bool {
    place.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether it is hidden, or in a folder that is.
pub fn is_hidden(place: &str) -> bool {
    place.split('/').any(|n| n.starts_with('.'))
}

/// Whether that is the bin which file managers make themselves among the folders of a device.
pub fn is_bin(place: &str) -> bool {
    // SAFETY: this always works.
    let user = unsafe { libc::getuid() };
    place.split('/').next().and_then(|n| n.strip_prefix(".Trash-")) == Some(&user.to_string())
}

/// Whether the `program` may have something hidden there.
pub fn may_hide(place: &str, program: &str) -> bool {
    is_bin(place) || place.split('/').filter(|n| n.starts_with('.')).all(|n| is_passing(n, program))
}

/// Whether programs call so what they only need for a moment.
fn is_passing(name: &str, program: &str) -> bool {
    // GNOME, programs in a sandbox, the archive manager, and those browsers.
    const BEGIN: [&str; 7] =
        [".goutputstream-", ".xdp-", ".fr-", ".org.chromium.", ".com.google.Chrome.", ".com.microsoft.Edge.", ".com.brave.Browser."];
    // Vim calls them .swp, then .swo, and so on.
    let last = name.rsplit('.').next().unwrap_or_default();
    BEGIN.iter().any(|b| name.starts_with(b))
        // LibreOffice and Emacs say so that they have a file open.
        || name.starts_with(".~")
        || name.starts_with(".#")
        || (last.len() < 5 && last.starts_with("sw"))
        || last == "kate-swp"
        || program == "rsync"
}

/// A file that nobody can find. Nothing is left of it once it is closed.
pub fn file() -> io::Result<File> {
    let open = |d: &Path| OpenOptions::new().read(true).write(true).custom_flags(libc::O_TMPFILE).mode(0o600).open(d);
    let own = dirs::cache_dir().filter(|d| d.is_dir()).and_then(|d| open(&d).ok());
    own.map_or_else(|| open(&std::env::temp_dir()), Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_there_for_a_moment_may_be_hidden() {
        for n in [
            ".goutputstream-A1B2C3", ".~lock.Letter.odt#", "Trip/.#notes.txt", ".notes.txt.swp", ".notes.txt.swpx", ".notes.txt.swo",
            ".xdp-Report.pdf-x1y2z3", ".fr-abcdef/Photos/1.jpg", ".notes.md.kate-swp", ".org.chromium.Chromium.a1b2c3",
        ] {
            assert!(is_hidden(n) && may_hide(n, "program"), "{n}");
        }
        for n in [".env", ".git", ".git/config", "Site/.htaccess", ".fr-abcdef/.env", ".Trash-1/files", ".Trash", ".config.backup"] {
            assert!(is_hidden(n) && !may_hide(n, "cp"), "{n}");
        }
        assert!(may_hide(".notes.txt.a1B2c3", "rsync") && !is_hidden("Trip/notes.txt") && !is_hidden("a.swp"));
        // SAFETY: this always works.
        let bin = format!(".Trash-{}", unsafe { libc::getuid() });
        assert!(is_bin(&bin) && may_hide(&format!("{bin}/files/.hidden"), "x") && !is_bin(&format!("Trip/{bin}")));
    }

    #[test]
    fn hidden_things_have_their_places() {
        let own = Own::default();
        let names = |f: &str| own.list(f).into_iter().map(|e| e.0).collect::<Vec<_>>();
        for p in [".b", ".b/files", ".b/info"] {
            own.put(p.into(), Thing::Folder);
        }
        own.put(".b/files/x".into(), Thing::File(Arc::new(file().unwrap())));
        own.put("Trip/.~lock".into(), Thing::File(Arc::new(file().unwrap())));
        assert_eq!((names(".b"), names(".b/files"), names("")), (vec!["files".into(), "info".into()], vec!["x".into()], vec![]));
        assert_eq!((own.remove(".b", true), own.remove(".b/none", false)), (Err(libc::ENOTEMPTY), Err(libc::ENOENT)));
        assert_eq!((own.remove(".b/info", false), own.remove(".b/files/x", true)), (Err(libc::EISDIR), Err(libc::ENOTDIR)));
        assert_eq!((own.rename(".b/files/x", ".b/info", false), own.rename(".b/files", ".b/info", true)), (Err(libc::EEXIST), Ok(())));
        assert_eq!((names(".b"), names(".b/info")), (vec!["info".to_string()], vec!["x".to_string()]));
        own.moved("Trip", "Second trip");
        assert_eq!((own.take("Second trip").len(), own.all(".b").len(), own.remove(".b/info/x", false)), (1, 3, Ok(())));
        assert_eq!((own.remove(".b/info", true), own.remove(".b", true)), (Ok(()), Ok(())));
    }
}
