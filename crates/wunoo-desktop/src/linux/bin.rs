//! The bin of this computer, as its file managers know it (the trash specification of
//! freedesktop.org): one for what is on the same disk as the user's own folder, and one on each
//! other disk.

use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use super::programs::escaped;

/// The user's own. A second instance for development has one of its own.
fn own() -> Result<PathBuf> {
    let within = std::env::var_os("WUNOO_HOME").map(PathBuf::from).or_else(dirs::data_dir);
    Ok(within.context("there is no folder for a bin")?.join("Trash"))
}

/// Puts a file or folder into it, and says where it is now.
pub fn put(file: &Path) -> Result<PathBuf> {
    put_into(file, &own()?)
}

fn put_into(file: &Path, own: &Path) -> Result<PathBuf> {
    let within = file.parent().context("there is nothing around it")?;
    if same_disk(within, own.ancestors().find(|p| p.is_dir()).context("there is no bin")?) {
        // It may still be another one, such as a part of the same disk that is somewhere else.
        if let Ok(p) = folder(own).and_then(|()| moved(file, own, file)) {
            return Ok(p);
        }
    }
    let top = within.ancestors().take_while(|p| same_disk(p, within)).last().unwrap_or(within);
    put_at(file, top)
}

/// Into the one of the disk whose uppermost folder that is.
fn put_at(file: &Path, top: &Path) -> Result<PathBuf> {
    // SAFETY: this always works.
    let user = unsafe { libc::getuid() };
    // Somebody may have made one for all users, in which nobody can take what is another's.
    let all = top.join(".Trash");
    let is_for_all = all.symlink_metadata().is_ok_and(|m| m.is_dir() && m.mode() & libc::S_ISVTX != 0);
    let bin = if is_for_all { all.join(user.to_string()) } else { top.join(format!(".Trash-{user}")) };
    folder(&bin)?;
    if !bin.symlink_metadata().is_ok_and(|m| m.is_dir() && m.uid() == user) {
        bail!("the bin of that disk is somebody else's");
    }
    moved(file, &bin, file.strip_prefix(top)?)
}

fn same_disk(a: &Path, b: &Path) -> bool {
    let disk = |p: &Path| p.metadata().ok().map(|m| m.dev());
    disk(a).is_some() && disk(a) == disk(b)
}

/// It is there, for nobody but the user.
fn folder(at: &Path) -> Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(at).with_context(|| "the bin cannot be made")
}

/// What file managers know it by is where it `was`.
fn moved(file: &Path, bin: &Path, was: &Path) -> Result<PathBuf> {
    let name = file.file_name().and_then(|n| n.to_str()).context("it has no name")?;
    let (files, infos) = (bin.join("files"), bin.join("info"));
    folder(&files)?;
    folder(&infos)?;
    for i in 1..10_000 {
        let name = numbered(name, i);
        let (to, info) = (files.join(&name), infos.join(format!("{name}.trashinfo")));
        if to.symlink_metadata().is_ok() {
            continue;
        }
        // Whoever has made this one has the name.
        let mut f = match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&info) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        };
        let text = format!("[Trash Info]\nPath={}\nDeletionDate={}\n", escaped(was), crate::ui::moment("T", ":"));
        if let Err(e) = f.write_all(text.as_bytes()).and_then(|()| fs::rename(file, &to)) {
            let _ = fs::remove_file(&info);
            return Err(e.into());
        }
        return Ok(to);
    }
    bail!("too many are called so in the bin")
}

/// The same name the first time, then with a number before its ending. A long one is cut, as more
/// follows it.
fn numbered(name: &str, i: usize) -> String {
    let (own, end) = name.rsplit_once('.').filter(|(own, end)| !own.is_empty() && end.len() < 12).unwrap_or((name, ""));
    let mut cut = own.len().min(220);
    while !own.is_char_boundary(cut) {
        cut -= 1;
    }
    let number = if i > 1 { format!(".{i}") } else { String::new() };
    format!("{}{number}{}{end}", &own[..cut], if end.is_empty() && !name.ends_with('.') { "" } else { "." })
}

