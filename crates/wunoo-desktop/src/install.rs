//! `wunoo install`: menu entry, autostart, "Send with Wunoo" in file managers, and
//! permission for the browser extension to talk to this program. Everything goes in
//! the user's home; no root needed.

use std::{fs, path::Path};

use anyhow::{Context, Result};
use serde_json::json;

use crate::system::display::link;

const HOST: &str = "app.wunoo.host";
/// Derived from the public key in the extension's manifest.
const CHROME_ID: &str = include_str!("../../../apps/browser-extension/chrome-id.txt");
const FIREFOX_ID: &str = "wunoo@wunoo.app";
const ICON: &str = include_str!("../../../assets/wunoo.svg");

fn write(path: &Path, text: &str, exec: bool) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    if exec {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    println!("  {}", path.display());
    Ok(())
}

fn menu_entry(exe: &str, args: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Wunoo\nComment=Your devices, working as one\n\
         Exec={exe}{args}\nIcon=wunoo\nTerminal=false\nCategories=Network;Utility;\n\
         StartupWMClass=wunoo\n"
    )
}

/// "Send with Wunoo" in Dolphin.
fn kde_service(exe: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Service\nMimeType=all/all;inode/directory;\nActions=wunoo\n\n\
         [Desktop Action wunoo]\nName=Send with Wunoo\nIcon=wunoo\nExec={exe} send %F\n"
    )
}

fn chrome_host(exe: &str) -> Result<String> {
    Ok(serde_json::to_string_pretty(&json!({
        "name": HOST, "description": "Wunoo", "path": exe, "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{}/", CHROME_ID.trim())],
    }))?)
}

fn firefox_host(exe: &str) -> Result<String> {
    Ok(serde_json::to_string_pretty(&json!({
        "name": HOST, "description": "Wunoo", "path": exe, "type": "stdio",
        "allowed_extensions": [FIREFOX_ID],
    }))?)
}

/// The same for every user of a computer, below `root`; `scripts/deb.sh` packs it.
pub fn package(root: &Path) -> Result<()> {
    const EXE: &str = "/usr/bin/wunoo";
    let at = |p: &str| root.join(p);
    write(&at("usr/share/applications/wunoo.desktop"), &menu_entry(EXE, ""), false)?;
    write(&at("etc/xdg/autostart/wunoo.desktop"), &menu_entry(EXE, " --hidden"), false)?;
    write(&at("usr/share/icons/hicolor/scalable/apps/wunoo.svg"), ICON, false)?;
    write(&at("usr/share/kio/servicemenus/wunoo.desktop"), &kde_service(EXE), true)?;
    write(&at(link::POLICY.trim_start_matches('/')), &link::policy(), false)?;
    for dir in ["etc/opt/chrome", "etc/chromium", "etc/opt/edge"] {
        write(&at(&format!("{dir}/native-messaging-hosts/{HOST}.json")), &chrome_host(EXE)?, false)?;
    }
    write(&at(&format!("usr/lib/mozilla/native-messaging-hosts/{HOST}.json")), &firefox_host(EXE)?, false)
}

pub fn install() -> Result<()> {
    let home = dirs::home_dir().context("no home directory")?;
    let data = dirs::data_dir().context("no data directory")?;
    let config = dirs::config_dir().context("no config directory")?;
    let exe = std::env::current_exe()?.display().to_string();
    let quoted = format!("\"{exe}\"");
    println!("Installing for {exe}:");

    write(&data.join("applications/wunoo.desktop"), &menu_entry(&quoted, ""), false)?;
    write(&config.join("autostart/wunoo.desktop"), &menu_entry(&quoted, " --hidden"), false)?;
    write(&data.join("icons/hicolor/scalable/apps/wunoo.svg"), ICON, false)?;

    let script = format!(
        "#!/bin/sh\n# Nautilus passes one selected path per line.\n\
         printf '%s' \"$NAUTILUS_SCRIPT_SELECTED_FILE_PATHS\" | tr '\\n' '\\0' | xargs -0 {quoted} send\n"
    );
    write(&data.join("nautilus/scripts/Send with Wunoo"), &script, true)?;
    write(&data.join("kio/servicemenus/wunoo.desktop"), &kde_service(&quoted), true)?;

    for dir in ["google-chrome", "chromium", "microsoft-edge", "BraveSoftware/Brave-Browser", "vivaldi"] {
        let base = config.join(dir);
        if base.exists() {
            let p = base.join(format!("NativeMessagingHosts/{HOST}.json"));
            write(&p, &chrome_host(&exe)?, false)?;
        }
    }
    let p = home.join(format!(".mozilla/native-messaging-hosts/{HOST}.json"));
    write(&p, &firefox_host(&exe)?, false)?;
    println!("Done. Wunoo starts with your session from now on.");
    Ok(())
}
