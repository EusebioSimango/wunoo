//! The battery of this computer, as UPower tells it.

use anyhow::{Context, Result};
use futures_util::StreamExt;
use tokio::sync::mpsc::UnboundedSender;
use zbus::{Connection, proxy};

use crate::app::Input;

/// All its batteries as one.
#[proxy(
    interface = "org.freedesktop.UPower.Device",
    default_service = "org.freedesktop.UPower",
    default_path = "/org/freedesktop/UPower/devices/DisplayDevice"
)]
trait Battery {
    #[zbus(property)]
    fn is_present(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn percentage(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
}

/// It charges, it is full, or it is plugged in and waits.
const PLUGGED: [u32; 3] = [1, 4, 5];

/// Tells how full it is and whether it is plugged in, now and whenever that changes.
pub async fn watch(tx: UnboundedSender<Input>) -> Result<()> {
    let bus = Connection::system().await?;
    let b = BatteryProxy::new(&bus).await?;
    let (mut there, mut full, mut state) =
        (b.receive_is_present_changed().await, b.receive_percentage_changed().await, b.receive_state_changed().await);
    let mut last = None;
    loop {
        if b.is_present().await? {
            let now = (b.percentage().await?.round().clamp(0.0, 100.0) as u8, PLUGGED.contains(&b.state().await?));
            if last != Some(now) && tx.send(Input::Battery(now)).is_err() {
                return Ok(());
            }
            last = Some(now);
        }
        let more = tokio::select! {
            m = there.next() => m.map(drop),
            m = full.next() => m.map(drop),
            m = state.next() => m.map(drop),
        };
        more.context("UPower is gone")?;
    }
}

pub fn has_battery() -> bool {
    std::fs::read_dir("/sys/class/power_supply")
        .is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("BAT")))
}
