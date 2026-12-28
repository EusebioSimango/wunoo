//! The window with the picture. It has a thread of its own, as the player wants one with a queue.

use std::{
    cell::Cell,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use windows::{
    Foundation::{Size, TypedEventHandler},
    Media::{
        Core::MediaSource,
        Playback::{MediaPlayer, MediaPlayerFailedEventArgs},
    },
    UI::Composition::{Compositor, SpriteVisual},
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH},
        System::{
            LibraryLoader::GetModuleHandleW,
            WinRT::{
                Composition::ICompositorDesktopInterop, CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
                RO_INIT_SINGLETHREADED, RoInitialize,
            },
        },
        UI::{HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext}, WindowsAndMessaging::*},
    },
    core::{Interface, Ref, h, w},
};
use windows_numerics::{Vector2, Vector3};
use wunoo_core::{Msg, proto::MouseButton};

use crate::report::{lock, write};

/// What somebody did in the window.
pub enum Did {
    Mouse(Msg),
    /// By its number in the tables of USB.
    Key(u8, bool),
    /// The window is no longer the one that is typed in.
    Left,
}

type To = Arc<Mutex<Option<mpsc::Sender<Did>>>>;

enum Do {
    Show(MediaSource, (u32, u32)),
    Clear,
}

#[derive(Clone)]
pub struct Window {
    tx: mpsc::Sender<Do>,
    at: isize,
    to: To,
    player: MediaPlayer,
}

/// Something is in the channel.
const NEWS: u32 = WM_APP;

impl Window {
    pub fn open() -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (ready, is_ready) = mpsc::channel();
        let to = To::default();
        let t = to.clone();
        thread::Builder::new().name("window".into()).spawn(move || {
            // The state has to be there as long as the window, and that is until the end.
            if let Err(e) = work(rx, t, &ready) {
                let _ = ready.send(Err(e));
            }
        })?;
        let (at, player) = is_ready.recv().context("it broke")??;
        Ok(Self { tx, at, to, player })
    }

    pub fn show(&self, source: MediaSource, size: (u32, u32), hands: Option<mpsc::Sender<Did>>) {
        if let Some(h) = hands {
            self.hands(h);
        }
        self.tell(Do::Show(source, size));
    }

    pub fn clear(&self) {
        self.no_hands();
        self.tell(Do::Clear);
    }

    /// Who is told what is done in it.
    pub fn hands(&self, to: mpsc::Sender<Did>) {
        *lock(&self.to) = Some(to);
    }

    pub fn no_hands(&self) {
        *lock(&self.to) = None;
    }

    /// How far the player is.
    pub fn now(&self) -> Duration {
        let at = self.player.PlaybackSession().and_then(|s| s.Position()).map_or(0, |p| p.Duration);
        Duration::from_nanos(at.max(0) as u64 * 100)
    }

    pub fn at(&self) -> HWND {
        HWND(self.at as _)
    }

    fn tell(&self, what: Do) {
        let _ = self.tx.send(what);
        // SAFETY: only a number, to a window of this program.
        let _ = unsafe { PostMessageW(Some(self.at()), NEWS, WPARAM(0), LPARAM(0)) };
    }
}

struct State {
    rx: mpsc::Receiver<Do>,
    to: To,
    player: MediaPlayer,
    visual: SpriteVisual,
    size: Cell<(u32, u32)>,
}

impl State {
    /// Where the picture is in the window: as large as it can be.
    fn place(&self, at: HWND) -> (f32, f32, f32, f32) {
        let mut r = RECT::default();
        // SAFETY: asks for the size of a window that is there.
        let _ = unsafe { GetClientRect(at, &mut r) };
        let (w, h) = (r.right.max(1) as f32, r.bottom.max(1) as f32);
        let (pw, ph) = (self.size.get().0 as f32, self.size.get().1 as f32);
        let by = (w / pw).min(h / ph);
        let (iw, ih) = (pw * by, ph * by);
        ((w - iw) / 2.0, (h - ih) / 2.0, iw, ih)
    }

