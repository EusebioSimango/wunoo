//! One pointer for all devices: pushed over an edge of this screen it goes on to the device that lies
//! there, and mouse and keyboard go with it. What counts as a push is in `beside.rs`.
//!
//! Windows shows this thread every movement of the mouse before it happens, while a device lies beside
//! this screen and is within reach. All movements wait for that, so nothing here may take long. While
//! the pointer is away, Windows gets to see neither mouse nor keyboard, and the pointer rests unseen
//! where it left.
//!
//! Windows shows nothing of what goes to a program of an administrator. So the pointer stays here while
//! one of these is in front, as the keys would go there.

use std::{
    cell::RefCell,
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
            DeleteObject, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, SelectObject,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST},
        },
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, MDT_RAW_DPI, SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_RBUTTON, VK_RWIN},
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, w},
};
use wunoo_core::MouseButton;

use super::{
    input::is_above,
    keyboard::{Keyboard, stays},
    post::{self, Post},
    screen::Area,
};
use crate::{
    beside::{ARRIVES, Do, Edge, PATIENCE, Push, RESTS, Room, Trip, USUAL},
    mark::{draw, place},
    side::Side,
};
pub use crate::beside::{May, News, Visit};

/// There is something to do.
const DO: u32 = WM_APP + 1;
/// The mark at the edge is to be another one.
const MARK: u32 = WM_APP + 2;
/// The keys are not needed any more.
const KEYS: u32 = WM_APP + 3;
/// Clocks: nobody pushes any more, and the device there does not answer.
const RESTED: usize = 1;
const WAITED: usize = 2;
/// What Windows calls one click of the wheel.
const CLICK: f32 = 120.0;

/// Has a thread of its own.
pub struct Reach {
    to: mpsc::Sender<Do>,
    post: Post,
}

impl Reach {
    pub fn new(news: impl Fn(News) + Send + 'static) -> Result<Self> {
        let (to, rx) = mpsc::channel();
        let post = post::open("reach", move |at| {
            // SAFETY: only for this thread. All places are to be dots of the screen, however large
            // everything is shown.
            unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            }
            let work = Work {
                at,
                news: Box::new(news),
                cover: Cover::new()?,
                mark: Mark::new().inspect_err(|e| tracing::debug!("no mark at the edge: {e:#}")).ok(),
                sides: vec![],
                edges: vec![],
                begun: Instant::now(),
                push: Push::default(),
                pushed: None,
                away: None,
                back: None,
                logo: None,
                shows: None,
                mouse: None,
                keys: None,
            };
            WORK.set(Some(work));
            Ok(Box::new(move |_, what, wp, _| {
                with(|w| match what {
                    DO => rx.try_iter().for_each(|d| {
                        if let Err(e) = w.act(d) {
                            tracing::warn!("the pointer cannot go over: {e:#}");
                            w.come_back();
                        }
                    }),
                    MARK => w.mark(),
                    KEYS => {
                        if w.away.is_none() && w.logo.is_none() {
                            w.keys = None;
                        }
                    }
                    WM_TIMER => w.due(wp.0),
                    WM_DISPLAYCHANGE => {
                        w.come_back();
                        w.watch();
                    }
                    _ => {}
                });
                (what == WM_TIMER).then_some(LRESULT(0))
            }))
        })?;
        Ok(Self { to, post })
    }

    fn tell(&self, what: Do) {
        if self.to.send(what).is_ok() {
            self.post.tell(DO);
        }
    }

    /// `all`: where devices lie. `now`: those of them that are within reach.
    pub fn sides(&self, all: Vec<Side>, now: Vec<Side>) {
        self.tell(Do::Sides(all, now));
    }

    /// Windows does not ask.
    pub fn ask(&self) {
        self.tell(Do::Ask);
    }

    /// The device beyond the edge lets the pointer in.
    pub fn go(&self, visit: Visit) {
        self.tell(Do::Go(visit));
    }

    /// Its display was turned.
    pub fn size(&self, id: String, size: (f32, f32)) {
        self.tell(Do::Size(id, size));
    }

    /// It cannot stay there.
    pub fn back(&self, id: String) {
        self.tell(Do::Back(id));
    }
}

