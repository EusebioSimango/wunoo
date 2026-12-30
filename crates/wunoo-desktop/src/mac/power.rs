//! The battery of this computer.

use std::{ffi::c_void, time::Duration};

use anyhow::Result;
use objc2::{rc::{Retained, autoreleasepool}, runtime::AnyObject};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, ns_string};
use tokio::sync::mpsc::UnboundedSender;

use crate::app::Input;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> *mut c_void;
    fn IOPSCopyPowerSourcesList(all: *mut c_void) -> *mut NSArray<AnyObject>;
    fn IOPSGetPowerSourceDescription(all: *mut c_void, one: *const AnyObject) -> *mut NSDictionary<NSString, AnyObject>;
}

/// How full it is, and whether it is plugged in.
fn now() -> Option<(u8, bool)> {
    // SAFETY: the first two are ours, and given back. What is in them is only used until then.
    autoreleasepool(|_| unsafe {
        let all = Retained::from_raw(IOPSCopyPowerSourcesInfo().cast::<AnyObject>())?;
        let at = Retained::as_ptr(&all).cast_mut().cast::<c_void>();
        let list = Retained::from_raw(IOPSCopyPowerSourcesList(at))?;
        list.iter().find_map(|one| {
            let about = Retained::retain(IOPSGetPowerSourceDescription(at, &*one))?;
            let text = |k: &NSString| about.objectForKey(k)?.downcast::<NSString>().ok().map(|t| t.to_string());
            let number = |k: &NSString| about.objectForKey(k)?.downcast::<NSNumber>().ok().map(|n| n.as_i64());
            // A mouse has one, too.
            if text(ns_string!("Type"))? != "InternalBattery" {
                return None;
            }
            let (has, most) = (number(ns_string!("Current Capacity"))?, number(ns_string!("Max Capacity"))?);
            let plugged = text(ns_string!("Power Source State")).is_some_and(|s| s == "AC Power");
            (most > 0).then(|| ((has * 100 / most).clamp(0, 100) as u8, plugged))
        })
    })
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
