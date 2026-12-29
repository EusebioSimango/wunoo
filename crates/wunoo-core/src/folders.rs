//! Looking through a folder that a device lets the others see. Whatever is asked for,
//! nothing outside that folder can be reached.

use std::{
    cmp::Reverse,
    collections::VecDeque,
    fs,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

use anyhow::{Result, anyhow, bail};
use parking_lot::RwLock;

use crate::{change::Because, far::Why, node::FileSource, proto::Entry, transfer::sources_from_paths};

/// More than anybody scrolls through, and well within one message.
pub const MAX_ENTRIES: usize = 2000;
const MAX_FOUND: usize = 200;
/// A phone full of files on slow storage must still answer while somebody waits.
const PATIENCE: Duration = Duration::from_secs(8);

/// What another device gets to see.
#[derive(Debug, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Look {
    pub entries: Vec<Entry>,
    /// There is more than this.
    pub more: bool,
}

/// What is in the folder at `path` or, if `find` says something, anywhere below it. The
/// names of what was found are relative to `path`.
pub fn look(root: &Path, path: &str, find: &str) -> Result<Look> {
    if find.trim().is_empty() {
        let entries = list(root, path)?;
        return Ok(Look { more: entries.len() >= MAX_ENTRIES, entries });
    }
    search(&inside(root, path, false)?, find)
}

/// The way people type a name: capitals and accents do not matter.
fn plain(s: &str) -> String {
    let split = icu_normalizer::DecomposingNormalizerBorrowed::new_nfkd().normalize(s);
    split.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).flat_map(char::to_lowercase).collect()
}

/// Whether what is called `name`, with the folders above it, begins with the first word that was looked
/// for. That comes first, also if several devices were asked.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn begins_so(name: &str, find: &str) -> bool {
    let (own, find) = (plain(name.rsplit('/').next().unwrap_or_default()), plain(find));
    find.split_whitespace().next().is_some_and(|w| own.starts_with(w))
}

/// Where nobody looks for anything, whatever is above it.
static CLOSED: RwLock<Vec<PathBuf>> = RwLock::new(vec![]);

/// Nothing is looked for in there. The folders of other devices are such a place: each of them looks for
/// itself, and would be asked by everybody else over and over.
pub fn never_search(places: impl IntoIterator<Item = PathBuf>) {
    // It may not be there yet, but what it is in is.
    let real = |p: PathBuf| Some(fs::canonicalize(p.parent()?).ok()?.join(p.file_name()?));
    *CLOSED.write() = places.into_iter().filter_map(real).collect();
}

/// Every word has to be in the name or in the folders above it, and one in the name.
fn search(top: &Path, find: &str) -> Result<Look> {
    let find = plain(find);
    let words: Vec<&str> = find.split_whitespace().collect();
    let mut found = vec![];
    let mut more = false;
    let end = Instant::now() + PATIENCE;
    let mut next = VecDeque::from([(top.to_path_buf(), String::new())]);
    while let Some((dir, within)) = next.pop_front() {
        if Instant::now() > end {
            more = true;
            break;
        }
        // One that cannot be read has nothing to offer.
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let Some(name) = e.file_name().into_string().ok().filter(|n| !n.starts_with('.')) else { continue };
            // Links are neither: they may lead out or around in circles.
            let Ok(kind) = e.file_type() else { continue };
            if !kind.is_dir() && !kind.is_file() {
                continue;
            }
            let (own, path) = (plain(&name), format!("{within}{name}"));
            if words.iter().any(|w| own.contains(w)) {
                let all = plain(&path);
                if words.iter().all(|w| all.contains(w))
                    && let Ok(m) = e.metadata()
                {
                    found.push((!own.starts_with(words[0]), described(&m, path.clone())));
                }
            }
            if kind.is_dir() && !CLOSED.read().contains(&e.path()) {
                next.push_back((e.path(), format!("{path}/")));
            }
        }
    }
    // The name that starts that way, then the newest.
    found.sort_by_cached_key(|(later, e)| (*later, Reverse(e.modified_ms), e.name.clone()));
    more |= found.len() > MAX_FOUND;
    Ok(Look { entries: found.into_iter().take(MAX_FOUND).map(|f| f.1).collect(), more })
}