    fn fit(&self, at: HWND) -> windows::core::Result<()> {
        let (x, y, w, h) = self.place(at);
        self.visual.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.visual.SetSize(Vector2 { X: w, Y: h })?;
        self.player.SetSurfaceSize(Size { Width: w, Height: h })
    }

    fn news(&self, at: HWND) -> windows::core::Result<()> {
        for d in self.rx.try_iter() {
            match d {
                Do::Show(s, size) => {
                    self.size.set(size);
                    self.fit(at)?;
                    self.player.SetSource(&s)?;
                    self.player.Play()?;
                    // SAFETY: a window of this thread.
                    unsafe {
                        let _ = ShowWindow(at, SW_SHOWNORMAL);
                        let _ = SetForegroundWindow(at);
                    }
                }
                Do::Clear => self.player.SetSource(None::<&windows::Media::Playback::IMediaPlaybackSource>)?,
            }
        }
        Ok(())
    }

    fn did(&self, what: Did) {
        if let Some(to) = &*lock(&self.to) {
            let _ = to.send(what);
        }
    }

    /// Dots of the window, as a part of the picture.
    fn part(&self, at: HWND, x: i32, y: i32) -> (f32, f32) {
        let (px, py, w, h) = self.place(at);
        ((x as f32 - px) / w, (y as f32 - py) / h)
    }
}

fn work(rx: mpsc::Receiver<Do>, to: To, ready: &mpsc::Sender<Result<(isize, MediaPlayer)>>) -> Result<()> {
    // SAFETY: a window as Windows wants it to be made, all on this thread. The state is never
    // taken away, so the window can always look at it.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        RoInitialize(RO_INIT_SINGLETHREADED)?;
        let how = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
        let _queue = CreateDispatcherQueueController(how).context("no queue")?;
        let own = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(on),
            hInstance: own.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: w!("WunooDexTest"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let at = CreateWindowExW(
            WINDOW_EX_STYLE(0), class.lpszClassName, w!("Wunoo test: the phone is seen here"), WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT, CW_USEDEFAULT, 1296, 760, None, None, Some(own.into()), None,
        )?;
        let compositor = Compositor::new().context("no compositor")?;
        let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(at, false).context("no place for the picture")?;
        let player = MediaPlayer::new().context("no player. Is this a Windows without the Media Feature Pack?")?;
        player.SetRealTimePlayback(true)?;
        player.SetAutoPlay(true)?;
        player.MediaOpened(&TypedEventHandler::new(|_, _| {
            write("the player has opened it");
            Ok(())
        }))?;
        player.MediaFailed(&TypedEventHandler::new(|_, a: Ref<MediaPlayerFailedEventArgs>| {
            let a = a.ok()?;
            write(&format!("the player has failed: {:?}, {:?}, {:?}", a.Error(), a.ExtendedErrorCode(), a.ErrorMessage()));
            Ok(())
        }))?;
        player.CommandManager()?.SetIsEnabled(false)?;
        let visual = compositor.CreateSpriteVisual()?;
        visual.SetComment(h!("the phone"))?;
        let surface = player.GetSurface(&compositor)?;
        visual.SetBrush(&compositor.CreateSurfaceBrushWithSurface(&surface.CompositionSurface()?)?)?;
        target.SetRoot(&visual)?;
        let same = player.clone();
        let state = State { rx, to, player, visual, size: Cell::new((1920, 1080)) };
        state.fit(at)?;
        SetWindowLongPtrW(at, GWLP_USERDATA, Box::into_raw(Box::new(state)) as isize);
        let _ = ShowWindow(at, SW_SHOWNOACTIVATE);
        let _ = ready.send(Ok((at.0 as isize, same)));
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    Ok(())
}

unsafe extern "system" fn on(at: HWND, what: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: what is there was put there by `work`, and stays. Before that it is nothing.
    let state = unsafe { (GetWindowLongPtrW(at, GWLP_USERDATA) as *const State).as_ref() };
    // SAFETY: what Windows wants to be done with all that is not done here.
    let usual = || unsafe { DefWindowProcW(at, what, wp, lp) };
    let Some(s) = state else { return usual() };
    let (x, y) = (i32::from(lp.0 as u16 as i16), i32::from((lp.0 >> 16) as u16 as i16));
    let touch = |button, down| {
        let (x, y) = s.part(at, x, y);
        s.did(Did::Mouse(Msg::ScreenTouch { x, y, button, down }));
    };
    let turn = |dx, dy| s.did(Did::Mouse(Msg::ScreenWheel { dx, dy }));
    let clicks = f32::from((wp.0 >> 16) as u16 as i16) / 120.0;
    match what {
        NEWS => {
            if let Err(e) = s.news(at) {
                write(&format!("the window: {e}"));
            }
        }
        WM_SIZE => {
            let _ = s.fit(at);
        }
        WM_MOUSEMOVE => {
            let (x, y) = s.part(at, x, y);
            s.did(Did::Mouse(Msg::ScreenMove { x, y }));
        }
        WM_LBUTTONDOWN => touch(MouseButton::Left, true),
        WM_LBUTTONUP => touch(MouseButton::Left, false),
        WM_RBUTTONDOWN => touch(MouseButton::Right, true),
        WM_RBUTTONUP => touch(MouseButton::Right, false),
        WM_MOUSEWHEEL => turn(0.0, clicks),
        WM_MOUSEHWHEEL => turn(-clicks, 0.0),
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
            let down = matches!(what, WM_KEYDOWN | WM_SYSKEYDOWN);
            // It says a key that is held again and again, and the phone does that itself.
            let again = down && lp.0 & 1 << 30 != 0;
            if let Some(k) = number((lp.0 >> 16) as u8, lp.0 & 1 << 24 != 0).filter(|_| !again) {
                s.did(Did::Key(k, down));
            }
            if matches!(what, WM_SYSKEYDOWN | WM_SYSKEYUP) {
                return usual();
            }
        }
        WM_KILLFOCUS => s.did(Did::Left),
        // The test is not over with it, and the next picture brings it back.
        WM_CLOSE => {
            write("the window was closed");
            // SAFETY: a window of this thread.
            let _ = unsafe { ShowWindow(at, SW_MINIMIZE) };
        }
        _ => return usual(),
    }
    LRESULT(0)
}

