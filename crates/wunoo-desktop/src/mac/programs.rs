//! The programs of this computer, for whoever wants to start one from another device, and what opens
//! links and files.

use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result};
use image::RgbaImage;
use objc2::{AnyThread, rc::autoreleasepool};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSDictionary, NSFileManager, NSString};
use wunoo_core::say;

#[derive(Debug, Clone, Default)]
pub struct Program {
    /// Where it is.
    pub id: String,
    pub name: String,
}

/// There is only the one way that a Mac draws them.
pub async fn learn_theme() -> Result<()> {
    Ok(())
}

/// Those of the user come first.
fn places() -> impl Iterator<Item = PathBuf> {
    dirs::home_dir().map(|h| h.join("Applications")).into_iter().chain(["/Applications", "/System/Applications"].map(PathBuf::from))
}

/// All in the folders for programs, in the order of their names.
pub fn all() -> Vec<Program> {
    let mut all: Vec<Program> = vec![];
    let mut look: Vec<(PathBuf, u8)> = places().map(|p| (p, 0)).collect();
    look.reverse();
    while let Some((dir, deep)) = look.pop() {
        for at in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if at.extension() != Some(OsStr::new("app")) {
                if deep < 2 && at.is_dir() {
                    look.push((at, deep + 1));
                }
                continue;
            }
            let Some(id) = at.to_str() else { continue };
            // In the language of the user.
            let name = autoreleasepool(|_| NSFileManager::defaultManager().displayNameAtPath(&NSString::from_str(id)).to_string());
            let name = name.strip_suffix(".app").unwrap_or(&name).to_string();
            if !all.iter().any(|p| p.name == name) {
                all.push(Program { id: id.into(), name });
            }
        }
    }
    all.sort_by_cached_key(|p| p.name.to_lowercase());
    all
}

pub fn find(id: &str) -> Option<Program> {
    all().into_iter().find(|p| p.id == id)
}

impl Program {
    pub fn start(&self) -> Result<()> {
        run(&["-a", &self.id]).with_context(|| say!("It does not start: {}", self.name))
    }

    /// What it looks like.
    pub fn look(&self) -> Option<RgbaImage> {
        Some(image::load_from_memory(&self.picture()?).ok()?.into_rgba8())
    }

    /// The same as PNG, for other devices.
    pub fn picture(&self) -> Option<Vec<u8>> {
        autoreleasepool(|_| {
            let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&self.id));
            let mut room = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 96.0, height: 96.0 } };
            // SAFETY: a place that is there until it returns, and nothing else.
            let i = unsafe { icon.CGImageForProposedRect_context_hints(&mut room, None, None) }?;
            png(&NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &i))
        })
    }
}

pub(super) fn png(of: &NSBitmapImageRep) -> Option<Vec<u8>> {
    // SAFETY: nothing is asked for with it.
    unsafe { of.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }.map(|d| d.to_vec())
}

/// A program that says nothing.
pub fn silent(program: &str) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c
}

/// As it is written in a terminal.
pub fn command(line: &str) -> Result<()> {
    let mut child = silent("/bin/zsh").arg("-lc").arg(line).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// With these, opening means to run what is in it.
const RUNS: [&str; 22] = [
    "app", "command", "tool", "terminal", "pkg", "mpkg", "workflow", "action", "scpt", "scptd", "applescript", "jar", "sh", "zsh", "bash", "py", "rb", "pl", "prefpane",
    "saver", "inetloc", "fileloc",
];

/// A link, a file or a folder, with the program that the user has for it. A program that came from
/// somewhere is only shown, and whoever wants to start it does so there.
pub fn open(what: impl AsRef<OsStr>) -> io::Result<()> {
    let what = what.as_ref();
    let file = Path::new(what);
    if !file.exists() {
        // The name of a file cannot be taken for something that it is to do.
        return run(&[OsStr::new("-u"), what]);
    }
    let at = std::path::absolute(file)?;
    let runs = is_run(&at) || std::fs::metadata(&at).is_ok_and(|m| m.is_file() && std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0);
    if runs { run(&[OsStr::new("-R"), at.as_os_str()]) } else { run(&[at.as_os_str()]) }
}

fn is_run(file: &Path) -> bool {
    let kind = file.extension().and_then(OsStr::to_str).unwrap_or_default().to_lowercase();
    RUNS.contains(&kind.as_str())
}

fn run(with: &[impl AsRef<OsStr>]) -> io::Result<()> {
    let done = silent("/usr/bin/open").args(with).status()?;
    if done.success() { Ok(()) } else { Err(io::Error::other("the Mac does not open it")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_found_and_have_a_look() {
        let all = all();
        println!("{} programs, such as {:?}", all.len(), all.first().map(|p| &p.name));
        let p = all.iter().find(|p| p.id == "/System/Applications/Calculator.app").expect("every Mac has it");
        assert_eq!(find(&p.id).map(|f| f.name), Some(p.name.clone()));
        let l = p.look().unwrap();
        assert!(l.width() >= 64 && l.pixels().any(|d| d[3] == 255));
    }

    #[test]
    fn what_would_run_is_only_shown() {
        for (f, runs) in [("/x/a.command", true), ("/x/Some.App", true), ("/x/a.pdf", false), ("/x/app", false)] {
            assert_eq!(is_run(Path::new(f)), runs, "{f}");
        }
    }
}
