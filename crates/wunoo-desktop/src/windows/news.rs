//! What comes in on this computer, for the other devices. Windows shows the messages of other
//! programs only to apps from the store, so nothing is told yet.

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use anyhow::Result;
use tokio::sync::mpsc::UnboundedSender;
use windows::Win32::{
    System::SystemInformation::GetTickCount,
    UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
};
use wunoo_core::Notification;

use crate::app::Input;

#[allow(dead_code, reason = "nobody tells it here yet")]
pub enum News {
    Posted(Notification),
    /// The one with this key.
    Gone(String),
    /// Somebody is here again, and sees all of it here.
    Back,
}

pub async fn listen(_: UnboundedSender<Input>, _: Arc<AtomicBool>) -> Result<()> {
    std::future::pending().await
}

pub async fn close(_: String) -> Result<()> {
    Ok(())
}

/// Who knows when anything was last touched. On Windows, everybody.
pub struct Desk;

pub async fn desk() -> Option<Desk> {
    Some(Desk)
}

/// Since nobody has touched anything here.
pub async fn untouched(_: &Desk) -> Option<Duration> {
    let mut l = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: writes into a place of its kind.
    unsafe {
        GetLastInputInfo(&mut l).as_bool().then(|| Duration::from_millis(GetTickCount().wrapping_sub(l.dwTime).into()))
    }
}