/// A key by the number that USB has for it. Windows has those of the first keyboards.
pub fn number(key: u8, further: bool) -> Option<u8> {
    const USUAL: [u8; 0x39] = [
        0x29, 0x1e, 0x1f, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2d, 0x2e, 0x2a, 0x2b, // Escape, the numbers, Tab
        0x14, 0x1a, 0x08, 0x15, 0x17, 0x1c, 0x18, 0x0c, 0x12, 0x13, 0x2f, 0x30, 0x28, 0xe0, // Q to Enter, left Ctrl
        0x04, 0x16, 0x07, 0x09, 0x0a, 0x0b, 0x0d, 0x0e, 0x0f, 0x33, 0x34, 0x35, 0xe1, 0x31, // A to the backslash
        0x1d, 0x1b, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xe5, 0x55, 0xe2, 0x2c, // Z to Space
    ];
    const FURTHER: [(u8, u8); 15] = [
        (0x1c, 0x58), (0x1d, 0xe4), (0x35, 0x54), (0x38, 0xe6), (0x47, 0x4a), (0x48, 0x52), (0x49, 0x4b), (0x4b, 0x50), (0x4d, 0x4f), (0x4f, 0x4d),
        (0x50, 0x51), (0x51, 0x4e), (0x52, 0x49), (0x53, 0x4c), (0x5b, 0xe3),
    ];
    if further {
        return FURTHER.iter().find(|f| f.0 == key).map(|f| f.1);
    }
    USUAL.get(usize::from(key).checked_sub(1)?).copied()
}
