//! The field for everything, over whatever program is in front: one shortcut, a few letters, Enter,
//! and one is back where one was. What the letters may mean is in `wishes.rs`.

use anyhow::Context;
use slint::{PhysicalPosition, winit_030::winit::window::WindowAttributes};

use super::*;
use crate::system::shortcut::{self, Shortcut};

/// What the window is drawn with takes much memory. It is given back once nobody has needed it for so long.
const RESTS: Duration = Duration::from_secs(120);
/// So long after somebody wished for something, what goes wrong may be about that.
const LATELY: Duration = Duration::from_secs(12);
/// So far down the screen it is, of all its height.
const DOWN: f32 = 0.2;

#[derive(Default)]
struct Anywhere {
    /// Whether it was wanted the last time. It is tried only once, as another program may have the keys.
    on: Option<bool>,
    keys: Option<Shortcut>,
    main: Weak<MainWindow>,
    tx: Option<UnboundedSender<Input>>,
    window: Option<WishWindow>,
    open: bool,
    /// Only then can it lose the focus.
    focused: bool,
    /// Grows each time it is opened, for what is to happen later.
    round: u32,
    wished: Option<Instant>,
    /// Only a Mac does not go back there by itself.
    #[cfg(target_os = "macos")]
    before: Option<shortcut::Before>,
}

/// What was wished for shows something of this program, so one does not go back to where one was.
fn stays() {
    #[cfg(target_os = "macos")]
    HERE.with_borrow_mut(|h| h.before = None);
}

/// Whether a window of this program comes from it.
fn shows(a: &Action) -> bool {
    matches!(a, Action::PickFiles { .. } | Action::SeeScreen { .. } | Action::SeeCamera { .. } | Action::ShowScreen { .. } | Action::AddMonitor { .. })
}

thread_local! {
    static HERE: RefCell<Anywhere> = RefCell::default();
    static MAKES: Cell<bool> = const { Cell::new(false) };
}

/// How this window is different: no list of windows shows it.
pub(super) fn attributes(a: WindowAttributes) -> WindowAttributes {
    if !MAKES.get() {
        return a;
    }
    #[cfg(windows)]
    let a = {
        use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
        a.with_skip_taskbar(true)
    };
    #[cfg(target_os = "linux")]
    let a = {
        use slint::winit_030::winit::platform::x11::{WindowAttributesExtX11, WindowType};
        a.with_x11_window_type(vec![WindowType::Utility])
    };
    a
}

/// Before the program ends.
pub(super) fn end() {
    HERE.take();
}

/// Follows whether it is wanted.
pub(super) fn set(on: bool, main: &MainWindow, tx: &UnboundedSender<Input>) {
    let name = HERE.with_borrow_mut(|h| {
        if h.on.replace(on) == Some(on) {
            return None;
        }
        h.main = main.as_weak();
        h.tx = Some(tx.clone());
        h.keys = None;
        if on {
            let main = main.as_weak();
            let keys = Shortcut::new(move || drop(main.upgrade_in_event_loop(|w| open(&w))));
            h.keys = keys.inspect_err(|e| tracing::info!("no shortcut to just type: {e:#}")).ok();
        }
        Some(h.keys.as_ref().map_or("", Shortcut::name))
    });
    if let Some(n) = name {
        main.global::<Api>().set_type_keys(n.into());
    }
}

/// Something was wished for a moment ago, from anywhere.
pub(super) fn lately() -> bool {
    HERE.with_borrow(|h| h.wished.is_some_and(|t| t.elapsed() < LATELY))
}

/// Something else is around by now.
pub(super) fn around(s: &mut Screen, new: bool) {
    let w = HERE.with_borrow(|h| h.window.as_ref().filter(|_| new && h.open).map(ComponentHandle::clone_strong));
    if let Some(w) = w {
        s.wish(&w.global::<Api>());
    }
}

/// Or closes it, if it is open: with the same keys.
pub(super) fn open(main: &MainWindow) {
    if HERE.with_borrow(|h| h.open) {
        return close();
    }
    let api = main.global::<Api>();
    // The main window has the same field. And without a device there is nothing to wish for.
    if !api.get_has_device() || (api.get_focused() && main.window().is_visible()) {
        let _ = main.show();
        front(main.window());
        return api.invoke_wish(SharedString::new());
    }
    let w = match HERE.with_borrow(|h| h.window.as_ref().map(ComponentHandle::clone_strong)).map_or_else(|| make(main), Ok) {
        Ok(w) => w,
        Err(e) => return tracing::warn!("there is no window to type into: {e:#}"),
    };
    api.set_wishing(false);
    let theme = w.global::<Theme>();
    theme.set_moves(main.global::<Theme>().get_moves());
    theme.set_strong(main.global::<Theme>().get_strong());
    theme.set_dark(main.global::<Theme>().get_dark());
    SCREEN.with_borrow(|s| dress(&theme, s.lends));
    let round = HERE.with_borrow_mut(|h| {
        (h.open, h.focused, h.round) = (true, false, h.round + 1);
        #[cfg(target_os = "macos")]
        {
            h.before = shortcut::Before::now();
        }
        h.round
    });
    let own = w.global::<Api>();
    own.set_has_device(true);
    own.set_wishing(false);
    w.set_here(false);
    own.invoke_wish(SharedString::new());
    if let Err(e) = w.show() {
        tracing::warn!("there is no window to type into: {e}");
        return close();
    }
    let weak = w.as_weak();
    // Where the monitors are is known only once it is there.
    Timer::single_shot(Duration::from_millis(16), move || {
        let Some(w) = weak.upgrade().filter(|_| HERE.with_borrow(|h| h.open && h.round == round)) else { return };
        tracing::debug!("the field for everything comes");
        size::settle_small(w.window());
        place(&w);
        front(w.window());
        #[cfg(target_os = "linux")]
        w.window().with_winit_window(|w| number(w).map(shortcut::focus));
        w.set_here(true);
        w.invoke_begin();
    });
}

