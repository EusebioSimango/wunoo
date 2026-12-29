//! How loud this computer is, and its microphone.

use anyhow::Result;
use windows::Win32::{
    Media::Audio::{EDataFlow, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole, eRender},
    System::Com::{CLSCTX_ALL, CoCreateInstance},
};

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
            v.SetMasterVolumeLevelScalar(f32::from(percent.min(100)) / 100.0, std::ptr::null())?;
            // Whoever turns it up wants to hear something.
            if percent > 0 {
                v.SetMute(false, std::ptr::null())?;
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
        None => Some("This computer has no microphone, so callers would not hear you".into()),
        Some(0.0) => Some("The microphone of this computer is at 0%, so callers would not hear you".into()),
        Some(_) => None,
    }
}

pub async fn microphone_on() -> bool {
    // SAFETY: only asks.
    !ask(|| Ok(unsafe { of(eCapture)?.GetMute() }?.as_bool())).await.unwrap_or(false)
}

pub async fn mute_microphone(on: bool) -> bool {
    // SAFETY: says only that.
    ask(move || Ok(unsafe { of(eCapture)?.SetMute(on, std::ptr::null()) }?)).await.is_some()
}

/// Programs cannot be given the microphone of another device on Windows yet.
pub async fn use_microphone(_: &str) -> bool {
    false
}

pub async fn usual_microphone() {}

pub fn undo_silence() {}