fn described(m: &fs::Metadata, name: String) -> Entry {
    Entry { name, folder: m.is_dir(), size: if m.is_dir() { 0 } else { m.len() }, modified_ms: modified(m) }
}

/// When it was changed last, in milliseconds since 1970.
pub(crate) fn modified(m: &fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

/// How the file or folder there is now.
pub(crate) fn entry(at: &Path) -> Option<Entry> {
    Some(described(&at.symlink_metadata().ok()?, at.file_name()?.to_str()?.into()))
}

/// `path` is relative and `/`-separated; empty is the folder itself. It leads to something `hidden`
/// only if that is wanted.
pub(crate) fn inside(root: &Path, path: &str, hidden: bool) -> Result<PathBuf> {
    let gone = |text: &str| Because(Why::Gone, text.into());
    let root = fs::canonicalize(root).map_err(|_| gone("the shared folder is gone"))?;
    let path = Path::new(path);
    for c in path.components() {
        match c {
            Component::Normal(n) if hidden || !n.to_string_lossy().starts_with('.') => {}
            _ => bail!("that is not in the shared folder"),
        }
    }
    let full = fs::canonicalize(root.join(path)).map_err(|_| gone("it is no longer there"))?;
    // A link may point anywhere.
    if !full.starts_with(&root) {
        bail!("that is not in the shared folder");
    }
    // Windows has short names beside the real ones, such as "PRIVAT~1" for ".private".
    let is_hidden = |p: &Path| p.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'));
    if cfg!(windows) && !hidden && full.strip_prefix(&root).is_ok_and(is_hidden) {
        bail!("that is not in the shared folder");
    }
    Ok(full)
}

fn list(root: &Path, path: &str) -> Result<Vec<Entry>> {
    let mut all = all(root, path)?;
    all.truncate(MAX_ENTRIES);
    Ok(all)
}

/// What is in that folder: folders first, then files, both by name. Hidden ones stay hidden.
pub fn all(root: &Path, path: &str) -> Result<Vec<Entry>> {
    read(&inside(root, path, false)?, None)
}

/// What is in that folder. If somebody wants to have all of the folder `whole`, in which it is, that
/// is also what is hidden, and what links lead to if it is a file in there.
pub(crate) fn read(dir: &Path, whole: Option<&Path>) -> Result<Vec<Entry>> {
    let mut all: Vec<Entry> = fs::read_dir(dir)
        .map_err(|_| anyhow!("this folder cannot be read"))?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok().filter(|n| whole.is_some() || !n.starts_with('.'))?;
            let (kind, about) = (e.file_type().ok()?, e.metadata().ok()?);
            let about = match whole {
                // Those that lead to folders may go around in circles.
                Some(w) if kind.is_symlink() => {
                    let to = fs::canonicalize(e.path()).ok().filter(|to| to.starts_with(w))?;
                    to.metadata().ok().filter(fs::Metadata::is_file)?
                }
                _ => about,
            };
            (about.is_dir() || about.is_file()).then(|| described(&about, name))
        })
        .collect();
    all.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
    Ok(all)
}

