//! Files and folders that were copied here, as file managers do it. They stay where they are, and
//! the other devices only get to know that there is something. Whoever pastes it there reads it from
//! here then, see `far.rs`: these files, all that is in these folders, and nothing beside them.
//! Nobody can change anything of it from there.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use parking_lot::Mutex;

use crate::{
    change::Because,
    far::{Found, Why, mark},
    folders,
    handoff::new_id,
    node::{FileSource, Node},
    pictures::MOST_COPIED,
    proto::{Entry, Msg},
    transfer::sources_from_paths,
};

/// The places of what was copied begin with it. Nothing in a folder that is shared does.
const COPIED: &str = ".copied/";
/// Other files may have been copied since, while somebody still reads these. A mail program only
/// does that once the mail is sent.
const LATER: Duration = Duration::from_secs(12 * 60 * 60);
/// Whoever copies so often has forgotten about the first ones.
const MOST: usize = 32;

#[derive(Default)]
pub(crate) struct Copies {
    all: Mutex<Vec<Copied>>,
    /// For devices that come later, unless something else was copied since.
    last: Mutex<Option<Msg>>,
}

struct Copied {
    id: String,
    files: Arc<Files>,
    used: Instant,
}

/// Each with the name by which it can be found.
pub(crate) struct Files(Vec<(String, PathBuf)>);

impl Copies {
    fn put(&self, files: Files) -> String {
        let id = new_id();
        let mut all = self.all.lock();
        all.retain(|c| c.used.elapsed() < LATER);
        if all.len() >= MOST && let Some(i) = (0..all.len()).min_by_key(|i| all[*i].used) {
            all.remove(i);
        }
        all.push(Copied { id: id.clone(), files: Arc::new(files), used: Instant::now() });
        id
    }

    /// What was copied, and which of it is meant, if that place says so.
    pub(crate) fn at(&self, place: &str) -> Option<Result<(Arc<Files>, String)>> {
        let (id, rest) = place.strip_prefix(COPIED)?.split_once('/').unwrap_or((&place[COPIED.len()..], ""));
        let mut all = self.all.lock();
        let c = all.iter_mut().find(|c| c.id == id);
        Some(c.ok_or_else(gone).map(|c| {
            c.used = Instant::now();
            (c.files.clone(), rest.to_string())
        }))
    }
}

fn gone() -> anyhow::Error {
    Because(Why::Gone, "it is no longer there".into()).into()
}

/// Such as `letter (2).pdf`.
fn numbered(name: &str, n: usize) -> String {
    match name.rsplit_once('.').filter(|(s, _)| !s.is_empty()) {
        Some((stem, end)) => format!("{stem} ({n}).{end}"),
        None => format!("{name} ({n})"),
    }
}

impl Files {
    fn new(files: &[PathBuf]) -> Self {
        // Some were found in several folders, and are called the same.
        let mut taken = HashSet::new();
        let one = |f: &PathBuf| {
            let name = f.file_name()?.to_str()?;
            let at = fs::canonicalize(f).ok()?;
            let name = (1..).map(|n| if n == 1 { name.into() } else { numbered(name, n) }).find(|n| taken.insert(n.clone()))?;
            Some((name, at))
        };
        Self(files.iter().filter_map(one).collect())
    }

    /// Where that is, and in which of them.
    fn find(&self, place: &str) -> Result<(PathBuf, &Path)> {
        let (name, within) = place.split_once('/').unwrap_or((place, ""));
        let whole = &self.0.iter().find(|f| f.0 == name).ok_or_else(gone)?.1;
        let at = match within {
            "" if whole.exists() => whole.clone(),
            "" => return Err(gone()),
            within => folders::inside(whole, within, true)?,
        };
        Ok((at, whole))
    }

    /// What is in that folder. All of it: whoever copies a folder wants to have what is hidden in it
    /// as well.
    pub(crate) fn folder(&self, place: &str, known: u64) -> Result<(Found, Vec<Entry>)> {
        let all = if place.is_empty() {
            self.0.iter().filter_map(|(name, at)| Some(Entry { name: name.clone(), ..folders::entry(at)? })).collect()
        } else {
            let (at, whole) = self.find(place)?;
            folders::read(&at, Some(whole))?
        };
        let mark = mark(&all);
        Ok((Found { allowed: true, same: mark == known, mark, ..Default::default() }, all))
    }

    pub(crate) fn file(&self, place: &str) -> Result<PathBuf> {
        let (at, _) = self.find(place)?;
        if !at.is_file() {
            bail!("that is not a file");
        }
        Ok(at)
    }
}

impl Node {
    /// These files and folders were copied here. The others are told, and whoever pastes them there
    /// reads them from here. Returns by which name they know them, or nothing if there is nothing.
    pub fn copy_files(&self, files: &[PathBuf]) -> Option<String> {
        let files = Files::new(files);
        let (count, name) = (files.0.len() as u32, files.0.first()?.0.clone());
        let id = self.inner().copies.put(files);
        let tell = |earlier| Msg::CopiedFiles { id: id.clone(), count, name: name.clone(), earlier };
        *self.inner().copies.last.lock() = Some(tell(true));
        self.broadcast(tell(false));
        Some(id)
    }