thread_local! {
    /// Windows gives nothing to those that it shows mouse and keyboard to, so they look for it here.
    static WORK: RefCell<Option<Work>> = const { RefCell::new(None) };
}

/// None if this thread is at it already: some of what it does is shown to it as well.
fn with<T>(f: impl FnOnce(&mut Work) -> T) -> Option<T> {
    WORK.with(|w| w.try_borrow_mut().ok()?.as_mut().map(f))
}

struct Away {
    trip: Trip,
    keyboard: Keyboard,
    /// Keys that went down here before. Windows has to see them go up.
    here: Vec<VIRTUAL_KEY>,
    /// Tells when something takes the whole screen, such as what Ctrl, Alt and Del bring up.
    _switches: Option<Events>,
}

struct Work {
    at: HWND,
    news: Box<dyn Fn(News)>,
    cover: Cover,
    /// Shows where it goes over.
    mark: Option<Mark>,
    sides: Vec<Side>,
    edges: Vec<Edge>,
    begun: Instant,
    push: Push,
    /// The device there was asked.
    pushed: Option<(Edge, f32)>,
    away: Option<Away>,
    /// When it came back last.
    back: Option<Instant>,
    /// The key with the logo led home, and is still held. Windows would open its menu with it.
    logo: Option<VIRTUAL_KEY>,
    /// How much of the mark is to be seen, and where.
    shows: Option<(Edge, f32, f32)>,
    mouse: Option<Hook>,
    keys: Option<Hook>,
}

pub(super) fn place_now() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    // SAFETY: writes there.
    unsafe { GetCursorPos(&mut p) }.ok()?;
    Some((p.x, p.y))
}

/// Something is pulled, a menu is open, or a program keeps the pointer for itself, as games do.
fn is_busy(room: &Room) -> bool {
    // SAFETY: only asks, and writes to places that are there.
    unsafe {
        if [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|b| GetAsyncKeyState(b.0.into()) < 0) {
            return true;
        }
        let mut g = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let menus = GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE;
        if GetGUIThreadInfo(0, &mut g).is_ok() && g.flags.0 & menus.0 != 0 {
            return true;
        }
        let mut r = RECT::default();
        let [x, y, w, h] = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|m| GetSystemMetrics(m));
        if GetClipCursor(&mut r).is_ok() && (r.left > x || r.top > y || r.right < x + w || r.bottom < y + h) {
            return true;
        }
        let mut c = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        let hidden = GetCursorInfo(&mut c).is_ok() && c.flags == CURSORINFO_FLAGS(0);
        hidden && GetWindowRect(GetForegroundWindow(), &mut r).is_ok() && r.left <= room.x && r.top <= room.y && r.right >= room.x + room.w && r.bottom >= room.y + room.h
    }
}

/// How many dots it would be beyond that edge, if it was in front of it.
fn beyond(e: &Edge, from: (i32, i32), to: (i32, i32)) -> Option<i32> {
    let r = e.room;
    if !(r.x..r.x + r.w).contains(&from.0) || !(r.y..r.y + r.h).contains(&from.1) {
        return None;
    }
    let (by, along) = match e.side {
        Side::Left => (r.x - to.0, from.1),
        Side::Right => (to.0 - (r.x + r.w - 1), from.1),
        Side::Above => (r.y - to.1, from.0),
        Side::Below => (to.1 - (r.y + r.h - 1), from.0),
    };
    (by > 0 && (e.from..e.to).contains(&along)).then_some(by)
}

impl Work {
    fn clock(&self, which: usize, after: Duration) {
        // SAFETY: for a window of this thread. One that runs already begins anew.
        unsafe { SetTimer(Some(self.at), which, after.as_millis() as u32, None) };
    }

    fn due(&mut self, which: usize) {
        // SAFETY: as above.
        let _ = unsafe { KillTimer(Some(self.at), which) };
        match which {
            RESTED if self.pushed.is_none() && self.away.is_none() => self.show(None),
            WAITED if self.away.is_none() => {
                self.pushed = None;
                self.show(None);
            }
            _ => {}
        }
    }

    /// Drawing it takes too long for a movement that waits.
    fn show(&mut self, what: Option<(Edge, f32, f32)>) {
        if what.is_none() && self.pushed.is_none() {
            self.push.rests();
        }
        if self.shows != what {
            self.shows = what;
            Post::of(self.at).tell(MARK);
        }
    }

