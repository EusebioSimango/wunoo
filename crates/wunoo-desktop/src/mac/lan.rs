//! Tells when the network of this computer has changed.

use std::{io::{self, Read}, os::fd::FromRawFd, time::Duration};

/// Ends when `tell` says so.
pub fn watch(tell: impl Fn() -> bool) -> io::Result<()> {
    // SAFETY: a new one, which belongs to the file after this.
    let mut news = unsafe {
        let s = libc::socket(libc::PF_ROUTE, libc::SOCK_RAW, 0);
        if s < 0 {
            return Err(io::Error::last_os_error());
        }
        std::fs::File::from_raw_fd(s)
    };
    let mut b = [0; 2048];
    loop {
        let n = news.read(&mut b)?;
        // Its length, its version, and then what it is about.
        let about = b.get(3).copied().filter(|_| n > 3).map(i32::from);
        if ![Some(libc::RTM_NEWADDR), Some(libc::RTM_DELADDR), Some(libc::RTM_IFINFO)].contains(&about) {
            continue;
        }
        // Several come at once.
        std::thread::sleep(Duration::from_millis(500));
        if !tell() {
            return Ok(());
        }
    }
}
