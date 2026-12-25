//! Whether this desktop wants things to move. Some people get sick of it, or have a slow machine.

use anyhow::Result;
use futures_util::StreamExt;
use zbus::{Connection, Proxy, zvariant::OwnedValue};

/// Tells now, and whenever it changes. Without an answer, things move.
pub async fn watch(tell: impl Fn(bool)) -> Result<()> {
    let conn = Connection::session().await?;
    let portal = Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .await?;
    let mut changes = portal.receive_signal("SettingChanged").await?;
    tell(wanted(&portal).await);
    while let Some(m) = changes.next().await {
        let Ok((space, key, _)) = m.body().deserialize::<(String, String, OwnedValue)>() else { continue };
        if KEYS.iter().any(|(s, k, _)| *s == space && *k == key) {
            tell(wanted(&portal).await);
        }
    }
    Ok(())
}

/// Where each desktop has it, and what it says if nothing is to move.
const KEYS: [(&str, &str, fn(&OwnedValue) -> bool); 3] = [
    ("org.freedesktop.appearance", "reduced-motion", |v| u32::try_from(v).is_ok_and(|n| n == 1)),
    ("org.gnome.desktop.interface", "enable-animations", |v| bool::try_from(v).is_ok_and(|on| !on)),
    ("org.kde.kdeglobals.KDE", "AnimationDurationFactor", |v| {
        <&str>::try_from(v).ok().and_then(|s| s.parse::<f32>().ok()).is_some_and(|f| f == 0.0)
    }),
];

async fn wanted(portal: &Proxy<'_>) -> bool {
    for (space, key, still) in KEYS {
        // The older of the two ways to ask wraps its answer twice, and is there on every desktop.
        let Ok(v) = portal.call::<_, _, OwnedValue>("Read", &(space, key)).await else { continue };
        let v = v.downcast_ref::<zbus::zvariant::Value>().ok().and_then(|v| v.try_to_owned().ok()).unwrap_or(v);
        if still(&v) {
            return false;
        }
    }
    true
}
