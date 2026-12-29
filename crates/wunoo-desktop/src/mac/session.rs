//! Locks this computer, sends it to sleep and turns it off, when another device asks for it, and
//! keeps the screen on while it is needed.

use std::{ffi::{c_int, c_void}, process::Command, ptr::NonNull, time::Duration};

use anyhow::{Context, Result, bail};
use block2::RcBlock;
use objc2::{rc::{Retained, autoreleasepool}, runtime::AnyObject};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceWillSleepNotification};
use objc2_foundation::{NSDictionary, NSNotification, NSNumber, NSString, ns_string};
use tokio::sync::{mpsc::{UnboundedSender, unbounded_channel}, oneshot};
use wunoo_core::say;

use crate::app::{Input, shelves::News};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(what: *const NSString, level: u32, why: *const NSString, id: *mut u32) -> c_int;
    fn IOPMAssertionRelease(id: u32) -> c_int;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> *mut NSDictionary<NSString, AnyObject>;
}

/// The screen stays on for as long as there is one of these.
pub struct Awake(Option<u32>);

impl Awake {
    pub fn begin(why: String) -> Self {
        let mut id = 0;
        // SAFETY: two texts, which it copies, and a place for its number. 255 means on.
        let r = unsafe { IOPMAssertionCreateWithName(ns_string!("PreventUserIdleDisplaySleep"), 255, &*NSString::from_str(&why), &mut id) };
        Self((r == 0).then_some(id))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        if let Some(id) = self.0 {
            // SAFETY: it is ours, and not used after this.
            unsafe { IOPMAssertionRelease(id) };
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct State {
    pub locked: bool,
    pub may_sleep: bool,
    pub may_end: bool,
}

/// Nothing like the bus of Linux is needed here, but whoever asks for it uses it for Bluetooth.
#[derive(Clone)]
pub struct System;

pub async fn system() -> Result<System> {
    bail!("nothing goes by Bluetooth on a Mac yet")
}

fn is_locked() -> bool {
    // SAFETY: it is ours. There is none if nobody is logged in.
    autoreleasepool(|_| unsafe {
        let now = Retained::from_raw(CGSessionCopyCurrentDictionary())?;
        now.objectForKey(ns_string!("CGSSessionScreenIsLocked"))?.downcast::<NSNumber>().ok().map(|n| n.as_bool())
    })
    .unwrap_or(false)
}

/// A second instance for development must not lock the computer it is tried on.
fn is_second() -> bool {
    std::env::var_os("WUNOO_HOME").is_some()
}

/// Tells what can be done here, now and soon after that changes.
pub async fn watch(tx: UnboundedSender<Input>) -> Result<()> {
    if is_second() {
        bail!("this is only a second instance");
    }
    let mut last = None;
    while !tx.is_closed() {
        let now = is_locked();
        if last.replace(now) != Some(now) {
            let _ = tx.send(Input::Session(State { locked: now, may_sleep: true, may_end: true }));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Ok(())
}

/// Tells before this computer goes to sleep, and when it is awake again.
pub async fn sleeps(tx: UnboundedSender<Input>) -> Result<()> {
    let (to, mut said) = unbounded_channel();
    {
        let all = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: names of the Mac.
        for (name, asleep) in unsafe { [(NSWorkspaceWillSleepNotification, true), (NSWorkspaceDidWakeNotification, false)] } {
            let to = to.clone();
            let tell = RcBlock::new(move |_: NonNull<NSNotification>| {
                let _ = to.send(asleep);
            });
            // SAFETY: what it calls may be called by any thread. It listens for as long as Wunoo runs.
            std::mem::forget(unsafe { all.addObserverForName_object_queue_usingBlock(Some(name), None, None, &tell) });
        }
    }
    while let Some(asleep) = said.recv().await {
        if tx.send(Input::Shelves(News::Sleeps(asleep, oneshot::channel().0))).is_err() {
            break;
        }
    }
    Ok(())
}

/// Locks it. A Mac lets nobody in without a password, whoever asks.
pub async fn lock(on: bool) -> Result<()> {
    if is_second() {
        bail!("this is only a second instance");
    }
    if !on {
        bail!(say!("It cannot be unlocked from elsewhere, as a Mac does not allow it"));
    }
    const HERE: &std::ffi::CStr = c"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login";
    // SAFETY: there is no other way, and it may not be there one day. It takes nothing and gives a number.
    let locked = unsafe {
        let login = libc::dlopen(HERE.as_ptr(), libc::RTLD_LAZY);
        let lock = if login.is_null() { std::ptr::null_mut() } else { libc::dlsym(login, c"SACLockScreenImmediate".as_ptr()) };
        !lock.is_null() && std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> c_int>(lock)() == 0
    };
    // This locks it too, for all who have not told the Mac to wait with it.
    if locked { Ok(()) } else { says("/usr/bin/pmset", &["displaysleepnow"]).with_context(|| say!("It does not lock")) }
}

fn says(program: &str, with: &[&str]) -> Result<()> {
    let o = Command::new(program).args(with).output()?;
    if !o.status.success() {
        bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(())
}

pub async fn sleep() -> Result<()> {
    if is_second() {
        bail!("this is only a second instance");
    }
    says("/usr/bin/pmset", &["sleepnow"]).with_context(|| say!("It does not go to sleep"))
}

/// Programs may still ask whether something is to be saved.
pub async fn end() -> Result<()> {
    if is_second() {
        bail!("this is only a second instance");
    }
    let done = tokio::task::spawn_blocking(|| says("/usr/bin/osascript", &["-e", "tell application \"System Events\" to shut down"]));
    done.await?.with_context(|| say!("It does not turn off"))
}
