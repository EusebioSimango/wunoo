//! What has to be so before anything else begins.

use windows::Win32::{
    System::{
        Com::CoIncrementMTAUsage,
        Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE},
    },
    UI::{
        Shell::SetCurrentProcessExplicitAppUserModelID,
        WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow},
    },
};

/// The parts of Windows that Wunoo uses can be used from every thread from now on.
pub fn keep_pictures_whole() {
    // SAFETY: both only say something about this program.
    unsafe {
        let _ = CoIncrementMTAUsage();
        let _ = SetCurrentProcessExplicitAppUserModelID(&super::wide(super::ID));
    }
}

/// A program with windows has no terminal of its own. If somebody has started it in one, what it
/// says goes there.
pub fn use_terminal() {
    // SAFETY: fails if there is none.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Whether anybody can read what goes to the terminal.
pub fn has_terminal() -> bool {
    // SAFETY: only asks.
    unsafe { GetStdHandle(STD_ERROR_HANDLE) }.is_ok_and(|h| !h.is_invalid() && !h.0.is_null())
}

/// What somebody starts may come to the front, and nothing else. If Wunoo runs already, that is the
/// one that has to, so it is allowed to.
pub fn let_others_to_the_front() {
    // SAFETY: only passes on what this program may do.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}
