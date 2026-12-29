//! Devices that the phone sees as plugged in: a keyboard, a mouse and a pen.
//!
//! What Microsoft describes only has a keyboard, which takes its keys from an app of the store.
//! Behind it there is a part that says anything on behalf of any device. It is not described, but
//! it is the same from Windows 10 (1903) to 11 (26H1). If it is not there, that is said, and
//! nothing else happens.

use std::{ffi::c_void, mem::transmute_copy, ptr::null_mut};

use anyhow::{Context, Result, ensure};
use windows::{
    Media::Miracast::{MiracastReceiver, MiracastReceiverInputDevices, MiracastReceiverSettings},
    core::{GUID, HRESULT, IUnknown, Interface},
};

use crate::{hands, report::write};

/// The devices that Microsoft does not describe, and more of them.
const DEVICES: GUID = GUID::from_u128(0x29a361ff_3744_562b_9e0e_e676dbb19eb2);
const MORE: GUID = GUID::from_u128(0x2afb5432_d4d7_4490_a686_8883cb53da94);
/// How a device is made to say something.
const SPEAKS: GUID = GUID::from_u128(0xf58dd458_494c_5455_ab14_94becbdb76b8);

/// The places of the functions, after the six that all such things have.
const MOUSE: usize = 6;
const ONE_FINGER: usize = 6;
const SET_ON: usize = 7;
const ASKED_FOR: usize = 8;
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
pub struct Device {
    name: &'static str,
    /// Whether it is on, if that can be set.
    has: Option<Thing>,
    speaks: Thing,
}

impl Device {
    fn new(name: &'static str, has: Option<Thing>, device: &IUnknown) -> Result<Self> {
        let speaks = Thing::of(device, &SPEAKS).with_context(|| format!("the {name} cannot speak"))?;
        let d = Self { name, has, speaks };
        write(&format!("1: {name}: on {:?}, speaks {:?}", d.has.as_ref().map(|h| h.set(SET_ON, true)), d.speaks.set(SET_SPEAKS, true)));
        d.look();
        Ok(d)
    }

    pub fn look(&self) {
        write(&format!("1: {}: asked for {:?}, wanted {:?}", self.name, self.has.as_ref().map(|h| h.is(ASKED_FOR)), self.speaks.is(IS_WANTED)));
    }

    /// How it is, once, before all that it does.
    pub fn describe(&self, how: &[u8]) {
        write(&format!("1: {} describes itself: {:?}", self.name, self.speak(1, how)));
    }

    pub fn say(&self, what: &[u8]) -> windows::core::Result<()> {
        self.speak(0, what)
    }

    fn speak(&self, kind: i32, what: &[u8]) -> windows::core::Result<()> {
        // SAFETY: the function at this place takes how many there are and where, and copies them.
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, i32, u32, *const u8) -> HRESULT = transmute_copy(&self.speaks.at(SAY));
            f(self.speaks.0.as_raw(), kind, what.len() as u32, what.as_ptr()).ok()
        }
    }
}

pub struct Plugged {
    pub keyboard: Device,
    pub mouse: Device,
    /// The place of a finger, taken by a pen. Not each Windows may have it.
    pub pen: Option<Device>,
}

impl Plugged {
    pub fn new(to: &MiracastReceiverInputDevices) -> Result<Self> {
        let k = to.Keyboard()?;
        write(&format!("1: keyboard: is sent {:?}", k.SetTransmitInput(true)));
        let all: IUnknown = to.cast()?;
        let get = |id: &GUID, n: usize, name| -> Result<Device> {
            let d = Thing::of(&all, id).with_context(|| format!("no place for the {name}"))?.get(n)?;
            let same = d.0.clone();
            Device::new(name, Some(d), &same)
        };
        let pen = get(&MORE, ONE_FINGER, "pen").inspect_err(|e| write(&format!("1: no pen: {e:#}"))).ok();
        Ok(Self { keyboard: Device::new("keyboard", None, &k.cast()?)?, mouse: get(&DEVICES, MOUSE, "mouse")?, pen })
    }

    /// To be said when the phone listens.
    pub fn describe(&self) {
        self.keyboard.look();
        self.mouse.look();
        self.keyboard.describe(hands::KEYBOARD);
        self.mouse.describe(hands::MOUSE);
    }

    pub fn describe_pen(&self) -> bool {
        let Some(p) = &self.pen else { return false };
        p.look();
        p.describe(hands::PEN);
        true
    }
}

/// Whether functions are found by their places, for whoever builds it: tried with some that
/// Microsoft does describe.
pub fn check() -> Result<()> {
    const DEFAULTS: usize = 6;
    const ASKS_AGAIN: usize = 14;
    const SET_ASKS_AGAIN: usize = 15;
    let r: IUnknown = MiracastReceiver::new()?.cast()?;
    ensure!(Thing::of(&r, &SPEAKS).is_err(), "it has what it cannot have");
    let s = Thing::of(&r, &<MiracastReceiver as Interface>::IID)?.get(DEFAULTS)?;
    let same: MiracastReceiverSettings = s.0.cast()?;
    for is in [true, false, true] {
        s.set(SET_ASKS_AGAIN, is)?;
        ensure!(s.is(ASKS_AGAIN)? == is && same.RequireAuthorizationFromKnownTransmitters()? == is, "the places are others");
    }
    Ok(())
}
