//! Whether somebody wants things to move. Some people get sick of it, or have a slow machine.

use std::{ffi::c_void, time::Duration};

use anyhow::Result;
use windows::{
    Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW},
    core::BOOL,
};

fn wanted() -> bool {
    let mut on = BOOL(1);
    // SAFETY: writes one such number.
    let r = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut on).cast::<c_void>()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    r.is_err() || on.as_bool()
}

/// Tells now, and soon after it changes.
pub async fn watch(tell: impl Fn(bool)) -> Result<()> {
    let mut last = None;
    loop {
        let now = wanted();
        if last.replace(now) != Some(now) {
            tell(now);
        }
        tokio::time::sleep(Duration::from_secs(20)).await;
    }
}
