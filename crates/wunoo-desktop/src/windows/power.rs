//! The battery of this computer.

use std::time::Duration;

use anyhow::Result;
use tokio::sync::mpsc::UnboundedSender;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

use crate::app::Input;

/// How full it is, and whether it is plugged in.
fn now() -> Option<(u8, bool)> {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: writes into a place of its kind.
    unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
    /// There is none, or nobody knows.
    const NONE: u8 = 128;
    (s.BatteryFlag & NONE == 0 && s.BatteryLifePercent <= 100).then_some((s.BatteryLifePercent, s.ACLineStatus == 1))
}

pub fn has_battery() -> bool {
    now().is_some()
}

/// Tells how full it is and whether it is plugged in, now and soon after that changes.
pub async fn watch(tx: UnboundedSender<Input>) -> Result<()> {
    let mut last = None;
    while !tx.is_closed() {
        let new = now();
        if let Some(n) = new.filter(|_| new != last) {
            let _ = tx.send(Input::Battery(n));
        }
        last = new;
        tokio::time::sleep(Duration::from_secs(20)).await;
    }
    Ok(())
}