    fn mark(&mut self) {
        let Some(m) = &self.mark else { return };
        let done = match self.shows {
            Some((e, along, part)) => m.show(e.side, e.end(along), e.room.dots, part),
            None => m.0.hide(),
        };
        if let Err(e) = done {
            tracing::debug!("no mark at the edge: {e:#}");
            self.mark = None;
        }
    }

    fn act(&mut self, what: Do) -> Result<()> {
        match what {
            Do::Sides(_, now) => {
                self.sides = now;
                self.watch();
            }
            Do::Ask => {}
            Do::Go(v) => self.go(v)?,
            Do::Size(id, size) => {
                if let Some(a) = self.away.as_mut().filter(|a| a.trip.visit.id == id) {
                    a.trip.turned(size);
                }
            }
            Do::Back(id) => {
                if self.away.as_ref().is_some_and(|a| a.trip.visit.id == id) {
                    self.come_back();
                }
                self.pushed = None;
                self.show(None);
            }
        }
        Ok(())
    }

    fn watch(&mut self) {
        let rooms = if self.sides.is_empty() { vec![] } else { rooms() };
        self.edges = self.sides.iter().flat_map(|s| Edge::all(&rooms, *s)).collect();
        if self.edges.is_empty() && self.away.is_none() {
            self.mouse = None;
        } else {
            self.listen();
        }
    }

    /// Windows forgets those that took too long once, and says so to nobody. So it is told anew.
    fn listen(&mut self) {
        self.mouse = None;
        match Hook::new(WH_MOUSE_LL, on_mouse) {
            Ok(h) => self.mouse = Some(h),
            Err(e) => tracing::warn!("the pointer stays on this computer: {e:#}"),
        }
    }

    fn go(&mut self, visit: Visit) -> Result<()> {
        let Some((edge, along)) = self.pushed.take() else {
            self.show(None);
            // Whoever pushed has waited long enough, or was needed here.
            (self.news)(News::Back(visit.id));
            return Ok(());
        };
        self.come_back();
        let keyboard = Keyboard::new();
        let here = keyboard.down();
        // From here on `come_back` has to undo it.
        self.away = Some(Away { trip: Trip::start(visit, edge, along), keyboard, here, _switches: Events::new(EVENT_SYSTEM_DESKTOPSWITCH..=EVENT_SYSTEM_DESKTOPSWITCH, on_switch) });
        self.logo = None;
        self.show(Some((edge, along, 1.0)));
        self.listen();
        self.mouse.as_ref().context("nobody hears the mouse")?;
        self.keys = Some(Hook::new(WH_KEYBOARD_LL, on_key)?);
        let at = place_now().context("the pointer is nowhere")?;
        self.cover.over(at)?;
        tracing::debug!(side = ?edge.side, "the pointer goes over");
        Ok(())
    }

    fn come_back(&mut self) {
        let Some(a) = self.away.take() else { return };
        tracing::debug!("the pointer is back");
        self.back = Some(Instant::now());
        self.show(None);
        let (x, y) = a.trip.end();
        // SAFETY: only numbers. Whatever fails here, the rest is still to be done.
        unsafe {
            let _ = SetCursorPos(x, y);
        }
        let _ = self.cover.0.hide();
        // This may be a key itself that Windows shows.
        Post::of(self.at).tell(KEYS);
        (self.news)(News::Back(a.trip.visit.id));
    }

    /// Whether Windows may not see it.
    fn moved(&mut self, to: (i32, i32)) -> bool {
        let Some(from) = place_now() else { return false };
        let (dx, dy) = ((to.0 - from.0) as f32, (to.1 - from.1) as f32);
        let Some(a) = &mut self.away else {
            self.pushes(from, to, (dx, dy));
            return false;
        };
        // It is put to where it is, so that it is not to be seen.
        if (dx, dy) == (0.0, 0.0) {
            return false;
        }
        if a.trip.by(dx, dy) {
            self.come_back();
        }
        true
    }

