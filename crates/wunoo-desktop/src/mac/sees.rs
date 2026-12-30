//! How somebody sees best, as this Mac was told: whether things move, as some people get sick of it, and
//! whether text has to stand out more. How large it is, a Mac only says to its own programs.

use std::time::Duration;

use anyhow::Result;
use objc2_app_kit::NSWorkspace;

use crate::view::Sees;

/// Tells now, and soon after it changes.
pub async fn watch(tell: impl Fn(Sees)) -> Result<()> {
    let mut last = None;
    loop {
        let now = {
            let of = NSWorkspace::sharedWorkspace();
            Sees { moves: !of.accessibilityDisplayShouldReduceMotion(), text: 1.0, strong: of.accessibilityDisplayShouldIncreaseContrast() }
        };
        if last.replace(now) != Some(now) {
            tell(now);
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
