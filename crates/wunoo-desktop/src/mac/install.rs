//! `wunoo install`: the start with the Mac, and permission for the browser extension to talk to this
//! program. Everything is for the user who does it.

use std::{fs, path::{Path, PathBuf}};

use anyhow::{Context, Result, bail};
use serde_json::json;
use wunoo_core::{say, words};

use super::{ID, services::SEND};

const HOST: &str = "app.wunoo.host";
/// Derived from the public key in the extension's manifest.
const CHROME_ID: &str = include_str!("../../../../apps/browser-extension/chrome-id.txt");
const FIREFOX_ID: &str = "wunoo@wunoo.app";
/// Where browsers look for programs that their extensions may talk to.
const BROWSERS: [&str; 5] = ["Google/Chrome", "Chromium", "Microsoft Edge", "BraveSoftware/Brave-Browser", "Vivaldi"];

fn library() -> Result<PathBuf> {
    Ok(dirs::home_dir().context("no home directory")?.join("Library"))
}

fn start() -> Result<PathBuf> {
    Ok(library()?.join(format!("LaunchAgents/{ID}.plist")))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn write(path: &Path, text: &str) -> Result<()> {
    fs::create_dir_all(path.parent().context("no folder")?)?;
    fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    println!("  {}", path.display());
    Ok(())
}

fn starts(exe: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict>\n\
         <key>Label</key><string>{ID}</string>\n\
         <key>ProgramArguments</key><array><string>{}</string><string>--hidden</string></array>\n\
         <key>RunAtLoad</key><true/>\n\
         <key>ProcessType</key><string>Interactive</string>\n\
         </dict></plist>\n",
        escape(exe)
    )
}

fn host(exe: &str, whom: &str, who: serde_json::Value) -> Result<String> {
    Ok(serde_json::to_string_pretty(&json!({ "name": HOST, "description": "Wunoo", "path": exe, "type": "stdio", whom: who }))?)
}

fn hosts(of: &Path) -> impl Iterator<Item = PathBuf> {
    let within = of.join("Application Support");
    BROWSERS.into_iter().map(move |b| within.join(b)).filter(|b| b.exists()).map(|b| b.join(format!("NativeMessagingHosts/{HOST}.json")))
}

fn firefox(of: &Path) -> PathBuf {
    of.join(format!("Application Support/Mozilla/NativeMessagingHosts/{HOST}.json"))
}

pub fn install() -> Result<()> {
    let exe = std::env::current_exe()?.display().to_string();
    // The Mac runs a program that was just downloaded from a place that is gone the next time.
    if exe.contains("/AppTranslocation/") || exe.starts_with("/Volumes/") {
        bail!(say!("Move Wunoo to the folder Applications first, and open it there"));
    }
    let of = library()?;
    println!("Installing for {exe}:");
    write(&start()?, &starts(&exe))?;
    for p in hosts(&of) {
        write(&p, &host(&exe, "allowed_origins", json!([format!("chrome-extension://{}/", CHROME_ID.trim())]))?)?;
    }
    write(&firefox(&of), &host(&exe, "allowed_extensions", json!([FIREFOX_ID]))?)?;
    println!("Done. Wunoo starts with this Mac from now on.");
    Ok(())
}

/// Takes away all that [`install`] has done. The settings and the devices stay.
pub fn uninstall() -> Result<()> {
    let of = library()?;
    for p in hosts(&of).chain([firefox(&of), start()?]) {
        match fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e).with_context(|| format!("removing {}", p.display())),
            _ => {}
        }
    }
    Ok(())
}

/// Whoever opens it out of the folder Applications wants it to stay, and to start with the Mac from then
/// on. That is done once, so whoever has taken it away again is left alone.
pub fn settle() {
    let once = crate::settings::data_dir().join("settled");
    let is_there = std::env::current_exe().is_ok_and(|e| e.starts_with("/Applications") || dirs::home_dir().is_some_and(|h| e.starts_with(h.join("Applications"))));
    if !is_there || once.exists() || std::env::var_os("WUNOO_HOME").is_some() {
        return;
    }
    if let Err(e) = install().and_then(|()| Ok(fs::write(once, "")?)) {
        tracing::warn!("Wunoo does not start with this Mac: {e:#}");
    }
}

