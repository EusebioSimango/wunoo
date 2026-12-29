//! Devices that the phone sees as plugged in: a keyboard and a mouse.
//!
//! What Microsoft describes only has a keyboard, which takes its keys from an app of the store.
//! Behind it there is a part that says anything on behalf of any device. It is not described, but
//! it is the same from Windows 10 (1903) to 11 (26H1). If it is not there, the phone is only seen
//! and heard.

use std::{ffi::c_void, mem::transmute_copy, ptr::null_mut};

use anyhow::{Context, Result, ensure};
use windows::{
    Media::Miracast::MiracastReceiverInputDevices,
    core::{GUID, HRESULT, IUnknown, Interface},
};

use super::hands;

/// The devices that Microsoft does not describe.
const DEVICES: GUID = GUID::from_u128(0x29a361ff_3744_562b_9e0e_e676dbb19eb2);
/// How a device is made to say something.
const SPEAKS: GUID = GUID::from_u128(0xf58dd458_494c_5455_ab14_94becbdb76b8);

/// The places of the functions, after the six that all such things have.
const MOUSE: usize = 6;
const SET_ON: usize = 7;
const SET_SPEAKS: usize = 11;
const IS_WANTED: usize = 12;
const SAY: usize = 13;

/// A thing of Windows that can only be used by the places of its functions. It must not be asked for
/// another side of itself, as that has other functions at these places.
struct Thing(IUnknown);

// SAFETY: Windows says of these things that each thread may use them, and guards them itself.
unsafe impl Send for Thing {}

impl Thing {
    fn of(what: &IUnknown, id: &GUID) -> Result<Self> {
        let mut p = null_mut();
        // SAFETY: asks for something by its number, and gets it or an error.
        unsafe {
            what.query(id, &mut p).ok()?;
            Ok(Self(IUnknown::from_raw(p)))
        }
    }

    /// The function at this place.
    fn at(&self, n: usize) -> *const c_void {
        // SAFETY: these things begin with the list of their functions, which are more than that.
        unsafe { *(*(self.0.as_raw() as *const *const *const c_void)).add(n) }
    }

    fn get(&self, n: usize) -> Result<Self> {
        let mut p = null_mut();
        // SAFETY: the function at this place gives a thing, or an error.
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT = transmute_copy(&self.at(n));
            f(self.0.as_raw(), &mut p).ok()?;
            ensure!(!p.is_null(), "nothing is there");
            Ok(Self(IUnknown::from_raw(p)))
        }
    }

    fn is(&self, n: usize) -> windows::core::Result<bool> {
        let mut is = 0u8;
        // SAFETY: the function at this place tells whether something is so.
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *mut u8) -> HRESULT = transmute_copy(&self.at(n));
            f(self.0.as_raw(), &mut is).ok()?;
        }
        Ok(is != 0)
    }

    fn set(&self, n: usize, to: bool) -> windows::core::Result<()> {
        // SAFETY: the function at this place takes whether something shall be so.
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, u8) -> HRESULT = transmute_copy(&self.at(n));
            f(self.0.as_raw(), to.into()).ok()
        }
    }
}

/// One of them.
pub struct Device(Thing);

impl Device {
    /// `has`: whether it is on, if that can be set.
    fn new(has: Option<&Thing>, device: &IUnknown) -> Result<Self> {
        if let Some(h) = has {
            h.set(SET_ON, true)?;
        }
        let speaks = Thing::of(device, &SPEAKS)?;
        speaks.set(SET_SPEAKS, true)?;
        Ok(Self(speaks))
    }

    /// Whether the phone has asked for it.
    fn is_wanted(&self) -> bool {
        self.0.is(IS_WANTED).unwrap_or(false)
    }

    /// How it is, once, before all that it does.
    fn describe(&self, how: &[u8]) -> windows::core::Result<()> {
        self.speak(1, how)
    }

    pub fn say(&self, what: &[u8]) -> windows::core::Result<()> {
        self.speak(0, what)
    }

    fn speak(&self, kind: i32, what: &[u8]) -> windows::core::Result<()> {
        // SAFETY: the function at this place takes how many there are and where, and copies them.
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, i32, u32, *const u8) -> HRESULT = transmute_copy(&self.0.at(SAY));
            f(self.0.0.as_raw(), kind, what.len() as u32, what.as_ptr()).ok()
        }
    }
}

pub struct Plugged {
    pub keyboard: Device,
    pub mouse: Device,
}

impl Plugged {
    /// As early as it can be, so that the phone hears of both when it asks what is here.
    pub fn new(to: &MiracastReceiverInputDevices) -> Result<Self> {
        let k = to.Keyboard()?;
        k.SetTransmitInput(true)?;
        let mouse = Thing::of(&to.cast()?, &DEVICES).context("no place for a mouse")?.get(MOUSE)?;
        let same = mouse.0.clone();
        Ok(Self {
            keyboard: Device::new(None, &k.cast()?).context("the keyboard")?,
            mouse: Device::new(Some(&mouse), &same).context("the mouse")?,
        })
    }

    /// To be said when the phone listens.
    pub fn describe(&self) -> Result<()> {
        tracing::info!("the phone takes a keyboard: {}, a mouse: {}", self.keyboard.is_wanted(), self.mouse.is_wanted());
        self.keyboard.describe(hands::KEYBOARD)?;
        Ok(self.mouse.describe(hands::MOUSE)?)
    }
}

#[cfg(test)]
mod tests {
    use windows::{Media::Miracast::{MiracastReceiver, MiracastReceiverSettings}, core::Interface};

    use super::*;

    /// Tried with functions that Microsoft does describe.
    #[test]
    fn functions_are_found_by_their_places() {
        const DEFAULTS: usize = 6;
        const ASKS_AGAIN: usize = 14;
        const SET_ASKS_AGAIN: usize = 15;
        let r: IUnknown = match MiracastReceiver::new() {
            Ok(r) => r.cast().unwrap(),
            // Some have no such part, as a server.
            Err(e) => return println!("nothing to try: {e}"),
        };
        assert!(Thing::of(&r, &SPEAKS).is_err());
        let s = Thing::of(&r, &<MiracastReceiver as Interface>::IID).unwrap().get(DEFAULTS).unwrap();
        let same: MiracastReceiverSettings = s.0.cast().unwrap();
        for is in [true, false, true] {
            s.set(SET_ASKS_AGAIN, is).unwrap();
            assert_eq!((s.is(ASKS_AGAIN).unwrap(), same.RequireAuthorizationFromKnownTransmitters().unwrap()), (is, is));
        }
    }
}
