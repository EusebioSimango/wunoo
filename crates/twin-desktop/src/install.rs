//! `twin install`: menu entry, autostart, "Send with Twin" in file managers, and
//! permission for the browser extension to talk to this program. Everything goes in
//! the user's home; no root needed.

use std::{fs, path::Path};

use anyhow::{Context, Result};
use serde_json::json;

const HOST: &str = "app.twin.host";
/// Derived from the public key in the extension's manifest.
const CHROME_ID: &str = include_str!("../../../apps/browser-extension/chrome-id.txt");
const FIREFOX_ID: &str = "twin@twin.app";
const ICON: &str = include_str!("../../../assets/twin.svg");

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

pub fn install() -> Result<()> {
    let home = dirs::home_dir().context("no home directory")?;
    let data = dirs::data_dir().context("no data directory")?;
    let config = dirs::config_dir().context("no config directory")?;
    let exe = std::env::current_exe()?.display().to_string();
    let quoted = format!("\"{exe}\"");
    println!("Installing for {exe}:");

    let entry = |args: &str| {
        format!(
            "[Desktop Entry]\nType=Application\nName=Twin\nComment=Your devices, working as one\n\
             Exec={quoted}{args}\nIcon=twin\nTerminal=false\nCategories=Network;Utility;\n\
             StartupWMClass=twin\n"
        )
    };
    write(&data.join("applications/twin.desktop"), &entry(""), false)?;
    write(&config.join("autostart/twin.desktop"), &entry(" --hidden"), false)?;
    write(&data.join("icons/hicolor/scalable/apps/twin.svg"), ICON, false)?;

    let script = format!(
        "#!/bin/sh\n# Nautilus passes one selected path per line.\n\
         printf '%s' \"$NAUTILUS_SCRIPT_SELECTED_FILE_PATHS\" | tr '\\n' '\\0' | xargs -0 {quoted} send\n"
    );
    write(&data.join("nautilus/scripts/Send with Twin"), &script, true)?;
    let service = format!(
        "[Desktop Entry]\nType=Service\nMimeType=all/all;inode/directory;\nActions=twin\n\n\
         [Desktop Action twin]\nName=Send with Twin\nIcon=twin\nExec={quoted} send %F\n"
    );
    write(&data.join("kio/servicemenus/twin.desktop"), &service, true)?;

    let chrome = json!({
        "name": HOST, "description": "Twin", "path": exe, "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{}/", CHROME_ID.trim())],
    });
    for dir in ["google-chrome", "chromium", "microsoft-edge", "BraveSoftware/Brave-Browser", "vivaldi"] {
        let base = config.join(dir);
        if base.exists() {
            let p = base.join(format!("NativeMessagingHosts/{HOST}.json"));
            write(&p, &serde_json::to_string_pretty(&chrome)?, false)?;
        }
    }
    let firefox = json!({
        "name": HOST, "description": "Twin", "path": exe, "type": "stdio",
        "allowed_extensions": [FIREFOX_ID],
    });
    let p = home.join(format!(".mozilla/native-messaging-hosts/{HOST}.json"));
    write(&p, &serde_json::to_string_pretty(&firefox)?, false)?;
    println!("Done. Twin starts with your session from now on.");
    Ok(())
}
