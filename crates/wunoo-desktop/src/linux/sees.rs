//! How somebody sees best, as this desktop was told: whether things move, as some people get sick of
//! it, how large text is, and whether it has to stand out more.

use anyhow::Result;
use futures_util::StreamExt;
use zbus::{Connection, Proxy, zvariant::OwnedValue};

use crate::view::Sees;

/// Tells now, and whenever it changes. Without an answer, it is as usual.
pub async fn watch(tell: impl Fn(Sees)) -> Result<()> {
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
        if STILL.iter().any(|(s, k, _)| *s == space && *k == key) || STRONG.iter().any(|(s, k, _)| *s == space && *k == key) || TEXT == (&*space, &*key) {
            tell(wanted(&portal).await);
        }
    }
    Ok(())
}

type Says = (&'static str, &'static str, fn(&OwnedValue) -> bool);

/// Where each desktop has it, and what it says if nothing is to move.
const STILL: [Says; 3] = [
    ("org.freedesktop.appearance", "reduced-motion", |v| u32::try_from(v).is_ok_and(|n| n == 1)),
    ("org.gnome.desktop.interface", "enable-animations", |v| bool::try_from(v).is_ok_and(|on| !on)),
    ("org.kde.kdeglobals.KDE", "AnimationDurationFactor", |v| {
        <&str>::try_from(v).ok().and_then(|s| s.parse::<f32>().ok()).is_some_and(|f| f == 0.0)
    }),
];

/// And if text has to stand out.
const STRONG: [Says; 2] = [
    ("org.freedesktop.appearance", "contrast", |v| u32::try_from(v).is_ok_and(|n| n == 1)),
    ("org.gnome.desktop.a11y.interface", "high-contrast", |v| bool::try_from(v).is_ok_and(|on| on)),
];

/// How large it is. Others say it only to their own programs.
const TEXT: (&str, &str) = ("org.gnome.desktop.interface", "text-scaling-factor");

async fn wanted(portal: &Proxy<'_>) -> Sees {
    // With X11, windows hear of it as the size of everything already.
    let text = if super::portal::is_needed() { read(portal, TEXT.0, TEXT.1).await.and_then(|v| f64::try_from(&v).ok()) } else { None };
    Sees { moves: !any(portal, &STILL).await, text: text.unwrap_or(1.0) as f32, strong: any(portal, &STRONG).await }
}

async fn any(portal: &Proxy<'_>, of: &[Says]) -> bool {
    for (space, key, says) in of {
        if read(portal, space, key).await.is_some_and(|v| says(&v)) {
            return true;
        }
    }
    false
}

async fn read(portal: &Proxy<'_>, space: &str, key: &str) -> Option<OwnedValue> {
    // The older of the two ways to ask wraps its answer twice, and is there on every desktop.
    let v = portal.call::<_, _, OwnedValue>("Read", &(space, key)).await.ok()?;
    Some(v.downcast_ref::<zbus::zvariant::Value>().ok().and_then(|v| v.try_to_owned().ok()).unwrap_or(v))
}
