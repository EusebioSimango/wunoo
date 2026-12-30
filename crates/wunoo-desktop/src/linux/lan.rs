//! Tells when this computer gets or loses an address. What went through one that is gone will not
//! answer any more, and nobody has to wait until that is noticed.

use std::{
    collections::BTreeSet,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::Duration,
};

use wunoo_core::net;

/// Blocks until `tell` says that it is enough.
pub fn watch(tell: impl Fn() -> bool) -> io::Result<()> {
    let news = listen()?;
    // In which order does not matter here.
    let all = || net::local_addrs().into_iter().collect::<BTreeSet<_>>();
    let mut before = all();
    loop {
        wait(&news)?;
        let now = all();
        if now != before {
            before = now;
            if !tell() {
                return Ok(());
            }
        }
    }
}

fn listen() -> io::Result<OwnedFd> {
    // SAFETY: plain system calls, on a descriptor owned here and with a pointer to a local, for
    // which zeroes are fine.
    unsafe {
        let fd = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_ROUTE);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = OwnedFd::from_raw_fd(fd);
        let mut me: libc::sockaddr_nl = std::mem::zeroed();
        me.nl_family = libc::AF_NETLINK as _;
        me.nl_groups = (libc::RTMGRP_IPV4_IFADDR | libc::RTMGRP_IPV6_IFADDR) as _;
        if libc::bind(fd.as_raw_fd(), (&raw const me).cast(), size_of_val(&me) as _) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }
}

/// Until there is something new, and nothing more follows at once.
fn wait(news: &OwnedFd) -> io::Result<()> {
    let mut b = [0u8; 8192];
    let mut read = |how| {
        // SAFETY: as above.
        let n = unsafe { libc::recv(news.as_raw_fd(), b.as_mut_ptr().cast(), b.len(), how) };
        if n < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    };
    match read(0) {
        // More happened than there was room for, which is news as well.
        Err(e) if e.raw_os_error() != Some(libc::ENOBUFS) && e.kind() != io::ErrorKind::Interrupted => return Err(e),
        _ => {}
    }
    loop {
        std::thread::sleep(Duration::from_millis(300));
        if read(libc::MSG_DONTWAIT).is_err() {
            return Ok(());
        }
        while read(libc::MSG_DONTWAIT).is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn can_listen() {
        let news = listen().unwrap();
        let mut b = [0u8; 16];
        // SAFETY: as above.
        let n = unsafe { libc::recv(news.as_raw_fd(), b.as_mut_ptr().cast(), b.len(), libc::MSG_DONTWAIT) };
        assert!(n >= 0 || io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock);
    }
}
