//! Locks this computer, sends it to sleep and turns it off, when another device asks for it, and
//! keeps the screen on while it is needed.

use std::{sync::OnceLock, thread};

use anyhow::{Context, Result, bail};
use tokio::sync::{mpsc::UnboundedSender, oneshot, watch};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, LUID},
    Security::{AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES},
    System::{
        Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, IsPwrSuspendAllowed, SetSuspendState, SetThreadExecutionState},
        RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification},
        Shutdown::LockWorkStation,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
    UI::WindowsAndMessaging::{PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK},
};
use wunoo_core::say;

use super::post;
use crate::app::{Input, shelves::News};

/// The screen stays on for as long as there is one of these.
pub struct Awake(#[allow(dead_code, reason = "what counts is that it is there")] oneshot::Sender<()>);

impl Awake {
    pub fn begin(_why: String) -> Self {
        let (end, over) = oneshot::channel();
        // It holds for as long as the thread that has said so.
        thread::spawn(move || {
            // SAFETY: only says something about this thread.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED) };
            let _ = over.blocking_recv();
            // SAFETY: as above.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        });
        Self(end)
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
    bail!("nothing goes by Bluetooth on Windows yet")
}

#[derive(Clone, Copy, Default)]
struct Now {
    locked: bool,
    asleep: bool,
}

/// What Windows tells.
fn told() -> Result<watch::Receiver<Now>> {
    static NOW: OnceLock<watch::Sender<Now>> = OnceLock::new();
    if let Some(n) = NOW.get() {
        return Ok(n.subscribe());
    }
    let tx = watch::Sender::new(Now::default());
    let t = tx.clone();
    post::open("session", move |at| {
        // SAFETY: a window of this thread.
        unsafe { WTSRegisterSessionNotification(at, NOTIFY_FOR_THIS_SESSION)? };
        Ok(Box::new(move |_, what, wp, _| {
            match (what, wp.0 as u32) {
                (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => t.send_modify(|n| n.locked = true),
                (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => t.send_modify(|n| n.locked = false),
                (WM_POWERBROADCAST, PBT_APMSUSPEND) => t.send_modify(|n| n.asleep = true),
                (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC) => t.send_modify(|n| n.asleep = false),
                _ => {}
            }
            None
        }))
    })?;
    Ok(NOW.get_or_init(|| tx).subscribe())
}

/// A second instance for development must not lock the computer it is tried on.
fn is_second() -> bool {
    std::env::var_os("WUNOO_HOME").is_some()
}

/// Tells what can be done here, now and whenever that changes.
pub async fn watch(tx: UnboundedSender<Input>) -> Result<()> {
    if is_second() {
        bail!("this is only a second instance");
    }
    let mut now = told()?;
    // SAFETY: only asks.
    let may_sleep = unsafe { IsPwrSuspendAllowed() };
    loop {
        let locked = now.borrow_and_update().locked;
        if tx.send(Input::Session(State { locked, may_sleep, may_end: true })).is_err() {
            return Ok(());
        }
        now.changed().await?;
    }
}

/// Tells before this computer goes to sleep, and when it is awake again.
pub async fn sleeps(tx: UnboundedSender<Input>) -> Result<()> {
    let mut now = told()?;
    let mut last = false;
    loop {
        now.changed().await?;
        let asleep = now.borrow_and_update().asleep;
        if asleep != last {
            last = asleep;
            if tx.send(Input::Shelves(News::Sleeps(asleep, oneshot::channel().0))).is_err() {
                return Ok(());
            }
        }
    }
}

/// Locks it. Windows lets nobody in without a password, whoever asks.
pub async fn lock(on: bool) -> Result<()> {
    if is_second() {
        bail!("this is only a second instance");
    }
    if !on {
        bail!(say!("It cannot be unlocked from elsewhere, as Windows does not allow it"));
    }
    // SAFETY: may be called at any time.
    unsafe { LockWorkStation() }.with_context(|| say!("It does not lock"))
}

/// Windows wants a program to say that it is about to do this.
fn may_shut_down() -> Result<()> {
    // SAFETY: all that is written has its place, and the token is closed.
    unsafe {
        let (mut token, mut id) = (HANDLE::default(), LUID::default());
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token)?;
        let r = LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut id).and_then(|()| {
            let p = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: id, Attributes: SE_PRIVILEGE_ENABLED }] };
            AdjustTokenPrivileges(token, false, Some(&p), 0, None, None)
        });
        let _ = CloseHandle(token);
        Ok(r?)
    }
}

pub async fn sleep() -> Result<()> {
    if is_second() {
        bail!("this is only a second instance");
    }
    // It comes back only when the computer is awake again.
    thread::spawn(|| {
        let r = may_shut_down();
        // SAFETY: may be called at any time.
        if r.is_err() || !unsafe { SetSuspendState(false, false, false) } {
            tracing::warn!("this computer does not go to sleep: {:?}, {}", r, windows::core::Error::from_thread());
        }
    });
    Ok(())
}

/// Windows says that it is about to end, and gives programs a minute.
pub async fn end() -> Result<()> {
    if is_second() {
        bail!("this is only a second instance");
    }
    let done = super::programs::silent("shutdown.exe").args(["/s", "/t", "60"]).status().with_context(|| say!("It does not turn off"))?;
    if !done.success() {
        bail!(say!("It does not turn off"));
    }
    Ok(())
}
