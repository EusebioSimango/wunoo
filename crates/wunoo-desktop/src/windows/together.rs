//! What this computer plays, for several devices that are all heard at the same moment. It is silent
//! itself meanwhile: neither Windows nor a Mac lets a program hold back what others play.

use std::sync::Arc;

use anyhow::Result;
use wunoo_core::Choir;

use super::sound;

/// It goes on for as long as this is there.
pub struct Together(#[allow(dead_code, reason = "what counts is that it is there")] sound::Said);

impl Together {
    /// `failed` may come from any thread.
    pub fn start(choir: Arc<Choir>, failed: impl Fn(String) + Send + Sync + 'static) -> Result<Self> {
        Ok(Self(sound::say(choir, failed)))
    }

    /// This computer is heard itself, with the others.
    pub fn joins(&self) -> bool {
        false
    }
}