    fn pushes(&mut self, from: (i32, i32), to: (i32, i32), by: (f32, f32)) {
        if self.pushed.is_some() {
            return;
        }
        let Some((e, over)) = self.edges.iter().find_map(|e| Some((*e, beyond(e, from, to)?))) else { return };
        if self.back.is_some_and(|t| t.elapsed() < ARRIVES) || is_busy(&e.room) {
            self.push = Push::default();
            return;
        }
        let far = (over as f32 / e.room.dots, e.side.over(by.0, by.1).1 / e.room.dots);
        let meant = self.push.on(self.begun.elapsed().as_millis() as u32, far);
        let along = e.along(from.0, from.1);
        // SAFETY: only asks.
        if meant && is_above(unsafe { GetForegroundWindow() }) {
            tracing::debug!("a program of an administrator is in front, and keeps mouse and keyboard");
            self.push = Push::default();
            return;
        }
        self.show(Some((e, along, if meant { 1.0 } else { self.push.shown() })));
        if meant {
            self.pushed = Some((e, along));
            self.clock(WAITED, PATIENCE);
            (self.news)(News::Pushed(e.side));
        } else {
            self.clock(RESTED, Duration::from_millis(RESTS.into()));
        }
    }

    /// `data`: how far a wheel was turned, or which of the buttons at the side it is.
    fn clicked(&mut self, what: u32, data: i32) -> bool {
        let Some(a) = &mut self.away else { return false };
        let with = a.keyboard.held();
        let button = match what {
            WM_LBUTTONDOWN | WM_LBUTTONUP => MouseButton::Left,
            WM_RBUTTONDOWN | WM_RBUTTONUP => MouseButton::Right,
            WM_MBUTTONDOWN | WM_MBUTTONUP => MouseButton::Middle,
            WM_MOUSEWHEEL => {
                a.trip.turn(0.0, -data as f32 / CLICK, with);
                return true;
            }
            WM_MOUSEHWHEEL => {
                a.trip.turn(data as f32 / CLICK, 0.0, with);
                return true;
            }
            WM_XBUTTONDOWN => {
                a.trip.aside(data == 1);
                return true;
            }
            _ => return true,
        };
        a.trip.button(button, matches!(what, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN), with);
        true
    }

    fn key(&mut self, vk: VIRTUAL_KEY, scan: u32, down: bool) -> bool {
        if self.logo == Some(vk) {
            if !down {
                self.logo = None;
                Post::of(self.at).tell(KEYS);
            }
            return true;
        }
        let Some(a) = &mut self.away else { return false };
        if stays(vk) {
            return false;
        }
        if a.here.contains(&vk) {
            // It goes on being held, and that was meant for something here.
            if !down {
                a.here.retain(|k| *k != vk);
                a.keyboard.key(vk, scan, false);
            }
            return down;
        }
        if a.keyboard.key(vk, scan, down).is_some_and(|s| a.trip.stroke(s)) {
            self.logo = Some(vk).filter(|k| [VK_LWIN, VK_RWIN].contains(k));
            self.come_back();
        }
        true
    }
}

unsafe extern "system" fn on_mouse(code: i32, what: WPARAM, about: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: Windows puts one there with this number.
        let m = unsafe { *(about.0 as *const MSLLHOOKSTRUCT) };
        let taken = with(|w| match what.0 as u32 {
            WM_MOUSEMOVE => w.moved((m.pt.x, m.pt.y)),
            n => w.clicked(n, i32::from((m.mouseData >> 16) as u16 as i16)),
        });
        if taken == Some(true) {
            return LRESULT(1);
        }
    }
    // SAFETY: as Windows wants it.
    unsafe { CallNextHookEx(None, code, what, about) }
}

unsafe extern "system" fn on_key(code: i32, what: WPARAM, about: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: Windows puts one there with this number.
        let k = unsafe { *(about.0 as *const KBDLLHOOKSTRUCT) };
        let down = !k.flags.contains(LLKHF_UP);
        if with(|w| w.key(VIRTUAL_KEY(k.vkCode as u16), k.scanCode, down)) == Some(true) {
            return LRESULT(1);
        }
    }
    // SAFETY: as Windows wants it.
    unsafe { CallNextHookEx(None, code, what, about) }
}

/// Windows shows something here for as long as there is one of these.
struct Hook(HHOOK);

