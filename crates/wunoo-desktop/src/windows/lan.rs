//! Tells when the network of this computer has changed.

use std::{io, time::Duration};

use windows::Win32::NetworkManagement::IpHelper::NotifyAddrChange;

/// Ends when `tell` says so.
pub fn watch(tell: impl Fn() -> bool) -> io::Result<()> {
    loop {
        // SAFETY: without a place for an answer it waits until an address has changed.
        let e = unsafe { NotifyAddrChange(std::ptr::null_mut(), std::ptr::null()) };
        if e != 0 {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        // Several come at once.
        std::thread::sleep(Duration::from_millis(500));
        if !tell() {
            return Ok(());
        }
    }
}
