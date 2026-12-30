//! One shortcut that is heard whatever program is in front, for the field one just types into.

use anyhow::{Result, bail};
use windows::Win32::{
    Foundation::{LRESULT, POINT},
    UI::{
        Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VIRTUAL_KEY, VK_J, VK_SPACE},
        WindowsAndMessaging::{DestroyWindow, GetCursorPos, PostQuitMessage, WM_APP, WM_HOTKEY},
    },
};

use super::post::{self, Post};

/// The first that no other program has taken.
const KEYS: [(VIRTUAL_KEY, &str); 2] = [(VK_SPACE, "Ctrl Alt Space"), (VK_J, "Ctrl Alt J")];
const ENOUGH: u32 = WM_APP;

pub struct Shortcut {
    post: Post,
    name: &'static str,
}

impl Shortcut {
    pub fn new(pressed: impl Fn() + Send + 'static) -> Result<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        let post = post::open("shortcut", move |at| {
            for (key, name) in KEYS {
                // SAFETY: for a window of this thread.
                if unsafe { RegisterHotKey(Some(at), 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, u32::from(key.0)) }.is_ok() {
                    let _ = tx.send(name);
                    return Ok(Box::new(move |at, what, _, _| {
                        match what {
                            WM_HOTKEY => pressed(),
                            // SAFETY: as before. It ends the thread, too.
                            ENOUGH => unsafe {
                                let _ = UnregisterHotKey(Some(at), 1);
                                let _ = DestroyWindow(at);
                                PostQuitMessage(0);
                            },
                            _ => return None,
                        }
                        Some(LRESULT(0))
                    }));
                }
            }
            bail!("other programs have taken all shortcuts for it")
        })?;
        Ok(Self { post, name: rx.recv()? })
    }

    pub fn name(&self) -> &'static str {
        self.name
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        self.post.tell(ENOUGH);
    }
}

/// Where the mouse is, in dots of the screen.
pub fn pointer() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    // SAFETY: only two numbers.
    unsafe { GetCursorPos(&mut p) }.ok()?;
    Some((p.x, p.y))
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, thread, time::Duration};

    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_CONTROL, VK_MENU};

    use super::*;

    #[test]
    fn it_is_heard_and_given_back() {
        let _keys = super::super::MOUSE.lock();
        let press = |key: VIRTUAL_KEY, how: KEYBD_EVENT_FLAGS| {
            let i = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: how, ..Default::default() } } };
            // SAFETY: one of them.
            unsafe { SendInput(&[i], size_of::<INPUT>() as i32) };
        };
        let (tx, rx) = mpsc::channel();
        let first = Shortcut::new(move || { let _ = tx.send(()); }).unwrap();
        println!("the shortcut: {}", first.name());
        // Whoever comes second gets another one.
        let second = Shortcut::new(|| ()).unwrap();
        assert_ne!(first.name(), second.name());
        let key = KEYS.iter().find(|k| k.1 == first.name()).unwrap().0;
        let all = [VK_CONTROL, VK_MENU, key];
        all.iter().for_each(|k| press(*k, Default::default()));
        all.iter().rev().for_each(|k| press(*k, KEYEVENTF_KEYUP));
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let name = first.name();
        drop(first);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(Shortcut::new(|| ()).unwrap().name(), name);
        assert!(pointer().is_some());
    }
}