/// Whether it is worth asking for a preview, by name.
pub fn has_preview(name: &str) -> bool {
    const KINDS: [&str; 23] = [
        "jpg", "jpeg", "png", "webp", "gif", "bmp", "heic", "heif", "avif", "dng", "mp4", "m4v", "mkv", "webm",
        "mov", "3gp", "avi", "mp3", "m4a", "flac", "ogg", "opus", "pdf",
    ];
    name.rsplit_once('.').is_some_and(|(_, e)| KINDS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Where the file at `path` is on this device.
pub fn file(root: &Path, path: &str) -> Result<PathBuf> {
    let full = inside(root, path, false)?;
    if !full.is_file() {
        bail!("that is not a file");
    }
    Ok(full)
}

/// Where that file or folder is on this device, but not the one that is shared itself.
pub(crate) fn known_place(root: &Path, path: &str) -> Result<PathBuf> {
    if Path::new(path).components().next().is_none() {
        bail!("that is the shared folder itself");
    }
    inside(root, path, false)
}

/// How much room there is for files, and how much of it is free. Zero if nobody knows.
pub(crate) fn space(root: &Path) -> (u64, u64) {
    #[cfg(unix)]
    if let Ok(s) = rustix::fs::statvfs(root) {
        return (s.f_blocks * s.f_frsize, s.f_bavail * s.f_frsize);
    }
    let _ = root;
    (0, 0)
}

/// Where something of that name would be, in a folder that is there.
pub(crate) fn new_place(root: &Path, path: &str) -> Result<PathBuf> {
    let (within, name) = path.rsplit_once('/').unwrap_or(("", path));
    // What is hidden stays so, and nothing can be hidden from the user either.
    if name.is_empty() || name.starts_with('.') || name.contains(['\0', '\\']) || name.len() > 255 {
        bail!("it cannot be called so");
    }
    // There "C:name" is a place on a disk, wherever it stands, and "name:more" is hidden behind "name".
    if cfg!(windows) && (name.contains(|c: char| c.is_control() || "<>:\"|?*".contains(c)) || name.ends_with(['.', ' '])) {
        bail!("it cannot be called so");
    }
    Ok(inside(root, within, false)?.join(name))
}

/// The file or folder at `path`, ready to be sent.
pub fn pick(root: &Path, path: &str) -> Result<Vec<FileSource>> {
    if path.is_empty() {
        bail!("choose something in the folder");
    }
    sources_from_paths(&[inside(root, path, false)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let shared = t.path().join("shared");
        fs::create_dir_all(shared.join("Trip/day 1")).unwrap();
        fs::create_dir_all(shared.join(".private")).unwrap();
        fs::write(shared.join("b.txt"), "bb").unwrap();
        fs::write(shared.join("A.txt"), "a").unwrap();
        fs::write(shared.join(".private/key"), "k").unwrap();
        fs::write(shared.join("Trip/day 1/map.pdf"), "map").unwrap();
        fs::write(t.path().join("secret"), "s").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(t.path(), shared.join("way out")).unwrap();
        t
    }

    #[test]
    fn lists_folders_first_and_hides_what_is_hidden() {
        let t = tree();
        let names = |p: &str| -> Vec<String> {
            list(&t.path().join("shared"), p).unwrap().into_iter().map(|e| e.name).collect()
        };
        assert_eq!(names(""), ["Trip", "A.txt", "b.txt"]);
        assert_eq!(names("Trip/day 1"), ["map.pdf"]);
    }

    #[test]
    fn finds_by_words_whatever_the_accents() {
        let t = tree();
        let root = t.path().join("shared");
        fs::create_dir_all(root.join("Música")).unwrap();
        fs::write(root.join("Música/Canção do mar.mp3"), "x").unwrap();
        fs::write(root.join("Trip/roadmap.txt"), "r").unwrap();
        let names = |path: &str, find: &str| -> Vec<String> {
            look(&root, path, find).unwrap().entries.into_iter().map(|e| e.name).collect()
        };
        assert_eq!(names("", "CANCAO"), ["Música/Canção do mar.mp3"]);
        // What starts with it comes first.
        assert_eq!(names("", "map"), ["Trip/day 1/map.pdf", "Trip/roadmap.txt"]);
        assert_eq!(names("Trip", "map"), ["day 1/map.pdf", "roadmap.txt"]);
        // One word may name the folder.
        assert_eq!(names("", "day map"), ["Trip/day 1/map.pdf"]);
        assert_eq!(names("", "trip"), ["Trip"]);
        // Neither what is hidden nor what is outside.
        assert!(names("", "key").is_empty() && names("", "secret").is_empty());
        assert!(look(&root, "..", "secret").is_err());
        // What was found can be taken.
        assert!(pick(&root, "Música/Canção do mar.mp3").is_ok());
        for i in 0..MAX_FOUND + 5 {
            fs::write(root.join(format!("Trip/note {i}")), "").unwrap();
        }
        let many = look(&root, "", "note").unwrap();
        assert!(many.more && many.entries.len() == MAX_FOUND);
    }

    #[test]
    fn nobody_looks_where_the_others_are() {
        let t = tempfile::tempdir().unwrap();
        for d in ["Wunoo/Phone", "Photos/Wunoo"] {
            fs::create_dir_all(t.path().join(d)).unwrap();
            fs::write(t.path().join(d).join("harbour.jpg"), "x").unwrap();
        }
        never_search([t.path().join("Wunoo"), t.path().join("not there")]);
        let found = look(t.path(), "", "harbour").unwrap().entries;
        assert_eq!(found.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Photos/Wunoo/harbour.jpg"]);
        // Whoever goes there still sees what is in it.
        assert_eq!(look(t.path(), "Wunoo/Phone", "").unwrap().entries.len(), 1);
    }

    #[test]
    fn nothing_outside_can_be_reached() {
        let t = tree();
        let root = t.path().join("shared");
        let secret = t.path().join("secret").display().to_string();
        for p in ["..", "../secret", "Trip/../../secret", "way out", "way out/secret", ".private", ".private/key", "/etc", &secret] {
            assert!(list(&root, p).is_err(), "{p} was listed");
            assert!(pick(&root, p).is_err(), "{p} could be taken");
            assert!(file(&root, p).is_err(), "{p} could be seen");
        }
        assert!(pick(&root, "").is_err());
    }

    #[test]
    fn something_new_has_a_place_inside_and_can_be_seen() {
        let t = tree();
        let root = t.path().join("shared");
        let at = |p: &str| new_place(&root, p).ok().map(|p| p.strip_prefix(root.canonicalize().unwrap()).unwrap().to_path_buf());
        assert_eq!(at("new.txt"), Some("new.txt".into()));
        assert_eq!(at("Trip/day 1/\u{e7}\u{e3}o"), Some("Trip/day 1/\u{e7}\u{e3}o".into()));
        for p in ["", "Trip/", ".bashrc", "Trip/.hidden", "..", "Trip/..", "../new", "way out/new", ".private/new", "none/new", "a\\b"] {
            assert!(at(p).is_none(), "{p}");
        }
        for p in ["", ".", "Trip/../..", "way out"] {
            assert!(known_place(&root, p).is_err(), "{p}");
        }
        assert!(known_place(&root, "Trip").is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn names_of_windows_lead_nowhere_else() {
        let t = tree();
        let root = t.path().join("shared");
        for p in ["C:new.txt", "C:\\new.txt", "Trip/C:new.txt", "b.txt:more", "new.", "new ", "wh?t", "a|b"] {
            assert!(new_place(&root, p).is_err(), "{p}");
        }
        for p in ["C:", "C:/", "C:/Windows", "\\\\?\\C:\\Windows", "PRIVAT~1", "PRIVAT~1/key"] {
            assert!(list(&root, p).is_err() && known_place(&root, p).is_err() && file(&root, p).is_err(), "{p}");
        }
    }

    #[test]
    fn takes_a_file_or_a_whole_folder() {
        let t = tree();
        let root = t.path().join("shared");
        assert_eq!(pick(&root, "b.txt").unwrap()[0].name, "b.txt");
        assert_eq!(pick(&root, "Trip").unwrap()[0].name, "Trip/day 1/map.pdf");
    }
}
