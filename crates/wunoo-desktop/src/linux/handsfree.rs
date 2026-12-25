//! Talking on this computer. To a phone, the computer is a Bluetooth hands-free unit:
//! when one connects during a call, the phone moves the sound to it, and when it leaves,
//! the phone takes the sound back. The sound system does the rest.

use std::{collections::HashMap, time::Duration};

use anyhow::{Context, Result, bail};
use zbus::{
    Connection,
    zvariant::{OwnedObjectPath, OwnedValue},
};

/// What a phone offers, and what this computer has to be.
const PHONE: &str = "0000111f-0000-1000-8000-00805f9b34fb";
const UNIT: &str = "0000111e-0000-1000-8000-00805f9b34fb";

type Interfaces = HashMap<String, HashMap<String, OwnedValue>>;

struct Found {
    path: OwnedObjectPath,
    name: String,
    connected: bool,
}

fn text(p: &HashMap<String, OwnedValue>, k: &str) -> String {
    p.get(k).and_then(|v| v.downcast_ref::<String>().ok()).unwrap_or_default()
}

fn flag(p: &HashMap<String, OwnedValue>, k: &str) -> bool {
    p.get(k).and_then(|v| v.downcast_ref::<bool>().ok()).unwrap_or(false)
}

fn offers(p: &HashMap<String, OwnedValue>, uuid: &str) -> bool {
    let list = p.get("UUIDs").and_then(|v| v.try_clone().ok()).and_then(|v| Vec::<String>::try_from(v).ok());
    list.is_some_and(|l| l.iter().any(|u| u == uuid))
}

/// The one called `name`, or the only one there is. People rename phones in one place
/// and not in the other.
fn pick(mut phones: Vec<Found>, name: &str) -> Result<Found> {
    if let Some(i) = phones.iter().position(|p| p.name.eq_ignore_ascii_case(name)) {
        return Ok(phones.swap_remove(i));
    }
    match phones.len() {
        1 => Ok(phones.remove(0)),
        0 => bail!("Pair {name} with this computer in the Bluetooth settings first, just once"),
        _ => {
            // The one in use is most likely the one meant.
            let mut near = phones.into_iter().filter(|p| p.connected);
            match (near.next(), near.next()) {
                (Some(p), None) => Ok(p),
                _ => bail!("Several phones are paired by Bluetooth. Name the right one {name} in the Bluetooth settings"),
            }
        }
    }
}

async fn find(bus: &Connection, name: &str) -> Result<Found> {
    let reply = bus
        .call_method(Some("org.bluez"), "/", Some("org.freedesktop.DBus.ObjectManager"), "GetManagedObjects", &())
        .await
        .context("This computer has no Bluetooth")?;
    let all: HashMap<OwnedObjectPath, Interfaces> = reply.body().deserialize()?;
    let mut phones = vec![];
    let (mut on, mut able) = (false, false);
    for (path, mut i) in all {
        if let Some(a) = i.get("org.bluez.Adapter1") {
            on |= flag(a, "Powered");
            able |= offers(a, UNIT);
        }
        if let Some(d) = i.remove("org.bluez.Device1")
            && flag(&d, "Paired")
            && offers(&d, PHONE)
        {
            phones.push(Found { path, name: text(&d, "Alias"), connected: flag(&d, "Connected") });
        }
    }
    if !on {
        bail!("Turn on Bluetooth on this computer first");
    }
    if !able {
        bail!("The sound system of this computer cannot take calls. PipeWire can");
    }
    pick(phones, name)
}

/// What is missing before calls on `phone` can be talked through here; `None` if nothing is.
pub async fn missing(phone: &str) -> Option<String> {
    let bus = match Connection::system().await {
        Ok(b) => b,
        Err(_) => return Some("This computer has no Bluetooth".into()),
    };
    find(&bus, phone).await.err().map(|e| format!("{e:#}"))
}

/// Opens the desktop's own settings, for sound or for Bluetooth.
pub fn open_settings(sound: bool) -> Result<()> {
    let known: [(&str, &[&str]); 5] = if sound {
        [
            ("gnome-control-center", &["sound"]),
            ("unity-control-center", &["sound"]),
            ("systemsettings", &["kcm_pulseaudio"]),
            ("cinnamon-settings", &["sound"]),
            ("pavucontrol", &[]),
        ]
    } else {
        [
            ("gnome-control-center", &["bluetooth"]),
            ("unity-control-center", &["bluetooth"]),
            ("systemsettings", &["kcm_bluetooth"]),
            ("blueman-manager", &[]),
            ("cinnamon-settings", &["blueberry"]),
        ]
    };
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    // On Unity both are often installed, and only its own works.
    let order = known.iter().filter(|k| desktop.contains("unity") && k.0.starts_with("unity")).chain(&known);
    for (program, args) in order {
        if let Ok(mut child) = std::process::Command::new(program).args(*args).spawn() {
            std::thread::spawn(move || child.wait());
            return Ok(());
        }
    }
    bail!("Open the {} settings of this computer yourself", if sound { "sound" } else { "Bluetooth" })
}

/// Brings the sound of the call on `phone` here, or gives it back.
pub async fn talk(phone: &str, here: bool) -> Result<()> {
    let bus = Connection::system().await.context("This computer has no Bluetooth")?;
    let found = find(&bus, phone).await?;
    let method = if here { "ConnectProfile" } else { "DisconnectProfile" };
    let call = bus.call_method(Some("org.bluez"), &found.path, Some("org.bluez.Device1"), method, &(PHONE,));
    match tokio::time::timeout(Duration::from_secs(15), call).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) if here && e.to_string().contains("AlreadyConnected") => Ok(()),
        Ok(Err(e)) if !here && e.to_string().contains("NotConnected") => Ok(()),
        Ok(Err(e)) => {
            tracing::warn!("hands-free {method} failed: {e}");
            bail!("{phone} did not answer by Bluetooth. Check that it is on there, and close by")
        }
        Err(_) => bail!("{phone} did not answer by Bluetooth in time"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_phone_that_is_meant() {
        let phones = |names: &[&str]| {
            let one = |n: &&str| Found {
                path: OwnedObjectPath::default(),
                name: n.trim_end_matches('*').into(),
                connected: n.ends_with('*'),
            };
            names.iter().map(one).collect::<Vec<_>>()
        };
        assert_eq!(pick(phones(&["Old", "Pixel 9"]), "pixel 9").unwrap().name, "Pixel 9");
        assert_eq!(pick(phones(&["Renamed"]), "Pixel 9").unwrap().name, "Renamed");
        assert!(pick(phones(&["Old", "Older"]), "Pixel 9").is_err());
        assert_eq!(pick(phones(&["Old", "Renamed*"]), "Pixel 9").unwrap().name, "Renamed");
        assert_eq!(pick(phones(&["Old*", "Pixel 9"]), "Pixel 9").unwrap().name, "Pixel 9");
        assert!(pick(phones(&["Old*", "Older*"]), "Pixel 9").is_err());
        assert!(pick(phones(&[]), "Pixel 9").is_err());
    }
}