    /// What to tell a device that was not there when these files were copied.
    pub fn copied_last(&self) -> Option<Msg> {
        self.inner().copies.last.lock().clone()
    }

    /// Something else was copied here since, or came from another device.
    pub fn copied_else(&self) {
        *self.inner().copies.last.lock() = None;
    }

    /// Ready to be sent to a device that wants to have what is at that `place`, if that is among
    /// what was copied here.
    pub fn pick_copied(&self, place: &str) -> Option<Result<Vec<FileSource>>> {
        let pick = |(files, place): (Arc<Files>, String)| {
            let at = if place.is_empty() { files.0.iter().map(|f| f.1.clone()).collect() } else { vec![files.find(&place)?.0] };
            sources_from_paths(&at)
        };
        Some(self.inner().copies.at(place)?.and_then(pick))
    }

    /// The same as `copy`, for the picture in a file of which `copy_files` has just told. `of` is
    /// what that returned.
    pub fn copy_from(&self, kind: String, wide: u32, high: u32, picture: Vec<u8>, glimpse: Vec<u8>, of: String) -> u32 {
        if picture.is_empty() || picture.len() > MOST_COPIED {
            return 0;
        }
        let size = picture.len() as u64;
        self.broadcast(Msg::Copied { name: self.inner().pictures.copy(picture), kind, size, wide, high, glimpse, of })
    }
}

/// Where that is on the device where it was copied, for whoever reads it from there, see `far.rs`.
pub fn copied_place(id: &str) -> String {
    format!("{COPIED}{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_copied_can_be_found_and_nothing_beside_it() {
        let t = tempfile::tempdir().unwrap();
        let at = |p: &str| t.path().join(p);
        fs::create_dir_all(at("work/.git")).unwrap();
        fs::create_dir_all(at("other")).unwrap();
        for f in ["work/a.txt", "work/.git/head", "a.txt", "other/a.txt", "secret", ".bashrc"] {
            fs::write(at(f), f).unwrap();
        }
        #[cfg(unix)]
        for (to, link) in [("..", "way out"), ("../secret", "secret"), (".git/head", "head"), (".git", "git"), ("none", "none")] {
            std::os::unix::fs::symlink(to, at("work").join(link)).unwrap();
        }
        // Elsewhere a link needs special rights, so there it is a file.
        #[cfg(not(unix))]
        fs::copy(at("work/.git/head"), at("work/head")).unwrap();

        let copies = Copies::default();
        let id = copies.put(Files::new(&[at("work"), at("a.txt"), at("other/a.txt"), at(".bashrc"), at("not there")]));
        let find = |place: &str| copies.at(&format!("{}{place}", copied_place(&id))).unwrap();
        let names = |place: &str| -> Vec<String> {
            let (f, rest) = find(place).unwrap();
            f.folder(&rest, 0).unwrap().1.into_iter().map(|e| e.name).collect()
        };
        assert_eq!(names(""), ["work", "a.txt", "a (2).txt", ".bashrc"]);
        // Of the links only one leads to a file in there.
        assert_eq!(names("/work"), [".git", "a.txt", "head"]);
        let read = |place: &str| -> Result<String> {
            let (f, rest) = find(place)?;
            Ok(fs::read_to_string(f.file(&rest)?)?)
        };
        for (place, is) in [("/a.txt", "a.txt"), ("/a (2).txt", "other/a.txt"), ("/work/.git/head", "work/.git/head"), ("/work/head", "work/.git/head"), ("/.bashrc", ".bashrc")] {
            assert_eq!(read(place).unwrap(), is);
        }
        for p in ["", "/", "/work", "/secret", "/work/../secret", "/../secret", "/work/way out/secret", "/work/secret", "/work/none", "/a.txt/b", "/work//etc/passwd"] {
            assert!(read(p).is_err(), "{p}");
        }
        // Nothing has changed.
        let (f, _) = find("").unwrap();
        let mark = f.folder("", 0).unwrap().0.mark;
        assert!(f.folder("", mark).unwrap().0.same);

        // It is somewhere else in the folder that is shared.
        assert!(copies.at("a.txt").is_none() && copies.at("").is_none() && copies.at(".copied").is_none());
        assert!(copies.at(".copied/").unwrap().is_err() && copies.at(".copied/other/a.txt").unwrap().is_err());
        // Whoever still reads something may go on.
        for i in 0..MOST + 5 {
            find("").unwrap();
            copies.put(Files::new(&[at("secret")]));
            assert_eq!(copies.all.lock().len(), (i + 2).min(MOST));
        }
        assert!(find("/a.txt").is_ok());
    }

    #[test]
    fn two_of_the_same_name() {
        assert_eq!(["a.tar.gz", "a", ".bashrc", "a b.pdf"].map(|n| numbered(n, 2)), ["a.tar (2).gz", "a (2)", ".bashrc (2)", "a b (2).pdf"]);
    }
}
