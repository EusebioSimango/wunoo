//! What comes in on this computer, for the other devices. A Mac shows the messages of other programs
//! to nobody, so nothing is told.

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use anyhow::Result;
use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
use tokio::sync::mpsc::UnboundedSender;
use wunoo_core::Notification;

use crate::app::Input;

#[allow(dead_code, reason = "nobody tells it here")]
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

/// Who knows when anything was last touched. Here, everybody.
pub struct Desk;

pub async fn desk() -> Option<Desk> {
    Some(Desk)
}

/// Since nobody has touched anything here.
pub async fn untouched(_: &Desk) -> Option<Duration> {
    /// Whatever it was.
    const ANY: CGEventType = CGEventType(!0);
    let s = CGEventSource::seconds_since_last_event_type(CGEventSourceStateID::CombinedSessionState, ANY);
    Duration::try_from_secs_f64(s).ok()
}
