//! The programs of this computer, and what opens files and links.

use std::{
    ffi::OsStr,
    io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result};
use image::RgbaImage;
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::Gdi::{BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, ReleaseDC},
        Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
        System::Threading::CREATE_NO_WINDOW,
        UI::{
            Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW, ShellExecuteW},
            WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO, SW_SHOWNORMAL},
        },
    },
    core::PCWSTR,
};
use wunoo_core::say;

use super::wide;

#[derive(Debug, Clone, Default)]
pub struct Program {
    /// Its place in the start menu.
    pub id: String,
    pub name: String,
    at: PathBuf,
}

/// There is only the one way that Windows draws them.
pub async fn learn_theme() -> Result<()> {
    Ok(())
}

/// Those of the user come first.
fn menus() -> impl Iterator<Item = PathBuf> {
    ["APPDATA", "PROGRAMDATA"].into_iter().filter_map(std::env::var_os).map(|d| PathBuf::from(d).join(r"Microsoft\Windows\Start Menu\Programs"))
}

/// All in the start menu that starts something, in the order of their names.
pub fn all() -> Vec<Program> {
    let mut all: Vec<Program> = vec![];
    for top in menus() {
        let mut look = vec![(top.clone(), 0)];
        while let Some((dir, deep)) = look.pop() {
            for at in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
                if at.is_dir() {
                    if deep < 4 {
                        look.push((at, deep + 1));
                    }
                    continue;
                }
                let kind = at.extension().and_then(OsStr::to_str).unwrap_or_default().to_lowercase();
                let (Ok(id), Some(name)) = (at.strip_prefix(&top), at.file_stem()) else { continue };
                let (id, name) = (id.to_string_lossy().into_owned(), name.to_string_lossy().into_owned());
                // Nobody wants to do that from another room.
                let takes_away = name.to_lowercase().contains("uninstall");
                if ["lnk", "appref-ms"].contains(&kind.as_str()) && !takes_away && !all.iter().any(|p| p.id == id || p.name == name) {
                    all.push(Program { id, name, at });
                }
            }
        }
    }
    all.sort_by_key(|p| p.name.to_lowercase());
    all
}

pub fn find(id: &str) -> Option<Program> {
    all().into_iter().find(|p| p.id == id)
}

impl Program {
    pub fn start(&self) -> Result<()> {
        run(self.at.as_os_str()).with_context(|| say!("It does not start: {}", self.name))
    }

    /// What it looks like.
    pub fn look(&self) -> Option<RgbaImage> {
        let mut f = SHFILEINFOW::default();
        // SAFETY: a name with its end and a place for the answer. The icon is ours, and is taken away.
        unsafe {
            let n = SHGetFileInfoW(&wide(&self.at), FILE_ATTRIBUTE_NORMAL, Some(&mut f), size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON);
            if n == 0 || f.hIcon.is_invalid() {
                return None;
            }
            let p = drawn(f.hIcon);
            let _ = DestroyIcon(f.hIcon);
            p
        }
    }

    /// The same as PNG, for other devices.
    pub fn picture(&self) -> Option<Vec<u8>> {
        let mut png = io::Cursor::new(vec![]);
        self.look()?.write_to(&mut png, image::ImageFormat::Png).ok()?;
        Some(png.into_inner())
    }
}

/// The dots of an icon.
///
/// # Safety
/// It is there.
unsafe fn drawn(icon: HICON) -> Option<RgbaImage> {
    let mut i = ICONINFO::default();
    // SAFETY: gives two pictures, which are ours.
    unsafe {
        GetIconInfo(icon, &mut i).ok()?;
        let p = dots(i.hbmColor);
        for b in [i.hbmColor, i.hbmMask] {
            if !b.is_invalid() {
                let _ = DeleteObject(b.into());
            }
        }
        p
    }
}

/// The dots of a picture of Windows.
///
/// # Safety
/// It is there, or nothing.
pub(super) unsafe fn dots(of: HBITMAP) -> Option<RgbaImage> {
    let mut b = BITMAP::default();
    // SAFETY: there is room for as many dots as it is asked for.
    unsafe {
        if of.is_invalid() || GetObjectW(of.into(), size_of::<BITMAP>() as i32, Some((&raw mut b).cast())) == 0 {
            return None;
        }
        let (w, h) = (b.bmWidth, b.bmHeight.abs());
        if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // From the top to the bottom.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut all = vec![0u8; (w * h * 4) as usize];
        let screen = GetDC(None::<HWND>);
        let n = GetDIBits(screen, of, 0, h as u32, Some(all.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        if n != h {
            return None;
        }
        // Old ones do not say how much of them covers what is behind.
        let plain = all.chunks_exact(4).all(|p| p[3] == 0);
        for p in all.chunks_exact_mut(4) {
            p.swap(0, 2);
            if plain {
                p[3] = 255;
            }
        }
        RgbaImage::from_raw(w as u32, h as u32, all)
    }
}

/// A program that says nothing, and shows no window for that.
pub fn silent(program: &str) -> Command {
    let mut c = Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW.0);
    c
}

/// As it is written in a terminal.
pub fn command(line: &str) -> Result<()> {
    // It takes quotes in a way of its own, so it gets the line as it is.
    let mut c = silent("cmd.exe");
    c.raw_arg("/d /s /c \"").raw_arg(line).raw_arg("\"");
    c.spawn()?;
    Ok(())
}

/// With these, opening means to run what is in it.
const RUNS: [&str; 30] = [
    "exe", "com", "scr", "pif", "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi", "msp", "msc", "cpl", "hta", "jar", "reg", "lnk",
    "url", "appref-ms", "application", "gadget", "inf", "scf", "msix", "appx",
];

/// A link, a file or a folder, with the program that the user has for it. A program that came from
/// somewhere is only shown, and whoever wants to start it does so there.
pub fn open(what: impl AsRef<OsStr>) -> io::Result<()> {
    let what = what.as_ref();
    let file = Path::new(what);
    let kind = file.extension().and_then(OsStr::to_str).unwrap_or_default().trim_end_matches([' ', '.']).to_lowercase();
    if RUNS.contains(&kind.as_str()) && file.exists() {
        let mut c = Command::new("explorer.exe");
        c.raw_arg("/select,\"").raw_arg(std::path::absolute(file)?).raw_arg("\"");
        return c.spawn().map(drop);
    }
    run(what)
}

fn run(what: &OsStr) -> io::Result<()> {
    // SAFETY: a name with its end.
    let r = unsafe { ShellExecuteW(None, PCWSTR::null(), &wide(what), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    // As if it were 1990: more than 32 is good.
    if r.0 as usize > 32 { Ok(()) } else { Err(io::Error::from_raw_os_error(r.0 as i32)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_found_and_have_a_look() {
        super::super::driver::keep_pictures_whole();
        let all = all();
        println!("{} programs, such as {:?}", all.len(), all.first().map(|p| &p.name));
        if let Some(p) = all.first() {
            assert_eq!(find(&p.id).map(|f| f.name), Some(p.name.clone()));
            assert!(p.picture().is_some());
        }
    }
}
