//! The status icon, beside the clock.

use std::sync::Arc;

use anyhow::{Result, ensure};
use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use windows::{
    Win32::{
        Foundation::{HWND, LRESULT, POINT},
        Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP},
        UI::{
            Shell::{NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use super::{post::{self, Post}, wide};
use crate::{app::{Action, Input}, status::{Icon, Line, mark}};

/// The icon tells of a click with this.
const CLICKED: u32 = WM_APP + 1;
/// Something about it is new.
const NEW: u32 = WM_APP + 2;
const GONE: u32 = WM_APP + 3;

pub struct Handle(Arc<Mutex<Icon>>, Post);

impl Handle {
    pub async fn update(&self, how: impl FnOnce(&mut Icon)) {
        how(&mut self.0.lock());
        self.1.tell(NEW);
    }
}

/// Or it would stay there until somebody points at it.
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a window of this program. It takes a moment at most.
        unsafe { SendMessageTimeoutW(self.1.at(), GONE, Default::default(), Default::default(), SMTO_ABORTIFHUNG, 1000, None) };
    }
}

pub async fn start(tx: UnboundedSender<Input>) -> Result<Handle> {
    let icon = Arc::new(Mutex::new(Icon::new(tx)));
    let i = icon.clone();
    let post = post::open("tray", move |at| {
        let mut shown = Shown { at, icon: i, look: None };
        shown.show(NIM_ADD)?;
        // The bar with the clock may end and begin again, and has forgotten it then.
        // SAFETY: only a name.
        let again = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        Ok(Box::new(move |_, what, _, lp| {
            match what {
                NEW => drop(shown.show(NIM_MODIFY)),
                GONE => shown.hide(),
                CLICKED if lp.0 as u32 == WM_LBUTTONUP => shown.icon.lock().act(Action::Show),
                CLICKED if lp.0 as u32 == WM_RBUTTONUP => shown.menu(),
                _ if what == again => drop(shown.show(NIM_ADD)),
                _ => return None,
            }
            Some(LRESULT(0))
        }))
    })?;
    Ok(Handle(icon, post))
}

struct Shown {
    at: HWND,
    icon: Arc<Mutex<Icon>>,
    /// Whether a device was connected when it was drawn, and in which size.
    look: Option<(bool, i32, HICON)>,
}

impl Shown {
    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.at, uID: 1, ..Default::default() }
    }

    fn show(&mut self, how: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE) -> Result<()> {
        let (on, about) = {
            let i = self.icon.lock();
            (!i.devices.is_empty(), i.about().join("\n"))
        };
        // SAFETY: icons are made and taken away here only, and the texts have their end.
        unsafe {
            let size = GetSystemMetrics(SM_CXSMICON).clamp(16, 64);
            if self.look.is_none_or(|l| (l.0, l.1) != (on, size)) {
                let new = drawn(size, on)?;
                if let Some((.., old)) = self.look.replace((on, size, new)) {
                    let _ = DestroyIcon(old);
                }
            }
            let mut d = self.data();
            d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
            d.uCallbackMessage = CLICKED;
            d.hIcon = self.look.map(|l| l.2).unwrap_or_default();
            fill(&mut d.szTip, &about);
            ensure!(Shell_NotifyIconW(how, &d).as_bool(), "Windows has no place for it");
        }
        Ok(())
    }

    fn hide(&self) {
        // SAFETY: its own.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
    }

    fn menu(&self) {
        let lines = self.icon.lock().menu();
        let mut all = vec![];
        // SAFETY: a menu of this thread, which is taken away with all in it.
        let chosen = unsafe {
            let Ok(menu) = made(lines, &mut all) else { return };
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            // Or it would stay open when somebody clicks elsewhere.
            let _ = SetForegroundWindow(self.at);
            let n = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, p.x, p.y, None, self.at, None);
            let _ = PostMessageW(Some(self.at), WM_NULL, Default::default(), Default::default());
            let _ = DestroyMenu(menu);
            n.0
        };
        if let Some(a) = usize::try_from(chosen - 1).ok().and_then(|i| all.into_iter().nth(i)) {
            self.icon.lock().act(a);
        }
    }
}

/// `all`: what its lines do, by their number, which begins with 1.
fn made(lines: Vec<Line>, all: &mut Vec<Action>) -> Result<HMENU> {
    // An "and" would mark a shortcut key.
    let plain = |s: String| wide(s.replace('&', "&&"));
    let grey = |on: bool| if on { MF_ENABLED } else { MF_GRAYED };
    // SAFETY: a new menu, and texts that it copies.
    unsafe {
        let menu = CreatePopupMenu()?;
        for l in lines {
            match l {
                Line::Between => AppendMenuW(menu, MF_SEPARATOR, 0, None)?,
                Line::Do(label, on, a) => {
                    all.push(a);
                    AppendMenuW(menu, MF_STRING | grey(on), all.len(), PCWSTR(plain(label).as_ptr()))?;
                }
                Line::More(label, on, lines) => AppendMenuW(menu, MF_POPUP | grey(on), made(lines, all)?.0 as usize, PCWSTR(plain(label).as_ptr()))?,
            }
        }
        Ok(menu)
    }
}

/// As much of the text as there is room for.
fn fill(to: &mut [u16], text: &str) {
    let most = to.len() - 1;
    let mut n = 0;
    for c in text.chars() {
        if n + c.len_utf16() > most {
            break;
        }
        n += c.encode_utf16(&mut to[n..]).len();
    }
    to[n] = 0;
}

fn drawn(size: i32, on: bool) -> Result<HICON> {
    // Blue, green and red, already multiplied with how much is covered.
    let dots: Vec<u8> = mark(size, on)
        .into_iter()
        .flat_map(|a| [0xfb_u8, 0xf5, 0xf4, 0xff].map(|c| (f32::from(c) * a) as u8))
        .collect();
    let none = vec![0u8; (size as usize).div_ceil(16) * 2 * size as usize];
    // SAFETY: both are as large as it says, and copied.
    unsafe {
        let color: HBITMAP = CreateBitmap(size, size, 1, 32, Some(dots.as_ptr().cast()));
        let mask = CreateBitmap(size, size, 1, 1, Some(none.as_ptr().cast()));
        let r = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        Ok(r?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_between_two_letters() {
        let mut to = [7u16; 6];
        fill(&mut to, "ab👍👍");
        assert_eq!((String::from_utf16_lossy(&to[..4]), to[4]), ("ab👍".into(), 0));
        fill(&mut to, "");
        assert_eq!(to[0], 0);
    }

    #[test]
    fn it_can_be_drawn_with_its_menu() {
        for size in [16, 20, 32] {
            // SAFETY: just made.
            unsafe { DestroyIcon(drawn(size, true).unwrap()).unwrap() };
        }
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut i = Icon::new(tx);
        i.devices.push(("a".into(), "Tom & Ann's phone".into(), Some(40)));
        let mut all = vec![];
        let menu = made(i.menu(), &mut all).unwrap();
        // Open, send, continue, ring that one, quit.
        assert_eq!(all.len(), 5);
        // SAFETY: just made.
        unsafe { DestroyMenu(menu).unwrap() };
    }
}