fn make(main: &MainWindow) -> Result<WishWindow> {
    MAKES.set(true);
    let w = WishWindow::new();
    MAKES.set(false);
    let w = w?;
    w.global::<Theme>().set_flat(main.global::<Theme>().get_flat());
    let tx = HERE.with_borrow(|h| h.tx.clone()).context("nobody would hear of it")?;
    let send = Rc::new(move |a: Action| {
        HERE.with_borrow_mut(|h| h.wished = Some(Instant::now()));
        if shows(&a) {
            stays();
        }
        let _ = tx.send(Input::Ui(a));
    });
    let weak = main.as_weak();
    wishes::wire(&w, send, move |_, page, chat| {
        let Some(m) = weak.upgrade() else { return };
        stays();
        let _ = m.show();
        front(m.window());
        let api = m.global::<Api>();
        api.invoke_go(page);
        if let Some(c) = chat {
            api.invoke_select_chat(c.into());
        }
    });
    w.on_gone(close);
    w.window().on_close_requested(|| {
        close();
        slint::CloseRequestResponse::HideWindow
    });
    w.window().on_winit_window_event(|_, e| {
        if let WindowEvent::Focused(on) = e {
            let was = HERE.with_borrow_mut(|h| std::mem::replace(&mut h.focused, *on));
            tracing::debug!("the field for everything {} the keys", if *on { "has" } else { "has not" });
            // Whoever goes elsewhere does not want it any more.
            if was && !on {
                Timer::single_shot(Duration::ZERO, || if !HERE.with_borrow(|h| h.focused) { close() });
            }
        }
        EventResult::Propagate
    });
    HERE.with_borrow_mut(|h| h.window = Some(w.clone_strong()));
    Ok(w)
}

/// In the middle of the monitor that the pointer is on.
fn place(w: &WishWindow) {
    let size = w.window().size();
    let at = shortcut::pointer();
    // With a graphics chip it has round ones of its own, and a shadow.
    #[cfg(windows)]
    if w.global::<Theme>().get_flat() {
        w.window().with_winit_window(crate::system::frame::round);
    }
    #[cfg(target_os = "macos")]
    if !w.global::<Theme>().get_flat() {
        w.window().with_winit_window(crate::system::frame::bare);
    }
    let to = w.window().with_winit_window(|w| {
        let on = |m: &slint::winit_030::winit::monitor::MonitorHandle| {
            let (p, s) = (m.position(), m.size());
            at.is_some_and(|(x, y)| x >= p.x && y >= p.y && x < p.x + s.width as i32 && y < p.y + s.height as i32)
        };
        let m = w.available_monitors().find(on).or_else(|| w.current_monitor()).or_else(|| w.primary_monitor())?;
        let (p, s) = (m.position(), m.size());
        let down = (s.height as f32 * DOWN) as i32;
        Some((p.x + (s.width as i32 - size.width as i32) / 2, p.y + down.min(s.height as i32 - size.height as i32).max(0)))
    });
    if let Some((x, y)) = to.flatten() {
        w.window().set_position(PhysicalPosition::new(x, y));
    }
}

fn close() {
    let (w, round) = HERE.with_borrow_mut(|h| {
        let was = std::mem::replace(&mut h.open, false);
        (h.window.as_ref().filter(|_| was).map(ComponentHandle::clone_strong), h.round)
    });
    let Some(w) = w else { return };
    tracing::debug!("the field for everything goes");
    let api = w.global::<Api>();
    api.set_wishing(false);
    api.invoke_wish_typed(SharedString::new());
    let _ = w.hide();
    // Whoever went elsewhere is where they want to be.
    #[cfg(target_os = "macos")]
    if let Some(b) = HERE.with_borrow_mut(|h| h.before.take().filter(|_| h.focused)) {
        b.back();
    }
    Timer::single_shot(RESTS, move || {
        // Dropped only outside of here, as it may still tell something.
        let old = HERE.with_borrow_mut(|h| if h.open || h.round != round { None } else { h.window.take() });
        drop(old);
    });
}