/// The app without the program itself, which `scripts/mac-app.sh` adds and signs.
pub fn package(root: &Path) -> Result<()> {
    let of = root.join("Wunoo.app/Contents");
    write(&of.join("Info.plist"), &about())?;
    let icon = of.join("Resources/wunoo.icns");
    fs::create_dir_all(of.join("Resources"))?;
    fs::write(&icon, icons()?)?;
    println!("  {}", icon.display());
    // What the Mac itself says about Wunoo. English is one of them, or whoever speaks another language that is
    // not there gets the first one that is.
    for (language, _) in words::languages() {
        let all = words::words(language);
        let said = |english: &str| all.get(english).map_or(english, String::as_str).replace('"', "\\\"");
        let line = |of: &str, english: &str| format!("\"{of}\" = \"{}\";\n", said(english));
        let of = of.join(format!("Resources/{language}.lproj"));
        write(&of.join("InfoPlist.strings"), &ASKS.map(|(k, v)| line(k, v)).concat())?;
        write(&of.join("ServicesMenu.strings"), &line(SEND, SEND))?;
    }
    Ok(())
}

/// What the Mac says when it asks the user.
const ASKS: [(&str, &str); 4] = [
    ("NSAppleEventsUsageDescription", "Your other devices can then control what plays here, and turn this Mac off when you ask for it."),
    ("NSAudioCaptureUsageDescription", "What this Mac plays can then be heard on your other devices, too, at the same moment. Nothing is recorded."),
    ("NSLocalNetworkUsageDescription", "Your devices find each other on your own network, and talk to each other directly."),
    ("NSMicrophoneUsageDescription", "Another device can then hear you, when you talk to it from here."),
];

fn about() -> String {
    let texts = [
        ("CFBundleDevelopmentRegion", "en"),
        ("CFBundleExecutable", "wunoo"),
        ("CFBundleIconFile", "wunoo"),
        ("CFBundleIdentifier", ID),
        ("CFBundleInfoDictionaryVersion", "6.0"),
        ("CFBundleName", "Wunoo"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleShortVersionString", env!("CARGO_PKG_VERSION")),
        ("CFBundleVersion", env!("CARGO_PKG_VERSION")),
        ("LSApplicationCategoryType", "public.app-category.utilities"),
        ("LSMinimumSystemVersion", "13.0"),
        ("NSHumanReadableCopyright", "Copyright (C) 2026 Tnsor Labs, Lda. GPL-3.0"),
    ];
    let all: String = texts.iter().chain(&ASKS).map(|(k, v)| format!("<key>{k}</key><string>{}</string>\n", escape(v))).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict>\n{all}\
         <key>NSBonjourServices</key><array><string>_wunoo._udp</string></array>\n\
         <key>NSHighResolutionCapable</key><true/>\n\
         <key>NSSupportsAutomaticGraphicsSwitching</key><true/>\n\
         <key>NSServices</key><array><dict>\n\
         <key>NSMenuItem</key><dict><key>default</key><string>{SEND}</string></dict>\n\
         <key>NSMessage</key><string>send</string>\n\
         <key>NSPortName</key><string>Wunoo</string>\n\
         <key>NSRequiredContext</key><dict/>\n\
         <key>NSSendFileTypes</key><array><string>public.item</string></array>\n\
         </dict></array>\n\
         </dict></plist>\n"
    )
}

/// Pictures of several sizes in one file, each with its name and length before it.
fn icons() -> Result<Vec<u8>> {
    let t = resvg::usvg::Tree::from_data(include_bytes!("../../../../assets/wunoo.svg"), &Default::default())?;
    let mut all = vec![];
    for (name, size) in [(b"ic11", 32u32), (b"ic12", 64), (b"ic07", 128), (b"ic08", 256), (b"ic09", 512), (b"ic10", 1024)] {
        let mut p = resvg::tiny_skia::Pixmap::new(size, size).context("no room for it")?;
        // Others have as much room around them.
        let within = size as f32 * 824.0 / 1024.0;
        let (by, off) = (within / t.size().width(), (size as f32 - within) / 2.0);
        resvg::render(&t, resvg::tiny_skia::Transform::from_row(by, 0.0, 0.0, by, off, off), &mut p.as_mut());
        let png = p.encode_png()?;
        all.extend_from_slice(name);
        all.extend_from_slice(&(png.len() as u32 + 8).to_be_bytes());
        all.extend(png);
    }
    let mut file = b"icns".to_vec();
    file.extend_from_slice(&(all.len() as u32 + 8).to_be_bytes());
    file.extend(all);
    Ok(file)
}
