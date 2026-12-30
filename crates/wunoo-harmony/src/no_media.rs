//! In place of `media.rs` where there is no HarmonyOS, so that all the rest can be tried anywhere. The one
//! surface it knows is 7.

use std::sync::{Arc, atomic::{AtomicUsize, Ordering::Relaxed}};

use anyhow::{Result, ensure};
use wunoo_core::Ear;

/// How many decoders there are.
pub static OPEN: AtomicUsize = AtomicUsize::new(0);

pub fn knows_hevc() -> bool {
    true
}

pub struct Decoder(());

impl Decoder {
    pub fn open(surface: u64, _: (u16, u16, bool)) -> Result<Self> {
        ensure!(surface == 7, "there is no such surface");
        OPEN.fetch_add(1, Relaxed);
        Ok(Self(()))
    }

    /// Like one that breaks when it is shown the word "bad".
    pub fn put(&self, data: &[u8], _key: bool, _last: bool) -> bool {
        data != b"bad"
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Relaxed);
    }
}

pub struct Speaker(#[expect(dead_code)] Arc<Ear>);

impl Speaker {
    pub fn open(ear: Arc<Ear>) -> Result<Self> {
        Ok(Self(ear))
    }
}
