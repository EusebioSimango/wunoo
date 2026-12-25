//! Looking through a folder that a device lets the others see. Whatever is asked for,
//! nothing outside that folder can be reached.

use std::{
    fs,
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

use anyhow::{Result, anyhow, bail};

use crate::{node::FileSource, proto::Entry, transfer::sources_from_paths};

/// More than anybody scrolls through, and well within one message.
pub const MAX_ENTRIES: usize = 2000;

/// `path` is relative and `/`-separated; empty is the folder itself.
fn inside(root: &Path, path: &str) -> Result<PathBuf> {
    let root = fs::canonicalize(root).map_err(|_| anyhow!("the shared folder is gone"))?;
    let path = Path::new(path);
    for c in path.components() {
        match c {
            Component::Normal(n) if !n.to_string_lossy().starts_with('.') => {}
            _ => bail!("that is not in the shared folder"),
        }
    }
    let full = fs::canonicalize(root.join(path)).map_err(|_| anyhow!("it is no longer there"))?;
    // A link may point anywhere.
    if !full.starts_with(&root) {
        bail!("that is not in the shared folder");
    }
    Ok(full)
}

/// Folders first, then files, both by name. Hidden ones stay hidden.
pub fn list(root: &Path, path: &str) -> Result<Vec<Entry>> {
    let dir = inside(root, path)?;
    let mut all: Vec<Entry> = fs::read_dir(dir)
        .map_err(|_| anyhow!("this folder cannot be read"))?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok().filter(|n| !n.starts_with('.'))?;
            let kind = e.file_type().ok()?;
            let m = e.metadata().ok()?;
            if !kind.is_dir() && !kind.is_file() {
                return None;
            }
            let modified = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            Some(Entry {
                name,
                folder: kind.is_dir(),
                size: if kind.is_dir() { 0 } else { m.len() },
                modified_ms: modified.map_or(0, |d| d.as_millis() as u64),
            })
        })
        .collect();
    all.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
    all.truncate(MAX_ENTRIES);
    Ok(all)
}

/// The file or folder at `path`, ready to be sent.
pub fn pick(root: &Path, path: &str) -> Result<Vec<FileSource>> {
    if path.is_empty() {
        bail!("choose something in the folder");
    }
    sources_from_paths(&[inside(root, path)?])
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
    fn nothing_outside_can_be_reached() {
        let t = tree();
        let root = t.path().join("shared");
        let secret = t.path().join("secret").display().to_string();
        for p in ["..", "../secret", "Trip/../../secret", "way out", "way out/secret", ".private", ".private/key", "/etc", &secret] {
            assert!(list(&root, p).is_err(), "{p} was listed");
            assert!(pick(&root, p).is_err(), "{p} could be taken");
        }
        assert!(pick(&root, "").is_err());
    }

    #[test]
    fn takes_a_file_or_a_whole_folder() {
        let t = tree();
        let root = t.path().join("shared");
        assert_eq!(pick(&root, "b.txt").unwrap()[0].name, "b.txt");
        assert_eq!(pick(&root, "Trip").unwrap()[0].name, "Trip/day 1/map.pdf");
    }
}