impl Hook {
    fn new(what: WINDOWS_HOOK_ID, on: unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT) -> Result<Self> {
        // SAFETY: a function of this program, for a thread that takes messages.
        unsafe {
            let own: HINSTANCE = GetModuleHandleW(None)?.into();
            Ok(Self(SetWindowsHookExW(what, Some(on), Some(own), 0)?))
        }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: it is given back once.
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// Windows tells this thread, by a message, when some of these happen to anybody.
pub(super) struct Events(HWINEVENTHOOK);

type OnEvent = unsafe extern "system" fn(HWINEVENTHOOK, u32, HWND, i32, i32, u32, u32);

impl Events {
    pub fn new(which: std::ops::RangeInclusive<u32>, on: OnEvent) -> Option<Self> {
        // SAFETY: a function of this program.
        let h = unsafe { SetWinEventHook(*which.start(), *which.end(), None, Some(on), 0, 0, WINEVENT_OUTOFCONTEXT) };
        (!h.is_invalid()).then_some(Self(h))
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        // SAFETY: it is given back once.
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

unsafe extern "system" fn on_switch(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    with(Work::come_back);
}

/// A window that never has the keyboard, over all others.
pub(super) struct Bare(pub HWND);

impl Bare {
    fn new(how: WINDOW_EX_STYLE) -> Result<Self> {
        unsafe extern "system" fn on(at: HWND, what: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            match what {
                // Nothing is to be seen of the pointer over it.
                WM_SETCURSOR | WM_MOUSEMOVE => {
                    // SAFETY: only for as long as it is over this window.
                    unsafe { SetCursor(None) };
                    LRESULT(1)
                }
                WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
                // SAFETY: the usual.
                _ => unsafe { DefWindowProcW(at, what, wp, lp) },
            }
        }
        // SAFETY: a window of this thread.
        unsafe {
            let own = GetModuleHandleW(None)?;
            let class = WNDCLASSW { lpfnWndProc: Some(on), hInstance: own.into(), lpszClassName: w!("WunooEdge"), ..Default::default() };
            // It is there already if there is another one.
            RegisterClassW(&class);
            let how = how | WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            Ok(Self(CreateWindowExW(how, class.lpszClassName, None, WS_POPUP, 0, 0, 1, 1, None, None, Some(own.into()), None)?))
        }
    }

    /// The pointer notices it, but nobody sees it.
    pub fn unseen() -> Result<Self> {
        let b = Self::new(WINDOW_EX_STYLE(0))?;
        // As little to be seen as there can be. With nothing at all the pointer would not be over it.
        // SAFETY: a window of this thread.
        unsafe { SetLayeredWindowAttributes(b.0, COLORREF(0), 1, LWA_ALPHA)? };
        Ok(b)
    }

    pub fn hide(&self) -> Result<()> {
        // SAFETY: a window of this thread.
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
        Ok(())
    }
}

/// Lies over the place where the pointer rests while it is away, so that it is not to be seen.
struct Cover(Bare);

impl Cover {
    fn new() -> Result<Self> {
        Ok(Self(Bare::unseen()?))
    }

    fn over(&self, (x, y): (i32, i32)) -> Result<()> {
        // SAFETY: a window of this thread.
        unsafe {
            SetWindowPos(self.0.0, Some(HWND_TOPMOST), x - 2, y - 2, 5, 5, SWP_NOACTIVATE | SWP_SHOWWINDOW)?;
            // Windows looks at what is below it only when it is moved.
            Ok(SetCursorPos(x, y)?)
        }
    }
}

struct Mark(Bare);

impl Mark {
    fn new() -> Result<Self> {
        // Clicks go through it.
        Ok(Self(Bare::new(WS_EX_TRANSPARENT)?))
    }

    fn show(&self, side: Side, at: (i32, i32), dots: f32, part: f32) -> Result<()> {
        let ([x, y, w, h], out) = place(side, at, dots, part);
        let all = draw(side, w, h, out, true);
        // SAFETY: as much is written as there is room for, and all is given back.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let about = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    // From the top down.
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut to = std::ptr::null_mut();
            let r = CreateDIBSection(Some(dc), &about, DIB_RGB_COLORS, &mut to, None, 0).and_then(|b| {
                to.cast::<u8>().copy_from_nonoverlapping(all.as_ptr(), all.len());
                let was = SelectObject(dc, b.into());
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                let (at, size, from) = (POINT { x, y }, SIZE { cx: w, cy: h }, POINT::default());
                let r = UpdateLayeredWindow(self.0.0, None, Some(&at), Some(&size), Some(dc), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA);
                SelectObject(dc, was);
                let _ = DeleteObject(b.into());
                r
            });
            let _ = DeleteDC(dc);
            r?;
            let _ = ShowWindow(self.0.0, SW_SHOWNOACTIVATE);
        }
        Ok(())
    }
}

pub(super) fn monitors() -> Vec<(HMONITOR, MONITORINFO)> {
    unsafe extern "system" fn on(m: HMONITOR, _: HDC, _: *mut RECT, to: LPARAM) -> BOOL {
        // SAFETY: the one below, which waits meanwhile.
        unsafe { (*(to.0 as *mut Vec<HMONITOR>)).push(m) };
        true.into()
    }
    let mut all: Vec<HMONITOR> = vec![];
    // SAFETY: `on` writes there, and is done once this is.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(on), LPARAM((&raw mut all) as isize)) };
    let about = |m| {
        let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: writes there.
        unsafe { GetMonitorInfoW(m, &mut i) }.as_bool().then_some((m, i))
    };
    all.into_iter().filter_map(about).collect()
}

/// The monitors, the main one first.
fn rooms() -> Vec<Room> {
    let mut rooms: Vec<(bool, Room)> = monitors().into_iter().map(|(m, i)| {
        let dpi = |what| {
            let (mut x, mut y) = (0, 0);
            // SAFETY: writes there.
            unsafe { GetDpiForMonitor(m, what, &mut x, &mut y) }.ok().map(|()| x as f32 / 25.4)
        };
        // What it says of itself, and otherwise how large everything is shown on it. That is made for the
        // eyes of somebody who sits in front of it.
        let dots = [MDT_RAW_DPI, MDT_EFFECTIVE_DPI].into_iter().filter_map(dpi).find(|d| (1.5..30.0).contains(d)).unwrap_or(USUAL);
        let r = i.rcMonitor;
        (i.dwFlags & MONITORINFOF_PRIMARY != 0, Room { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top, dots })
    }).collect();
    rooms.sort_by_key(|r| !r.0);
    rooms.into_iter().map(|r| r.1).collect()
}

/// All of this screen, in dots, and how large it is in millimetres.
pub fn desk() -> Result<(Area, (f32, f32))> {
    // SAFETY: only for this thread, and only until the monitors are known.
    let all = unsafe {
        let was = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let all = rooms();
        SetThreadDpiAwarenessContext(was);
        all
    };
    let first = all.first().context("no monitor")?;
    let (x, y) = (all.iter().map(|r| r.x).min().unwrap_or(0), all.iter().map(|r| r.y).min().unwrap_or(0));
    let (w, h) = (all.iter().map(|r| r.x + r.w).max().unwrap_or(0) - x, all.iter().map(|r| r.y + r.h).max().unwrap_or(0) - y);
    Ok(((x as i16, y as i16, w as u16, h as u16), (w as f32 / first.dots, h as f32 / first.dots)))
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, thread};

    use parking_lot::Mutex;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEEVENTF_MOVE, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
    };
    use wunoo_core::{Hand, Msg};

    use super::*;

    fn mouse(how: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) {
        let i = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: how, ..Default::default() } } };
        // SAFETY: one of them.
        unsafe { SendInput(&[i], size_of::<INPUT>() as i32) };
    }

    fn key(vk: VIRTUAL_KEY, down: bool) {
        let how = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
        let i = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: how, ..Default::default() } } };
        // SAFETY: one of them.
        unsafe { SendInput(&[i], size_of::<INPUT>() as i32) };
    }

    #[test]
    fn a_push_is_what_would_be_beyond_the_edge() {
        let r = Room { x: 0, y: 0, w: 1920, h: 1080, dots: 5.0 };
        let e = |s| Edge::all(&[r], s)[0];
        assert_eq!(beyond(&e(Side::Right), (1919, 500), (1930, 505)), Some(11));
        assert_eq!(beyond(&e(Side::Right), (1800, 500), (1919, 505)), None);
        assert_eq!(beyond(&e(Side::Left), (3, 500), (-9, 505)), Some(9));
        assert_eq!(beyond(&e(Side::Above), (3, 5), (3, -1)), Some(1));
        assert_eq!(beyond(&e(Side::Below), (3, 1079), (3, 1085)), Some(6));
        // It is on another monitor.
        assert_eq!(beyond(&e(Side::Right), (1925, 500), (1990, 505)), None);
    }

    /// With the real mouse of whoever runs it.
    #[test]
    fn it_goes_over_and_comes_home() {
        let _mouse = super::super::MOUSE.lock();
        let ((x, y, w, h), size) = desk().unwrap();
        assert!(w > 0 && size.0 > 0.0);
        let run = tokio::runtime::Runtime::new().unwrap();
        let (tx, news) = mpsc::channel();
        let r = Reach::new(move |n| drop(tx.send(n))).unwrap();
        let next = || news.recv_timeout(Duration::from_secs(5)).expect("no news");
        r.sides(vec![Side::Right], vec![Side::Right]);
        let rests = || thread::sleep(Duration::from_millis(250));
        rests();
        let right = i32::from(x) + i32::from(w) - 1;
        let middle = i32::from(y) + i32::from(h) / 2;
        let push = || {
            // SAFETY: only numbers.
            unsafe { SetCursorPos(right - 20, middle).unwrap() };
            rests();
            for _ in 0..60 {
                mouse(MOUSEEVENTF_MOVE, 8, 0, 0);
                thread::sleep(Duration::from_millis(8));
            }
        };
        push();
        let News::Pushed(Side::Right) = next() else { panic!("something else") };

        let said = Arc::new(Mutex::new(vec![]));
        let to = said.clone();
        let hand = Arc::new(Hand::elsewhere(run.handle().clone(), move |m| to.lock().push(m)));
        r.go(Visit { id: "v".into(), hand: hand.clone(), size: (300.0, 200.0), fingers: false });
        rests();
        let before = place_now().unwrap();
        for _ in 0..10 {
            mouse(MOUSEEVENTF_MOVE, 10, 4, 0);
            thread::sleep(Duration::from_millis(5));
        }
        mouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
        mouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
        mouse(MOUSEEVENTF_WHEEL, 0, 0, -120);
        for (k, down) in [(b'A', true), (b'A', false)] {
            key(VIRTUAL_KEY(k.into()), down);
        }
        rests();
        // It has not moved here, and Windows does not know of the button.
        assert_eq!(place_now().unwrap(), before);
        let all: Vec<Msg> = std::mem::take(&mut *said.lock());
        let far = all.iter().filter_map(|m| if let Msg::ScreenMove { x, y, .. } = m { Some((*x, *y)) } else { None }).next_back().unwrap();
        assert!(far.0 > 0.02 && far.1 > 0.5, "{far:?}");
        let buttons: Vec<bool> = all.iter().filter_map(|m| if let Msg::ScreenTouch { button: MouseButton::Left, down, .. } = m { Some(*down) } else { None }).collect();
        assert_eq!(buttons, [true, false]);
        assert!(all.iter().any(|m| matches!(m, Msg::ScreenWheel { dy, .. } if *dy == 1.0 || *dy == -1.0)), "{all:?}");
        assert_eq!(all.iter().filter(|m| matches!(m, Msg::ScreenType { text, .. } if text == "a")).count(), 1, "{all:?}");

        // Pushed back over there, it is here again, and moves here.
        for _ in 0..100 {
            mouse(MOUSEEVENTF_MOVE, -20, 0, 0);
            thread::sleep(Duration::from_millis(2));
        }
        let News::Back(id) = next() else { panic!("something else") };
        assert_eq!(id, "v");
        rests();
        assert_ne!(place_now().unwrap().0, before.0);

        // The key with the logo leads home, and opens nothing. Nobody waits for a device that is slow.
        thread::sleep(ARRIVES);
        push();
        let News::Pushed(Side::Right) = next() else { panic!("something else") };
        r.go(Visit { id: "again".into(), hand: hand.clone(), size: (300.0, 200.0), fingers: false });
        rests();
        key(VK_LWIN, true);
        key(VK_LWIN, false);
        assert!(matches!(next(), News::Back(id) if id == "again"));
        r.go(Visit { id: "late".into(), hand, size: (300.0, 200.0), fingers: false });
        assert!(matches!(next(), News::Back(id) if id == "late"));
        r.sides(vec![], vec![]);
        rests();
    }
}
