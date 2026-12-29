//! Whether somebody wants things to move. Some people get sick of it.

use std::time::Duration;

use anyhow::Result;
use objc2_app_kit::NSWorkspace;

/// Tells now, and soon after it changes.
pub async fn watch(tell: impl Fn(bool)) -> Result<()> {
    let mut last = None;
    loop {
        let now = !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        if last.replace(now) != Some(now) {
            tell(now);
        }
        tokio::time::sleep(Duration::from_secs(20)).await;
    }
}
