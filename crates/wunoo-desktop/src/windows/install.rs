//! `wunoo install`: the start menu, the start with Windows, "Send with Wunoo" in the Explorer, and
//! permission for the browser extension to talk to this program. Everything is for the user who
//! does it; no administrator is needed.

use std::{fs, path::{Path, PathBuf}};

use anyhow::{Context, Result, bail};
use serde_json::json;
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, PROPERTYKEY, WIN32_ERROR},
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance, IPersistFile, StructuredStorage::PROPVARIANT},
            Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteTreeW, RegSetKeyValueW},
        },
        UI::Shell::{IShellLinkW, PropertiesSystem::IPropertyStore, ShellLink},
    },
    core::{GUID, Interface, PCWSTR},
};

use super::{ID, wide};
use crate::settings;

const HOST: &str = "app.wunoo.host";
/// Derived from the public key in the extension's manifest.
const CHROME_ID: &str = include_str!("../../../../apps/browser-extension/chrome-id.txt");
const FIREFOX_ID: &str = "wunoo@wunoo.app";
const START: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where browsers look for programs that their extensions may talk to.
const BROWSERS: [&str; 4] = [r"Software\Google\Chrome", r"Software\Chromium", r"Software\Microsoft\Edge", r"Software\Vivaldi"];
const FIREFOX: &str = r"Software\Mozilla";
/// In the menu of files, and in that of folders.
const SEND: [&str; 2] = [r"Software\Classes\*\shell\Wunoo", r"Software\Classes\Directory\shell\Wunoo"];

/// The name that is shown with its messages, and by which Windows keeps them apart from others.
fn names() -> String {
    format!(r"Software\Classes\AppUserModelId\{ID}")
}

/// `value`: its name, or nothing for the one without.
fn set(key: &str, value: &str, to: &str) -> Result<()> {
    let (text, name) = (wide(to), wide(value));
    let name = if value.is_empty() { PCWSTR::null() } else { PCWSTR(name.as_ptr()) };
    // SAFETY: texts with their ends, and the size with it. Only for this user.
    unsafe {
        let size = (text.len() as u32 + 1) * 2;
        RegSetKeyValueW(HKEY_CURRENT_USER, &wide(key), name, REG_SZ.0, Some(text.as_ptr().cast()), size).ok().with_context(|| format!("cannot write {key}"))
    }
}

fn remove(key: &str) -> Result<()> {
    // SAFETY: a text with its end. Only what Wunoo has written is named here.
    match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &wide(key)) } {
        WIN32_ERROR(0) | ERROR_FILE_NOT_FOUND => Ok(()),
        e => e.ok().with_context(|| format!("cannot remove {key}")),
    }
}

/// Without this, Windows shows no messages of a program that is not from the store.
pub fn name_messages() -> Result<()> {
    set(&names(), "DisplayName", "Wunoo")?;
    let icon = settings::data_dir().join("wunoo.png");
    if !icon.exists() {
        fs::create_dir_all(settings::data_dir())?;
        fs::write(&icon, look(256)?)?;
    }
    set(&names(), "IconUri", &icon.display().to_string())
}

fn look(size: u32) -> Result<Vec<u8>> {
    let t = resvg::usvg::Tree::from_data(include_bytes!("../../../../assets/wunoo.svg"), &Default::default())?;
    let mut p = resvg::tiny_skia::Pixmap::new(size, size).context("no room for it")?;
    let by = size as f32 / t.size().width().max(t.size().height());
    resvg::render(&t, resvg::tiny_skia::Transform::from_scale(by, by), &mut p.as_mut());
    Ok(p.encode_png()?)
}

fn start_menu() -> Result<PathBuf> {
    Ok(dirs::data_dir().context("no place for programs")?.join(r"Microsoft\Windows\Start Menu\Programs\Wunoo.lnk"))
}

fn shortcut(at: &Path, exe: &str) -> Result<()> {
    // SAFETY: texts with their ends. The key is the one that Windows has for this name.
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL)?;
        l.SetPath(&wide(exe))?;
        l.SetDescription(&wide("Your devices, working as one"))?;
        const NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };
        let s: IPropertyStore = l.cast()?;
        s.SetValue(&NAME, &PROPVARIANT::from(ID))?;
        s.Commit()?;
        if let Some(d) = at.parent() {
            fs::create_dir_all(d)?;
        }
        Ok(l.cast::<IPersistFile>()?.Save(&wide(at), true)?)
    }
}

fn host(exe: &str, whom: &str, who: serde_json::Value) -> Result<String> {
    Ok(serde_json::to_string_pretty(&json!({ "name": HOST, "description": "Wunoo", "path": exe, "type": "stdio", whom: who }))?)
}

pub fn install() -> Result<()> {
    super::driver::keep_pictures_whole();
    let exe = std::env::current_exe()?.display().to_string();
    println!("Installing for {exe}:");
    shortcut(&start_menu()?, &exe).context("no entry in the start menu")?;
    println!("  start menu");
    set(START, "Wunoo", &format!("\"{exe}\" --hidden"))?;
    println!("  start with Windows");
    for key in SEND {
        set(key, "", "Send with Wunoo")?;
        set(key, "Icon", &format!("\"{exe}\",0"))?;
        set(&format!(r"{key}\command"), "", &format!("\"{exe}\" send \"%1\""))?;
    }
    println!("  Send with Wunoo in the Explorer");
    let dir = settings::data_dir();
    fs::create_dir_all(&dir)?;
    let (chrome, firefox) = (dir.join("chrome-host.json"), dir.join(format!("{HOST}.json")));
    fs::write(&chrome, host(&exe, "allowed_origins", json!([format!("chrome-extension://{}/", CHROME_ID.trim())]))?)?;
    fs::write(&firefox, host(&exe, "allowed_extensions", json!([FIREFOX_ID]))?)?;
    for b in BROWSERS {
        set(&format!(r"{b}\NativeMessagingHosts\{HOST}"), "", &chrome.display().to_string())?;
    }
    set(&format!(r"{FIREFOX}\NativeMessagingHosts\{HOST}"), "", &firefox.display().to_string())?;
    println!("  browsers");
    name_messages()?;
    println!("Done. Wunoo starts with Windows from now on.");
    Ok(())
}

/// Takes away all that [`install`] has done. The settings and the devices stay.
pub fn uninstall() -> Result<()> {
    for key in SEND {
        remove(key)?;
    }
    for b in BROWSERS.into_iter().chain([FIREFOX]) {
        remove(&format!(r"{b}\NativeMessagingHosts\{HOST}"))?;
    }
    remove(&names())?;
    super::webcam::forget();
    // SAFETY: texts with their ends. It may not be there.
    let _ = unsafe { windows::Win32::System::Registry::RegDeleteKeyValueW(HKEY_CURRENT_USER, &wide(START), &wide("Wunoo")) };
    match fs::remove_file(start_menu()?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

pub fn package(_: &Path) -> Result<()> {
    bail!("this makes packages for Linux")
}
