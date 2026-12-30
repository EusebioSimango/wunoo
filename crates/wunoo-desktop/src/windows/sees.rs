//! How somebody sees best, as Windows was told: whether things move, as some people get sick of it, how
//! large text is, and whether it has to stand out more.

use std::{ffi::c_void, time::Duration};

use anyhow::Result;
use windows::{
    Win32::{
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW},
        },
    },
    core::{BOOL, w},
};

use crate::view::Sees;

fn ask<T>(what: SYSTEM_PARAMETERS_INFO_ACTION, size: u32, of: &mut T) -> bool {
    // SAFETY: writes one of those, which is what belongs to the question.
    unsafe { SystemParametersInfoW(what, size, Some(std::ptr::from_mut(of).cast::<c_void>()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.is_ok()
}

fn wanted() -> Sees {
    let mut on = BOOL(1);
    let moves = !ask(SPI_GETCLIENTAREAANIMATION, 0, &mut on) || on.as_bool();
    let size = size_of::<HIGHCONTRASTW>() as u32;
    let mut high = HIGHCONTRASTW { cbSize: size, ..Default::default() };
    let strong = ask(SPI_GETHIGHCONTRAST, size, &mut high) && high.dwFlags.contains(HCF_HIGHCONTRASTON);
    // In percent, and only there once somebody has changed it.
    let (mut text, mut n) = (100u32, 4u32);
    // SAFETY: writes one such number.
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Accessibility"), w!("TextScaleFactor"), RRF_RT_REG_DWORD, None, Some((&raw mut text).cast()), Some(&mut n))
    };
    Sees { moves, text: if r.is_ok() { text as f32 / 100.0 } else { 1.0 }, strong }
}

/// Tells now, and soon after it changes.
pub async fn watch(tell: impl Fn(Sees)) -> Result<()> {
    let mut last = None;
    loop {
        let now = wanted();
        if last.replace(now) != Some(now) {
            tell(now);
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
