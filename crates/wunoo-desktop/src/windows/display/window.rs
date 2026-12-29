//! The window in which the phone is seen. It has a thread of its own, as the player wants one with
//! a queue.
//!
//! The phone draws a pointer, so the one of this computer is not to be seen over the picture. The
//! mouse stays in the window meanwhile, and leaves when it is pushed over an edge, or when somebody
//! goes to another window.

use std::{
    cell::{Cell, RefCell},
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
};

use anyhow::{Context, Result};
use parking_lot::Mutex;
use windows::{
    Foundation::{Size, TypedEventHandler},
    Media::{
        Core::MediaSource,
        Playback::{IMediaPlaybackSource, MediaPlayer, MediaPlayerFailedEventArgs},
    },
    UI::Composition::{Compositor, SpriteVisual},
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
            Gdi::{BLACK_BRUSH, ClientToScreen, GetMonitorInfoW, GetStockObject, HBRUSH, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint, MonitorFromWindow},
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState},
            WinRT::{
                Composition::ICompositorDesktopInterop, CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
                RO_INIT_SINGLETHREADED, RoInitialize,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_F11, VK_F4, VK_SPACE},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, Interface, Ref, h, w},
};
use windows_numerics::{Vector2, Vector3};
use wunoo_core::say;

use super::{
    aim::{Aim, Edge},
    link::Do as Say,
};

/// What somebody did in the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Did {
    /// The mouse went so many dots of the picture.
    By(i32, i32),
    /// Left, right or the middle one, from 0.
    Button(u8, bool),
    /// Whole clicks up, and to the right.
    Wheel(f32, f32),
    /// By its number in the tables of USB.
    Key(u8, bool),
    /// The window is no longer the one that is typed in.
    Left,
}

enum Do {
    /// It is there, but neither to be seen nor heard before somebody has agreed.
    Show(MediaSource),
    /// With this title.
    Reveal(String),
    /// Who is told what is done in it. The pointer is in the upper left corner.
    Hands(mpsc::Sender<Did>),
    Raise,
    /// The picture may have another size.
    Look,
    End,
}

/// It is gone when this is dropped.
pub struct Window {
    tx: Remote,
    thread: Option<JoinHandle<()>>,
}

#[derive(Clone)]
struct Remote(mpsc::Sender<Do>, isize);

/// Something is in the channel.
const NEWS: u32 = WM_APP;
/// What most phones send.
const USUAL: (f32, f32) = (1920.0, 1080.0);
/// Windows says so of what a finger or a pen did, as if it were a mouse.
const TOUCHED: (usize, usize) = (0xffff_ff00, 0xff51_5700);

impl Remote {
    fn tell(&self, what: Do) {
        let _ = self.0.send(what);
        // SAFETY: only a number. If the window is gone, nothing happens.
        let _ = unsafe { PostMessageW(Some(HWND(self.1 as _)), NEWS, WPARAM(0), LPARAM(0)) };
    }
}

