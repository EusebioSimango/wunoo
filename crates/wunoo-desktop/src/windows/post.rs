//! A window that nobody sees. Windows tells much only to windows: that something was copied, that
//! the computer was locked, or that somebody clicked the status icon.

use std::{sync::mpsc, thread};

use anyhow::{Context, Result};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

/// What came: its number, and the two that go with it. The answer, if it is not the usual one.
type On = Box<dyn FnMut(HWND, u32, WPARAM, LPARAM) -> Option<LRESULT>>;

/// For whoever wants something of it from another thread.
#[derive(Clone, Copy)]
pub struct Post(isize);

impl Post {
    /// For the thread of that window itself.
    pub fn of(at: HWND) -> Self {
        Self(at.0 as isize)
    }

    pub fn at(self) -> HWND {
        HWND(self.0 as _)
    }

    /// The window gets this message, soon.
    pub fn tell(self, what: u32) {
        // SAFETY: only a number.
        let _ = unsafe { PostMessageW(Some(self.at()), what, WPARAM(0), LPARAM(0)) };
    }
}

/// `make` runs in the thread of the window, once it is there, and says what to do from then on.
pub fn open(name: &str, make: impl FnOnce(HWND) -> Result<On> + Send + 'static) -> Result<Post> {
    let (ready, is_ready) = mpsc::channel();
    thread::Builder::new().name(name.into()).spawn(move || {
        let r = begin(make);
        let made = r.is_ok();
        let _ = ready.send(r);
        if made {
            let mut m = MSG::default();
            // SAFETY: as Windows wants it, for the windows of this thread.
            unsafe {
                while GetMessageW(&mut m, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
        }
    })?;
    is_ready.recv().context("the window broke")?
}

fn begin(make: impl FnOnce(HWND) -> Result<On>) -> Result<Post> {
    // SAFETY: a window of this thread. What is told to do stays for as long as the program runs.
    unsafe {
        let own = GetModuleHandleW(None)?;
        let class = WNDCLASSW { lpfnWndProc: Some(on), hInstance: own.into(), lpszClassName: w!("WunooPost"), ..Default::default() };
        // It is there already if there is another one.
        RegisterClassW(&class);
        // One that is only for messages would not be told what is told to all.
        let at = CreateWindowExW(WS_EX_TOOLWINDOW, class.lpszClassName, w!("Wunoo"), WS_POPUP, 0, 0, 0, 0, None, None, Some(own.into()), None)?;
        let on = make(at)?;
        SetWindowLongPtrW(at, GWLP_USERDATA, Box::into_raw(Box::new(on)) as isize);
        Ok(Post(at.0 as isize))
    }
}

unsafe extern "system" fn on(at: HWND, what: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    thread_local! {
        /// A menu lets others come in while it is open, and the one below is not done yet.
        static BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    let mut done = None;
    if !BUSY.replace(true) {
        // SAFETY: put there by `begin`, never taken away, and used by nobody else meanwhile.
        if let Some(f) = unsafe { (GetWindowLongPtrW(at, GWLP_USERDATA) as *mut On).as_mut() } {
            done = f(at, what, wp, lp);
        }
        BUSY.set(false);
    }
    // SAFETY: the usual.
    done.unwrap_or_else(|| unsafe { DefWindowProcW(at, what, wp, lp) })
}