/// Takes it out again, to this place, where nothing is.
pub fn take_back(binned: &Path, to: &Path) -> Result<()> {
    fs::rename(binned, to)?;
    if let (Some(bin), Some(name)) = (binned.parent().and_then(Path::parent), binned.file_name().and_then(|n| n.to_str())) {
        let _ = fs::remove_file(bin.join("info").join(format!("{name}.trashinfo")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_into_the_bin_can_be_taken_out_again() {
        let t = std::env::temp_dir().join(format!("wunoo-bin-{}", std::process::id()));
        let (docs, bin) = (t.join("Meus documentos"), t.join("own/Trash"));
        fs::create_dir_all(docs.join("Trip")).unwrap();
        let file = docs.join("Olá 100%.txt");
        let put = |text: &str| {
            fs::write(&file, text).unwrap();
            put_into(&file, &bin).unwrap()
        };
        let (one, two) = (put("one"), put("two"));
        assert_eq!((one.strip_prefix(&bin).unwrap(), two.strip_prefix(&bin).unwrap()), (Path::new("files/Olá 100%.txt"), Path::new("files/Olá 100%.2.txt")));
        assert_eq!((file.exists(), fs::read_to_string(&two).unwrap().as_str()), (false, "two"));
        // As file managers write it, too.
        let info = fs::read_to_string(bin.join("info/Olá 100%.2.txt.trashinfo")).unwrap();
        let lines: Vec<&str> = info.lines().collect();
        assert_eq!(lines[..2], ["[Trash Info]", &format!("Path={}/Meus%20documentos/Ol%C3%A1%20100%25.txt", t.display())]);
        let when = lines[2].strip_prefix("DeletionDate=").unwrap();
        assert!(when.len() == 19 && when.starts_with("20") && when.as_bytes()[10] == b'T' && when.matches(':').count() == 2, "{when}");
        assert_eq!(bin.metadata().unwrap().mode() & 0o777, 0o700);
        if let Ok(o) = std::process::Command::new("gio").arg("info").arg(&bin).output() {
            assert!(o.status.success());
        }
        take_back(&two, &file).unwrap();
        assert_eq!((fs::read_to_string(&file).unwrap().as_str(), bin.join("info").read_dir().unwrap().count()), ("two", 1));

        // A folder, with all that is in it, on another disk.
        fs::write(docs.join("Trip/map"), "map").unwrap();
        let trip = put_at(&docs.join("Trip"), &t).unwrap();
        // SAFETY: this always works.
        let there = t.join(format!(".Trash-{}", unsafe { libc::getuid() }));
        assert_eq!((trip.clone(), fs::read_to_string(trip.join("map")).unwrap().as_str()), (there.join("files/Trip"), "map"));
        assert!(fs::read_to_string(there.join("info/Trip.trashinfo")).unwrap().contains("\nPath=Meus%20documentos/Trip\n"));
        assert!(put_into(&docs.join("none"), &bin).is_err() && bin.join("info").read_dir().unwrap().count() == 1);
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn names_in_the_bin_are_different_ones() {
        assert_eq!((numbered("a.tar.gz", 1), numbered("a.tar.gz", 2)), ("a.tar.gz".into(), "a.tar.2.gz".into()));
        assert_eq!((numbered("Trip", 3), numbered("a.", 1), numbered("a.", 2)), ("Trip.3".into(), "a.".into(), "a.2.".into()));
        assert_eq!(numbered("v1. A long sentence", 2), "v1. A long sentence.2");
        let long = numbered(&format!("{}.jpg", "ç".repeat(125)), 2);
        assert!(long.len() < 240 && long.ends_with("ç.2.jpg"));
    }
}
