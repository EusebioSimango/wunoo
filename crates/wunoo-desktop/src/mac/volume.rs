//! How loud this computer is, and its microphone.

use std::{ffi::c_void, fs, path::PathBuf};

use anyhow::{Result, bail};
use wunoo_core::say;

/// What is asked of a device: what, in which direction, and of which channel.
#[repr(C)]
pub(super) struct About(u32, u32, u32);

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyData(of: u32, what: *const About, more: u32, with: *const c_void, size: *mut u32, to: *mut c_void) -> i32;
    fn AudioObjectSetPropertyData(of: u32, what: *const About, more: u32, with: *const c_void, size: u32, from: *const c_void) -> i32;
}

pub(super) const fn four(name: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*name)
}

/// The one that knows all others.
pub(super) const SYSTEM: u32 = 1;
pub(super) const ALL: u32 = four(b"glob");
const OUT: u32 = four(b"outp");
const IN: u32 = four(b"inpt");
/// Of all channels together, as the keys for it have it.
const LOUD: u32 = four(b"vmvc");
const MUTE: u32 = four(b"mute");

pub(super) fn ask_for<T: Default + Copy>(of: u32, what: u32, way: u32) -> Result<T> {
    ask_with(of, what, way, &[])
}

/// The same about something, such as a program.
pub(super) fn ask_with<T: Default + Copy>(of: u32, what: u32, way: u32, about: &[i32]) -> Result<T> {
    let (mut v, mut size) = (T::default(), size_of::<T>() as u32);
    // SAFETY: writes no more than there is room for, and only numbers are asked for.
    let e = unsafe { AudioObjectGetPropertyData(of, &About(what, way, 0), size_of_val(about) as u32, about.as_ptr().cast(), &mut size, (&raw mut v).cast()) };
    if e != 0 || size as usize != size_of::<T>() {
        bail!("the Mac does not say it: {e}");
    }
    Ok(v)
}

pub(super) fn tell<T: Copy>(of: u32, what: u32, way: u32, v: T) -> Result<()> {
    // SAFETY: reads that number.
    let e = unsafe { AudioObjectSetPropertyData(of, &About(what, way, 0), 0, std::ptr::null(), size_of::<T>() as u32, (&raw const v).cast()) };
    if e != 0 {
        bail!("the Mac does not take it: {e}");
    }
    Ok(())
}

/// The one that is used for this direction.
pub(super) fn usual(way: u32) -> Result<u32> {
    match ask_for(SYSTEM, if way == IN { four(b"dIn ") } else { four(b"dOut") }, ALL)? {
        0 => bail!("there is none"),
        d => Ok(d),
    }
}

/// How long a loudspeaker takes by itself, in microseconds: headphones without a cable need a while.
pub(super) fn takes(loudspeaker: u32) -> u32 {
    let samples: u32 = [b"ltnc", b"saft"].iter().filter_map(|w| ask_for::<u32>(loudspeaker, four(w), OUT).ok()).sum();
    let hz = ask_for::<f64>(loudspeaker, four(b"nsrt"), ALL).unwrap_or(48_000.0).max(8000.0);
    (f64::from(samples) / hz * 1e6).min(2e6) as u32
}

/// The Mac answers from another program, which can take a moment.
async fn ask<T: Send + 'static>(what: impl FnOnce() -> Result<T> + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(what).await.ok()?.inspect_err(|e| tracing::debug!("the sound of the Mac: {e:#}")).ok()
}

/// Of 100. None without sound, and with a loudspeaker that has its own knob.
pub async fn get() -> Option<u8> {
    ask(|| ask_for::<f32>(usual(OUT)?, LOUD, OUT)).await.map(|v| (v * 100.0).round() as u8)
}

pub async fn set(percent: u8) {
    ask(move || {
        let d = usual(OUT)?;
        tell(d, LOUD, OUT, f32::from(percent.min(100)) / 100.0)?;
        // Whoever turns it up wants to hear something. Not every loudspeaker can be silenced.
        if percent > 0 {
            let _ = tell(d, MUTE, OUT, 0u32);
        }
        Ok(())
    })
    .await;
}

/// Why nobody would hear somebody who speaks here.
pub async fn microphone_problem() -> Option<String> {
    match ask(|| { let d = usual(IN)?; Ok(ask_for::<f32>(d, LOUD, IN).unwrap_or(1.0)) }).await {
        None => Some(say!("This computer has no microphone, so callers would not hear you")),
        Some(v) if v <= 0.0 => Some(say!("The microphone of this computer is at 0%, so callers would not hear you")),
        Some(_) => None,
    }
}

pub async fn microphone_on() -> bool {
    ask(|| ask_for::<u32>(usual(IN)?, MUTE, IN)).await.unwrap_or(0) == 0
}

pub async fn mute_microphone(on: bool) -> bool {
    ask(move || tell(usual(IN)?, MUTE, IN, u32::from(on))).await.is_some()
}

/// Programs cannot be given the microphone of another device on a Mac yet.
pub async fn use_microphone(_: &str) -> bool {
    false
}

pub async fn usual_microphone() {}

pub fn usual_loudspeaker() {}

/// A loudspeaker that Wunoo has silenced.
pub struct Silenced(u32);

/// Says that there is one, should Wunoo not get to undo it.
fn mark() -> PathBuf {
    crate::settings::data_dir().join("silenced")
}

/// Nothing is heard from this computer any more, but others still can hear what it plays. `None` if
/// it was silent already.
pub fn silence() -> Option<Silenced> {
    let silence = || -> Result<Option<Silenced>> {
        let d = usual(OUT)?;
        if ask_for::<u32>(d, MUTE, OUT)? != 0 {
            return Ok(None);
        }
        let _ = fs::write(mark(), "");
        tell(d, MUTE, OUT, 1u32)?;
        Ok(Some(Silenced(d)))
    };
    silence().inspect_err(|e| tracing::debug!("this computer does not fall silent: {e:#}")).ok()?
}

impl Silenced {
    pub fn undo(self) {
        let _ = tell(self.0, MUTE, OUT, 0u32);
        let _ = fs::remove_file(mark());
    }
}

/// If it ended without that last time. A Mac numbers its devices anew each time, so it is the one that
/// is used now.
pub fn undo_silence() {
    if fs::remove_file(mark()).is_ok()
        && let Ok(d) = usual(OUT)
    {
        let _ = tell(d, MUTE, OUT, 0u32);
    }
}
