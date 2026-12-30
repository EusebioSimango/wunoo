//! One shortcut that is heard whatever program is in front, for the field one just types into. The
//! oldest way there is on a Mac, and the only one that nobody has to allow.

use std::{cell::RefCell, ffi::c_void, ptr::null_mut, rc::Rc};

use anyhow::{Context, Result, ensure};
use objc2::{MainThreadMarker, rc::Retained, runtime::NSObjectProtocol, sel};
use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};

/// The first that no other program has taken: the key by its place, and what is held.
const KEYS: [(u32, u32, &str); 2] = [(38, CONTROL | OPTION, "⌃ ⌥ J"), (38, CONTROL | OPTION | COMMAND, "⌃ ⌥ ⌘ J")];
const COMMAND: u32 = 0x100;
const OPTION: u32 = 0x800;
const CONTROL: u32 = 0x1000;
/// "keyb", and that such a shortcut was pressed.
const PRESSED: Kind = Kind { class: 0x6b65_7962, what: 5 };

#[repr(C)]
struct Kind {
    class: u32,
    what: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Id {
    whose: u32,
    id: u32,
}

type On = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetEventDispatcherTarget() -> *mut c_void;
    fn InstallEventHandler(at: *mut c_void, on: On, n: usize, kinds: *const Kind, with: *mut c_void, to: *mut *mut c_void) -> i32;
    fn RegisterEventHotKey(key: u32, held: u32, id: Id, at: *mut c_void, how: u32, to: *mut *mut c_void) -> i32;
    fn UnregisterEventHotKey(it: *mut c_void) -> i32;
}

thread_local! {
    static PRESSES: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    static LISTENS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

extern "C" fn on(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> i32 {
    if let Some(f) = PRESSES.with_borrow(Clone::clone) {
        f();
    }
    0
}

/// Belongs to the thread of the windows.
pub struct Shortcut {
    it: *mut c_void,
    name: &'static str,
}

impl Shortcut {
    pub fn new(pressed: impl Fn() + Send + 'static) -> Result<Self> {
        MainThreadMarker::new().context("only for the thread of the windows")?;
        // SAFETY: as Apple describes them, and in the thread they are for.
        unsafe {
            if !LISTENS.get() {
                let r = InstallEventHandler(GetEventDispatcherTarget(), on, 1, &PRESSED, null_mut(), null_mut());
                ensure!(r == 0, "nothing is told about keys: {r}");
                LISTENS.set(true);
            }
            for (key, held, name) in KEYS {
                let mut it = null_mut();
                if RegisterEventHotKey(key, held, Id { whose: 0x776e_6f6f, id: 1 }, GetEventDispatcherTarget(), 0, &mut it) == 0 {
                    PRESSES.set(Some(Rc::new(pressed)));
                    return Ok(Self { it, name });
                }
            }
        }
        anyhow::bail!("other programs have taken all shortcuts for it")
    }

    pub fn name(&self) -> &'static str {
        self.name
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        // SAFETY: it was given for this, and is given back once.
        unsafe { UnregisterEventHotKey(self.it) };
        PRESSES.set(None);
    }
}

/// It counts from below here, and in other steps than windows do. The window comes where macOS puts it.
pub fn pointer() -> Option<(i32, i32)> {
    None
}

/// The program that was in front. A Mac leaves this one there when its window goes, and the keys with it.
pub struct Before(Retained<NSRunningApplication>);

impl Before {
    /// None if it is this one.
    pub fn now() -> Option<Self> {
        let front = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        (!front.isEqual(Some(&*NSRunningApplication::currentApplication()))).then_some(Self(front))
    }

    pub fn back(self) {
        if self.0.isTerminated() {
            return;
        }
        // From macOS 14 on, one program comes to the front only if the other lets it.
        if let Some(app) = MainThreadMarker::new().map(NSApplication::sharedApplication)
            && app.respondsToSelector(sel!(yieldActivationToApplication:))
        {
            app.yieldActivationToApplication(&self.0);
        }
        let went = self.0.activateWithOptions(NSApplicationActivationOptions(0));
        tracing::debug!("back to the program before: {went}");
    }
}
