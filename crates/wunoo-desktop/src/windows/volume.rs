//! How loud this computer is, and its microphone.

use std::{fs, path::PathBuf, ptr};

use anyhow::Result;
use windows::Win32::{
    Media::Audio::{EDataFlow, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole, eRender},
    System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
};
use wunoo_core::say;

/// Of the one that Windows uses.
fn of(which: EDataFlow) -> Result<IAudioEndpointVolume> {
    // SAFETY: as Windows wants it. All threads may use these.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        Ok(all.GetDefaultAudioEndpoint(which, eConsole)?.Activate(CLSCTX_ALL, None)?)
    }
}

/// Windows answers from another program, which can take a moment.
async fn ask<T: Send + 'static>(what: impl FnOnce() -> Result<T> + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(what).await.ok()?.inspect_err(|e| tracing::debug!("the sound of Windows: {e:#}")).ok()
}

/// Of 100. None without sound.
pub async fn get() -> Option<u8> {
    // SAFETY: only asks.
    ask(|| Ok(unsafe { of(eRender)?.GetMasterVolumeLevelScalar() }?)).await.map(|v| (v * 100.0).round() as u8)
}

pub async fn set(percent: u8) {
    ask(move || {
        let v = of(eRender)?;
        // SAFETY: a number from 0 to 1.
        unsafe {
            v.SetMasterVolumeLevelScalar(f32::from(percent.min(100)) / 100.0, ptr::null())?;
            // Whoever turns it up wants to hear something.
            if percent > 0 {
                v.SetMute(false, ptr::null())?;
            }
        }
        Ok(())
    })
    .await;
}

/// Why nobody would hear somebody who speaks here.
pub async fn microphone_problem() -> Option<String> {
    // SAFETY: only asks.
    match ask(|| Ok(unsafe { of(eCapture)?.GetMasterVolumeLevelScalar() }?)).await {
        None => Some(say!("This computer has no microphone, so callers would not hear you")),
        Some(0.0) => Some(say!("The microphone of this computer is at 0%, so callers would not hear you")),
        Some(_) => None,
    }
}

pub async fn microphone_on() -> bool {
    // SAFETY: only asks.
    !ask(|| Ok(unsafe { of(eCapture)?.GetMute() }?.as_bool())).await.unwrap_or(false)
}

pub async fn mute_microphone(on: bool) -> bool {
    // SAFETY: says only that.
    ask(move || Ok(unsafe { of(eCapture)?.SetMute(on, ptr::null()) }?)).await.is_some()
}

/// Programs cannot be given the microphone of another device on Windows yet.
pub async fn use_microphone(_: &str) -> bool {
    false
}

pub async fn usual_microphone() {}

/// All programs are as loud as they were, should Wunoo not have got to see to that.
pub fn usual_loudspeaker() {
    super::low::give_back();
}

/// A loudspeaker that Wunoo has silenced.
pub struct Silenced(IAudioEndpointVolume);
// SAFETY: all threads may use it.
unsafe impl Send for Silenced {}

/// Remembers which one it is, should Wunoo not get to undo it.
fn mark() -> PathBuf {
    crate::settings::data_dir().join("silenced")
}

/// Nothing is heard from this computer any more, but others still can hear what it plays. `None` if
/// it was silent already.
pub fn silence() -> Option<Silenced> {
    let silence = || -> Result<Option<Silenced>> {
        // SAFETY: as Windows wants it. The name is ours, and given back.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let v: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            if v.GetMute()?.as_bool() {
                return Ok(None);
            }
            let id = device.GetId()?;
            let _ = fs::write(mark(), id.to_string().unwrap_or_default());
            CoTaskMemFree(Some(id.0.cast_const().cast()));
            v.SetMute(true, ptr::null())?;
            Ok(Some(Silenced(v)))
        }
    };
    silence().inspect_err(|e| tracing::debug!("this computer does not fall silent: {e:#}")).ok()?
}

impl Silenced {
    pub fn undo(self) {
        // SAFETY: says only that.
        let _ = unsafe { self.0.SetMute(false, ptr::null()) };
        let _ = fs::remove_file(mark());
    }
}

/// If it ended without that last time.
pub fn undo_silence() {
    let Ok(id) = fs::read_to_string(mark()) else { return };
    let _ = fs::remove_file(mark());
    // SAFETY: as Windows wants it. It may be gone by now.
    let _ = unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .and_then(|all| all.GetDevice(&super::wide(&id)))
            .and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None))
            .and_then(|v| v.SetMute(false, ptr::null()))
    };
}
