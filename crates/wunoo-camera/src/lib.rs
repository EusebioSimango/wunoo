//! What Windows 11 loads to have one more camera: the one of a phone. Any program can choose it then.
//!
//! It is not Wunoo that loads this, but a service of Windows that has the cameras for all programs. So
//! it does as little as can be: it takes the pictures that Wunoo makes from a pipe, and hands them on
//! thirty times a second. It has that pipe open only while a program looks, which is how Wunoo knows.
#![cfg(windows)]

mod pictures;
mod source;
mod wire;

use std::{ffi::c_void, ptr};

use windows::{
    Win32::{
        Foundation::{CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_POINTER, S_FALSE},
        Media::MediaFoundation::IMFActivate,
        System::Com::{IClassFactory, IClassFactory_Impl},
    },
    core::{BOOL, GUID, HRESULT, IUnknown, Interface, Ref, Result, implement},
};

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, what: *const GUID, to: *mut *mut c_void) -> Result<()> {
        if to.is_null() || what.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: Windows has room for it there.
        unsafe { *to = ptr::null_mut() };
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let a: IMFActivate = source::Activate::new()?.into();
        // SAFETY: as before.
        unsafe { a.query(what, to) }.ok()
    }

    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// # Safety
/// Only Windows calls it, as it says.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(class: *const GUID, what: *const GUID, to: *mut *mut c_void) -> HRESULT {
    if class.is_null() || what.is_null() || to.is_null() {
        return E_POINTER;
    }
    // SAFETY: none of them is empty.
    unsafe {
        *to = ptr::null_mut();
        if *class != GUID::from_u128(wire::CLASS) {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        IClassFactory::from(Factory).query(what, to)
    }
}

/// It has threads of its own, and the service ends soon after the last program is done with it.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