impl Window {
    /// `say`: who is told that it was closed, or that the picture broke off.
    pub fn open(say: mpsc::Sender<Say>) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (ready, is_ready) = mpsc::channel();
        let own = tx.clone();
        let thread = thread::Builder::new().name("screen".into()).spawn(move || {
            if let Err(e) = work(own, rx, say, &ready) {
                let _ = ready.send(Err(e));
            }
        })?;
        let at = is_ready.recv().context("the window broke")??;
        Ok(Self { tx: Remote(tx, at), thread: Some(thread) })
    }

    pub fn show(&self, source: MediaSource) {
        self.tx.tell(Do::Show(source));
    }

    pub fn reveal(&self, title: String) {
        self.tx.tell(Do::Reveal(title));
    }

    pub fn hands(&self, to: mpsc::Sender<Did>) {
        self.tx.tell(Do::Hands(to));
    }

    pub fn raise(&self) {
        self.tx.tell(Do::Raise);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.tx.tell(Do::End);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct State {
    rx: mpsc::Receiver<Do>,
    say: mpsc::Sender<Say>,
    player: MediaPlayer,
    visual: SpriteVisual,
    size: Cell<(f32, f32)>,
    to: RefCell<Option<mpsc::Sender<Did>>>,
    aim: RefCell<Aim>,
    /// The mouse is on the phone, and this is where it is brought back to after each move.
    holds: Cell<Option<(i32, i32)>>,
    /// Which buttons are down.
    down: Cell<u8>,
    /// A touchpad turns the wheel by parts, and the phone takes whole clicks.
    turned: Cell<(f32, f32)>,
    /// How it was before it filled the screen.
    before: Cell<Option<WINDOWPLACEMENT>>,
}

/// Where the picture is, in dots of the window.
#[derive(Clone, Copy)]
struct Place {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl State {
    /// As large as it can be.
    fn place(&self, at: HWND) -> Place {
        let mut r = RECT::default();
        // SAFETY: asks for the size of a window of this thread.
        let _ = unsafe { GetClientRect(at, &mut r) };
        let (w, h) = (r.right.max(1) as f32, r.bottom.max(1) as f32);
        let (pw, ph) = self.size.get();
        let by = (w / pw).min(h / ph);
        Place { x: (w - pw * by) / 2.0, y: (h - ph * by) / 2.0, w: pw * by, h: ph * by }
    }

    fn fit(&self, at: HWND) -> windows::core::Result<()> {
        let p = self.place(at);
        self.visual.SetOffset(Vector3 { X: p.x, Y: p.y, Z: 0.0 })?;
        self.visual.SetSize(Vector2 { X: p.w, Y: p.h })?;
        self.player.SetSurfaceSize(Size { Width: p.w, Height: p.h })
    }

    fn news(&self, at: HWND) -> windows::core::Result<()> {
        while let Ok(d) = self.rx.try_recv() {
            match d {
                Do::Show(s) => {
                    self.player.SetIsMuted(true)?;
                    self.player.SetSource(&s)?;
                    self.player.Play()?;
                }
                Do::Reveal(title) => {
                    self.player.SetIsMuted(false)?;
                    // SAFETY: a window of this thread.
                    unsafe {
                        let _ = SetWindowTextW(at, &HSTRING::from(title));
                        SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
                    }
                    self.settle(at);
                    front(at);
                }
                Do::Hands(to) => {
                    *self.aim.borrow_mut() = Aim::new(self.size.get());
                    *self.to.borrow_mut() = Some(to);
                }
                Do::Raise => front(at),
                Do::Look => {
                    let s = self.player.PlaybackSession()?;
                    let size = (s.NaturalVideoWidth()? as f32, s.NaturalVideoHeight()? as f32);
                    if size.0 >= 1.0 && size.1 >= 1.0 && size != self.size.replace(size) {
                        self.aim.borrow_mut().resize(size);
                        self.fit(at)?;
                    }
                }
                Do::End => {
                    self.let_go(at, None);
                    self.player.SetSource(None::<&IMediaPlaybackSource>)?;
                    self.player.Close()?;
                    // SAFETY: a window of this thread. The state stays until all is said about it.
                    unsafe { DestroyWindow(at)? };
                }
            }
        }
        Ok(())
    }

    /// Nearly as large as there is room for, in the shape of the picture, and in the middle of the
    /// monitor where the pointer is.
    fn settle(&self, at: HWND) {
        const OF_IT: f32 = 0.92;
        let mut p = POINT::default();
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut all, mut within) = (RECT::default(), RECT::default());
        // SAFETY: a window of this thread, and places for what is asked.
        unsafe {
            let _ = GetCursorPos(&mut p);
            let known = GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut m).as_bool();
            if !known || GetWindowRect(at, &mut all).and_then(|()| GetClientRect(at, &mut within)).is_err() {
                return;
            }
            let r = m.rcWork;
            // What the frame and the title take.
            let (fw, fh) = (all.right - all.left - within.right, all.bottom - all.top - within.bottom);
            let (w, h) = ((r.right - r.left) as f32 * OF_IT - fw as f32, (r.bottom - r.top) as f32 * OF_IT - fh as f32);
            let (pw, ph) = self.size.get();
            let by = (w / pw).min(h / ph);
            let (w, h) = ((pw * by) as i32 + fw, (ph * by) as i32 + fh);
            let (x, y) = (r.left + (r.right - r.left - w) / 2, r.top + (r.bottom - r.top - h) / 2);
            let _ = SetWindowPos(at, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    fn did(&self, what: Did) {
        if let Some(to) = &*self.to.borrow() {
            let _ = to.send(what);
        }
    }

    fn go(&self, by: (i32, i32)) {
        if by != (0, 0) {
            self.did(Did::By(by.0, by.1));
        }
    }

    /// The mouse is somewhere in the window.
    fn moved(&self, at: HWND, (x, y): (i32, i32)) {
        if self.to.borrow().is_none() {
            return;
        }
        let p = self.place(at);
        let part = ((x as f32 + 0.5 - p.x) / p.w, (y as f32 + 0.5 - p.y) / p.h);
        // SAFETY: only asks, about what is being handled now.
        let (touched, active) = unsafe { (GetMessageExtraInfo().0 as usize & TOUCHED.0 == TOUCHED.1, GetForegroundWindow() == at) };
        if touched {
            // A finger is where it is.
            self.let_go(at, None);
            self.go(self.aim.borrow_mut().to(part));
            return;
        }
        let Some(from) = self.holds.get() else {
            let within = (0.0..=1.0).contains(&part.0) && (0.0..=1.0).contains(&part.1);
            if active && within {
                self.go(self.aim.borrow_mut().to(part));
                self.hold(at, p);
            }
            return;
        };
        if (x, y) == from {
            return;
        }
        // As far on the screen as the pointer of this computer would have gone.
        let by = ((x - from.0) as f32 * self.size.get().0 / p.w, (y - from.1) as f32 * self.size.get().1 / p.h);
        let mut aim = self.aim.borrow_mut();
        self.go(aim.by(by));
        let leaves = aim.leaves().filter(|_| self.down.get() == 0);
        // SAFETY: a window of this thread.
        unsafe { put(at, from) };
        if let Some(edge) = leaves {
            let (x, y) = beyond(p, edge);
            // SAFETY: only asks.
            let there = unsafe { !MonitorFromPoint(on_screen(at, (x, y)), MONITOR_DEFAULTTONULL).is_invalid() };
            if there {
                drop(aim);
                self.let_go(at, Some((x, y)));
            } else {
                aim.stays();
            }
        }
    }

    /// From now on, the mouse is on the phone.
    fn hold(&self, at: HWND, p: Place) {
        let middle = ((p.x + p.w / 2.0) as i32, (p.y + p.h / 2.0) as i32);
        self.holds.set(Some(middle));
        // SAFETY: a window of this thread. What is told to stay in it is let go again.
        unsafe {
            SetCursor(None);
            let a = on_screen(at, (p.x.ceil() as i32, p.y.ceil() as i32));
            let b = on_screen(at, ((p.x + p.w) as i32, (p.y + p.h) as i32));
            let _ = ClipCursor(Some(&RECT { left: a.x, top: a.y, right: b.x, bottom: b.y }));
            put(at, middle);
        }
    }

    /// It is on this computer again, at that place if it is said.
    fn let_go(&self, at: HWND, to: Option<(i32, i32)>) {
        if self.holds.take().is_none() {
            return;
        }
        // SAFETY: a window of this thread.
        unsafe {
            let _ = ClipCursor(None);
            if let Some(to) = to {
                put(at, to);
            }
            SetCursor(LoadCursorW(None, IDC_ARROW).ok());
        }
    }

    fn button(&self, at: HWND, place: (i32, i32), button: u8, down: bool) {
        self.moved(at, place);
        let n = self.down.get();
        self.down.set(if down { n | 1 << button } else { n & !(1 << button) });
        // It goes on being told of the mouse, even when that leaves it.
        // SAFETY: a window of this thread.
        unsafe {
            if down {
                SetCapture(at);
            } else if self.down.get() == 0 {
                let _ = ReleaseCapture();
            }
        }
        self.did(Did::Button(button, down));
    }

    fn turn(&self, up: f32, right: f32) {
        let (u, r) = self.turned.get();
        let (u, r) = (u + up, r + right);
        self.turned.set((u.fract(), r.fract()));
        if (u.trunc(), r.trunc()) != (0.0, 0.0) {
            self.did(Did::Wheel(u.trunc(), r.trunc()));
        }
    }

    /// Fills the screen, or no longer does.
    fn fill(&self, at: HWND) {
        self.let_go(at, None);
        // SAFETY: a window of this thread, and places for what is asked.
        unsafe {
            let style = GetWindowLongPtrW(at, GWL_STYLE) as u32;
            if let Some(b) = self.before.take() {
                SetWindowLongPtrW(at, GWL_STYLE, (style | WS_OVERLAPPEDWINDOW.0) as isize);
                let _ = SetWindowPlacement(at, &b);
                let _ = SetWindowPos(at, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
                return;
            }
            let mut b = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetWindowPlacement(at, &mut b).is_ok() && GetMonitorInfoW(MonitorFromWindow(at, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() {
                self.before.set(Some(b));
                SetWindowLongPtrW(at, GWL_STYLE, (style & !WS_OVERLAPPEDWINDOW.0) as isize);
                let r = m.rcMonitor;
                let _ = SetWindowPos(at, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
            }
        }
    }
}

/// Just outside of the picture.
fn beyond(p: Place, edge: Edge) -> (i32, i32) {
    const OUT: f32 = 12.0;
    let (x, y) = match edge {
        Edge::Left(y) => (p.x - OUT, p.y + p.h * y),
        Edge::Right(y) => (p.x + p.w + OUT, p.y + p.h * y),
        Edge::Above(x) => (p.x + p.w * x, p.y - OUT),
        Edge::Below(x) => (p.x + p.w * x, p.y + p.h + OUT),
    };
    (x as i32, y as i32)
}

fn on_screen(at: HWND, (x, y): (i32, i32)) -> POINT {
    let mut p = POINT { x, y };
    // SAFETY: a window of this thread, and a place for the answer.
    let _ = unsafe { ClientToScreen(at, &mut p) };
    p
}

/// # Safety
/// `at` is a window of this thread.
unsafe fn put(at: HWND, to: (i32, i32)) {
    let p = on_screen(at, to);
    // SAFETY: only moves the pointer.
    let _ = unsafe { SetCursorPos(p.x, p.y) };
}

fn front(at: HWND) {
    // SAFETY: a window of this thread.
    unsafe {
        let _ = ShowWindow(at, if IsIconic(at).as_bool() { SW_RESTORE } else { SW_SHOW });
        let _ = SetForegroundWindow(at);
    }
}

fn work(own: mpsc::Sender<Do>, rx: mpsc::Receiver<Do>, say: mpsc::Sender<Say>, ready: &mpsc::Sender<Result<isize>>) -> Result<()> {
    // SAFETY: a window as Windows wants it to be made, all on this thread. The state is taken away
    // only after the last message.
    unsafe {
        RoInitialize(RO_INIT_SINGLETHREADED)?;
        let how = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
        let _queue = CreateDispatcherQueueController(how).context("no queue")?;
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(on),
            hInstance: module.into(),
            hIcon: LoadIconW(Some(module.into()), windows::core::PCWSTR(1 as _)).unwrap_or_default(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: w!("WunooDisplay"),
            ..Default::default()
        };
        // It is there already if there was one before.
        RegisterClassW(&class);
        let at = CreateWindowExW(
            WINDOW_EX_STYLE(0), class.lpszClassName, w!("Wunoo"), WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT, CW_USEDEFAULT, 1296, 759, None, None, Some(module.into()), None,
        )?;
        let dark = windows::core::BOOL(1);
        let _ = DwmSetWindowAttribute(at, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), size_of_val(&dark) as u32);
        let compositor = Compositor::new().context("no compositor")?;
        let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(at, false).context("no place for the picture")?;
        // Some editions of Windows come without it.
        let player = MediaPlayer::new().with_context(|| say!("Windows has no player for video. The Media Feature Pack brings it"))?;
        player.SetRealTimePlayback(true)?;
        player.SetAutoPlay(true)?;
        player.CommandManager()?.SetIsEnabled(false)?;
        let broken = Arc::new(Mutex::new(say.clone()));
        player.MediaFailed(&TypedEventHandler::new(move |_, a: Ref<MediaPlayerFailedEventArgs>| {
            let a = a.ok()?;
            tracing::info!("the picture of the phone broke off: {:?}, {:?}", a.Error(), a.ExtendedErrorCode());
            let _ = broken.lock().send(Say::Broken);
            Ok(())
        }))?;
        let resized = Mutex::new(Remote(own, at.0 as isize));
        player.PlaybackSession()?.NaturalVideoSizeChanged(&TypedEventHandler::new(move |_, _| {
            resized.lock().tell(Do::Look);
            Ok(())
        }))?;
        let visual = compositor.CreateSpriteVisual()?;
        visual.SetComment(h!("the phone"))?;
        let surface = player.GetSurface(&compositor)?;
        visual.SetBrush(&compositor.CreateSurfaceBrushWithSurface(&surface.CompositionSurface()?)?)?;
        target.SetRoot(&visual)?;
        let state = Box::new(State {
            rx, say, player, visual,
            size: Cell::new(USUAL), to: RefCell::default(), aim: RefCell::new(Aim::new(USUAL)),
            holds: Cell::default(), down: Cell::default(), turned: Cell::default(), before: Cell::default(),
        });
        state.fit(at)?;
        SetWindowLongPtrW(at, GWLP_USERDATA, &raw const *state as isize);
        let _ = ready.send(Ok(at.0 as isize));
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        SetThreadExecutionState(ES_CONTINUOUS);
        drop(state);
    }
    Ok(())
}

unsafe extern "system" fn on(at: HWND, what: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: what is there was put there by `work`, and stays as long as the window. Before that
    // it is nothing.
    let state = unsafe { (GetWindowLongPtrW(at, GWLP_USERDATA) as *const State).as_ref() };
    // SAFETY: what Windows wants to be done with all that is not done here.
    let usual = || unsafe { DefWindowProcW(at, what, wp, lp) };
    let Some(s) = state else { return usual() };
    let place = (i32::from(lp.0 as u16 as i16), i32::from((lp.0 >> 16) as u16 as i16));
    let clicks = f32::from((wp.0 >> 16) as u16 as i16) / 120.0;
    match what {
        NEWS => {
            if let Err(e) = s.news(at) {
                tracing::warn!("the window of a phone: {e}");
            }
        }
        WM_SIZE => {
            s.let_go(at, None);
            let _ = s.fit(at);
        }
        WM_MOVE => s.let_go(at, None),
        WM_MOUSEMOVE => s.moved(at, place),
        WM_SETCURSOR if s.holds.get().is_some() => {
            // SAFETY: there is none over the picture, as the phone has one.
            unsafe { SetCursor(None) };
            return LRESULT(1);
        }
        WM_LBUTTONDOWN => s.button(at, place, 0, true),
        WM_LBUTTONUP => s.button(at, place, 0, false),
        WM_RBUTTONDOWN => s.button(at, place, 1, true),
        WM_RBUTTONUP => s.button(at, place, 1, false),
        WM_MBUTTONDOWN => s.button(at, place, 2, true),
        WM_MBUTTONUP => s.button(at, place, 2, false),
        WM_MOUSEWHEEL => s.turn(clicks, 0.0),
        WM_MOUSEHWHEEL => s.turn(0.0, clicks),
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
            let down = matches!(what, WM_KEYDOWN | WM_SYSKEYDOWN);
            let is = |k: u16| wp.0 == usize::from(k);
            // It says a key that is held again and again, and the phone does that itself.
            let again = down && lp.0 & 1 << 30 != 0;
            if is(VK_F11.0) {
                if down && !again {
                    s.fill(at);
                }
                return LRESULT(0);
            }
            // With Alt they belong to the window.
            if what == WM_SYSKEYDOWN && (is(VK_F4.0) || is(VK_SPACE.0)) {
                return usual();
            }
            if let Some(k) = number((lp.0 >> 16) as u8, lp.0 & 1 << 24 != 0).filter(|_| !again) {
                s.did(Did::Key(k, down));
            }
        }
        WM_KILLFOCUS => {
            s.let_go(at, None);
            s.down.set(0);
            s.did(Did::Left);
        }
        // It goes once the phone knows.
        WM_CLOSE => drop(s.say.send(Say::Closed)),
        WM_DESTROY => {
            // SAFETY: ends the loop of this thread. After this nobody looks at the state.
            unsafe {
                SetWindowLongPtrW(at, GWLP_USERDATA, 0);
                PostQuitMessage(0);
            }
        }
        _ => return usual(),
    }
    LRESULT(0)
}

/// A key by the number that USB has for it. Windows has those of the first keyboards. The one with
/// its logo stays with Windows, so that there is always a way out.
fn number(key: u8, further: bool) -> Option<u8> {
    const USUAL: [u8; 0x58] = [
        0x29, 0x1e, 0x1f, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2d, 0x2e, 0x2a, 0x2b, // Escape, the numbers, Tab
        0x14, 0x1a, 0x08, 0x15, 0x17, 0x1c, 0x18, 0x0c, 0x12, 0x13, 0x2f, 0x30, 0x28, 0xe0, // Q to Enter, left Ctrl
        0x04, 0x16, 0x07, 0x09, 0x0a, 0x0b, 0x0d, 0x0e, 0x0f, 0x33, 0x34, 0x35, 0xe1, 0x31, // A to the backslash
        0x1d, 0x1b, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xe5, 0x55, 0xe2, 0x2c, // Z to Space
        0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40, 0x41, 0x42, 0x43, 0x48, 0x47, // Caps Lock, F1 to F10, Pause, Scroll Lock
        0x5f, 0x60, 0x61, 0x56, 0x5c, 0x5d, 0x5e, 0x57, 0x59, 0x5a, 0x5b, 0x62, 0x63, 0, 0, 0x64, 0x44, 0x45, // the numbers apart, F11 and F12
    ];
    const FURTHER: [(u8, u8); 17] = [
        (0x1c, 0x58), (0x1d, 0xe4), (0x35, 0x54), (0x38, 0xe6), (0x47, 0x4a), (0x48, 0x52), (0x49, 0x4b), (0x4b, 0x50), (0x4d, 0x4f), (0x4f, 0x4d),
        (0x50, 0x51), (0x51, 0x4e), (0x52, 0x49), (0x53, 0x4c), (0x37, 0x46), (0x45, 0x53), (0x5d, 0x65),
    ];
    if further {
        return FURTHER.iter().find(|f| f.0 == key).map(|f| f.1);
    }
    USUAL.get(usize::from(key).checked_sub(1)?).copied().filter(|k| *k != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_done_in_it_arrives_in_its_order() {
        let _mouse = crate::system::MOUSE.lock();
        let (say, _said) = mpsc::channel();
        let w = Window::open(say).unwrap();
        w.reveal("A phone".into());
        let (tx, rx) = mpsc::channel();
        w.hands(tx);
        let at = 300 << 16 | 400;
        for (what, wp, lp) in [
            (WM_MOUSEMOVE, 0, at), (WM_LBUTTONDOWN, 1, at), (WM_LBUTTONUP, 0, at), (WM_KEYDOWN, 0x41, 0x1e << 16), (WM_KEYDOWN, 0x41, 1 << 30 | 0x1e << 16),
            (WM_KEYUP, 0x41, 3 << 30 | 0x1e << 16),
        ] {
            // SAFETY: only numbers, to a window of this program.
            unsafe { PostMessageW(Some(HWND(w.tx.1 as _)), what, WPARAM(wp), LPARAM(lp)).unwrap() };
        }
        let mut seen = vec![];
        while seen.len() < 4 {
            match rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap() {
                // Others may come to the front meanwhile, and the pointer may be anywhere.
                Did::By(..) | Did::Left => {}
                d => seen.push(d),
            }
        }
        assert_eq!(seen, [Did::Button(0, true), Did::Button(0, false), Did::Key(4, true), Did::Key(4, false)]);
        // It goes at once when nobody needs it.
        drop(w);
        assert!(rx.try_iter().all(|d| matches!(d, Did::By(..) | Did::Left)));
    }

    #[test]
    fn keys_have_the_numbers_of_usb() {
        for (key, further, is) in [
            (0x01, false, Some(0x29)), (0x1e, false, Some(0x04)), (0x39, false, Some(0x2c)), (0x3b, false, Some(0x3a)), (0x44, false, Some(0x43)),
            (0x58, false, Some(0x45)), (0x45, true, Some(0x53)), (0x45, false, Some(0x48)), (0x52, false, Some(0x62)), (0x56, false, Some(0x64)), (0x2b, false, Some(0x31)),
            (0x48, true, Some(0x52)), (0x4d, true, Some(0x4f)), (0x38, true, Some(0xe6)), (0x5b, true, None), (0, false, None),
        ] {
            assert_eq!(number(key, further), is, "{key:#x}");
        }
    }
}
