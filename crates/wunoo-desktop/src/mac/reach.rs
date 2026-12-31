//! One pointer for all devices: pushed over an edge of this screen it goes on to the device that lies
//! there, and mouse and keyboard go with it. What counts as a push is in `beside.rs`.
//!
//! The Mac shows this thread the movements of the mouse while a device lies beside this screen and is
//! within reach. While the pointer is away, it asks this thread about all that mouse and keyboard do, and
//! no program gets to see it. The user has to allow that in the settings first, the same as for others
//! who use this Mac.
//!
//! While somebody types a password, the Mac shows the keys to nobody. So the pointer stays here then.

use std::{
    cell::RefCell,
    ffi::{CStr, c_char, c_int, c_void},
    ptr::NonNull,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use block2::RcBlock;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSBackingStoreType, NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace, NSImage, NSScreenSaverWindowLevel, NSWindow, NSWindowCollectionBehavior,
    NSWindowStyleMask,
};
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, CGPoint, kCFRunLoopDefaultMode};
use objc2_core_graphics::*;
use objc2_foundation::{NSNumber, NSPoint, NSRect, NSSize, NSString, ns_string};
use wunoo_core::MouseButton;

use super::{input::{all, is_trusted, trust}, keyboard::Keyboard, keys, on_main};
pub use crate::beside::{May, News, Visit};
use crate::{
    beside::{ARRIVES, Do, Edge, PATIENCE, Push, RESTS, Room, Trip, USUAL},
    film::Area,
    input::PULL_STEP,
    mark::{draw, place},
    side::Side,
};

/// So often it is looked whether the user has allowed it meanwhile, and which monitors there are.
const LOOKS: Duration = Duration::from_secs(2);

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

/// Has a thread of its own.
pub struct Reach {
    to: mpsc::Sender<Do>,
    /// Where that thread waits.
    at: Loop,
}

struct Loop(CFRetained<CFRunLoop>);
// SAFETY: others may wake it up and give it something to do, which the Mac has it for.
unsafe impl Send for Loop {}
unsafe impl Sync for Loop {}

impl Loop {
    fn wake(&self) {
        let stops = RcBlock::new(|| {
            if let Some(l) = CFRunLoop::current() {
                l.stop();
            }
        });
        // SAFETY: it keeps what it is given, and that belongs to nobody. A name of the Mac.
        unsafe { self.0.perform_block(kCFRunLoopDefaultMode.map(|m| m.as_ref()), Some(&stops)) };
        self.0.wake_up();
    }
}

impl Reach {
    pub fn new(news: impl Fn(News) + Send + 'static) -> Result<Self> {
        let (to, rx) = mpsc::channel();
        let (tx, at) = mpsc::channel();
        thread::Builder::new().name("reach".into()).spawn(move || {
            let Some(l) = CFRunLoop::current() else { return };
            let _ = tx.send(Loop(l));
            keys::learn();
            WORK.set(Some(Work::new(Box::new(news))));
            run(&rx);
            with(Work::come_back);
            WORK.set(None);
        })?;
        Ok(Self { to, at: at.recv().context("that thread has ended")? })
    }

    fn tell(&self, what: Do) {
        if self.to.send(what).is_ok() {
            self.at.wake();
        }
    }

    /// `all`: where devices lie. `now`: those of them that are within reach.
    pub fn sides(&self, all: Vec<Side>, now: Vec<Side>) {
        self.tell(Do::Sides(all, now));
    }

    /// The Mac shows where the user can allow it.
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

impl Drop for Reach {
    fn drop(&mut self) {
        // It notices that nobody is there any more once it looks.
        self.to = mpsc::channel().0;
        self.at.wake();
    }
}

fn run(rx: &mpsc::Receiver<Do>) {
    loop {
        let wait = with(|w| w.wait()).unwrap_or(LOOKS);
        if with(|w| w.taps.is_empty()) == Some(false) {
            // SAFETY: a name of the Mac.
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, wait.as_secs_f64(), true);
        } else {
            // There is nothing that the Mac could tell.
            match rx.recv_timeout(wait) {
                Ok(d) => _ = with(|w| w.act(d)),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        loop {
            match rx.try_recv() {
                Ok(d) => _ = with(|w| w.act(d)),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        with(Work::due);
    }
}

thread_local! {
    /// The Mac gives nothing to those that it shows mouse and keyboard to but a number.
    static WORK: RefCell<Option<Work>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Work) -> T) -> Option<T> {
    WORK.with(|w| w.try_borrow_mut().ok()?.as_mut().map(f))
}

struct Away {
    trip: Trip,
    keyboard: Keyboard,
    /// Keys that went down here before. Programs have to see them go up.
    here: Vec<u16>,
    /// Where the pointer rests meanwhile.
    rests: CGPoint,
}

struct Work {
    news: Box<dyn Fn(News)>,
    sides: Vec<Side>,
    edges: Vec<Edge>,
    looked: Instant,
    may: Option<May>,
    begun: Instant,
    push: Push,
    /// The last push, after which the mark goes away.
    rests: Option<Instant>,
    /// The device there was asked, then.
    pushed: Option<(Edge, f32, Instant)>,
    /// Where the pointer was last.
    at: Option<(i32, i32)>,
    away: Option<Away>,
    /// When it came back last.
    back: Option<Instant>,
    /// How much of the mark is to be seen, and where.
    shows: Option<(Edge, f32, f32)>,
    taps: Vec<Tap>,
}

impl Work {
    fn new(news: Box<dyn Fn(News)>) -> Self {
        let now = Instant::now();
        Self {
            news, sides: vec![], edges: vec![], looked: now, may: None, begun: now, push: Push::default(), rests: None, pushed: None, at: None, away: None, back: None,
            shows: None, taps: vec![],
        }
    }

    /// Until there may be something to do that nobody tells of.
    fn wait(&self) -> Duration {
        let mark = self.rests.map(|t| t + Duration::from_millis(RESTS.into()));
        let answer = self.pushed.map(|p| p.2 + PATIENCE);
        let looks = (!self.sides.is_empty()).then_some(self.looked + LOOKS);
        [mark, answer, looks].into_iter().flatten().min().map_or(Duration::from_secs(3600), |t| t.saturating_duration_since(Instant::now()))
    }

    fn due(&mut self) {
        if self.rests.is_some_and(|t| t.elapsed().as_millis() >= RESTS.into()) {
            self.rests = None;
            if self.pushed.is_none() && self.away.is_none() {
                self.show(None);
            }
        }
        if self.pushed.is_some_and(|p| p.2.elapsed() >= PATIENCE) {
            self.pushed = None;
            if self.away.is_none() {
                self.show(None);
            }
        }
        if self.looked.elapsed() >= LOOKS {
            self.watch();
        }
    }

    fn act(&mut self, what: Do) {
        match what {
            Do::Sides(_, now) => {
                self.sides = now;
                self.watch();
            }
            Do::Ask => {
                if !is_trusted() {
                    trust();
                    self.say(May::Asking);
                }
            }
            Do::Go(v) => {
                if let Err(e) = self.go(v) {
                    tracing::warn!("the pointer cannot go over: {e:#}");
                    self.come_back();
                }
            }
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
    }

    fn say(&mut self, may: May) {
        if self.may.replace(may) != Some(may) {
            (self.news)(News::May(may));
        }
    }

    fn watch(&mut self) {
        self.looked = Instant::now();
        if self.sides.is_empty() {
            self.edges.clear();
        } else if is_trusted() {
            self.say(May::Yes);
            let rooms = rooms();
            self.edges = self.sides.iter().flat_map(|s| Edge::all(&rooms, *s)).collect();
        } else {
            self.edges.clear();
            self.come_back();
            if self.may != Some(May::Asking) {
                self.say(May::Asks);
            }
        }
        if self.away.is_none() {
            self.listen();
        }
    }

    /// What the Mac is to show, as long as the pointer is here.
    fn listen(&mut self) {
        if self.edges.is_empty() {
            self.taps.clear();
        } else if self.taps.len() != 1 {
            let moves = [CGEventType::MouseMoved, CGEventType::LeftMouseDragged];
            self.taps = Tap::new(&moves, CGEventTapOptions::ListenOnly, on_move).into_iter().collect();
            if self.taps.is_empty() {
                tracing::warn!("the pointer stays on this computer: the Mac does not show where it goes");
            }
        }
    }

    fn show(&mut self, what: Option<(Edge, f32, f32)>) {
        if what.is_none() && self.pushed.is_none() {
            self.push.rests();
        }
        if self.shows == what {
            return;
        }
        self.shows = what;
        let mark = what.map(|(e, along, part)| (e.side, e.end(along), e.room.dots, part));
        on_main(move |m| {
            if let Err(e) = Mark::show(m, mark) {
                tracing::debug!("no mark at the edge: {e:#}");
            }
        });
    }

    /// `by`: how far the mouse went, also where the pointer could not go any further.
    fn moved(&mut self, to: CGPoint, by: (f64, f64)) {
        let now = (to.x as i32, to.y as i32);
        let from = self.at.replace(now).unwrap_or(now);
        if self.away.is_some() || self.pushed.is_some() {
            return;
        }
        // Past the edge, the pointer has gone less far than the mouse.
        let to = (from.0 + by.0.round() as i32, from.1 + by.1.round() as i32);
        let Some((e, over)) = self.edges.iter().find_map(|e| Some((*e, e.beyond(from, to)?))) else { return };
        let held = [CGMouseButton::Left, CGMouseButton::Right, CGMouseButton::Center].into_iter().any(|b| CGEventSource::button_state(CGEventSourceStateID::CombinedSessionState, b));
        if self.back.is_some_and(|t| t.elapsed() < ARRIVES) || held {
            self.push = Push::default();
            return;
        }
        let far = (over as f32 / e.room.dots, e.side.over(by.0 as f32, by.1 as f32).1 / e.room.dots);
        let meant = self.push.on(self.begun.elapsed().as_millis() as u32, far);
        let along = e.along(from.0, from.1);
        // SAFETY: only asks.
        if meant && unsafe { IsSecureEventInputEnabled() } != 0 {
            tracing::debug!("somebody types a password, so the keys stay here");
            self.push = Push::default();
            return;
        }
        self.show(Some((e, along, if meant { 1.0 } else { self.push.shown() })));
        if meant {
            self.pushed = Some((e, along, Instant::now()));
            (self.news)(News::Pushed(e.side));
        } else {
            self.rests = Some(Instant::now());
        }
    }

    fn go(&mut self, visit: Visit) -> Result<()> {
        let Some((edge, along, _)) = self.pushed.take() else {
            self.show(None);
            // Whoever pushed has waited long enough, or was needed here.
            (self.news)(News::Back(visit.id));
            return Ok(());
        };
        self.come_back();
        // It may have become another one.
        keys::learn();
        let state = CGEventSourceStateID::CombinedSessionState;
        let here = (0..128).filter(|k| CGEventSource::key_state(state, *k)).collect();
        let keyboard = Keyboard::new(CGEventSource::flags_state(state));
        let (x, y) = edge.end(along);
        let rests = CGPoint { x: x.into(), y: y.into() };
        // From here on `come_back` has to undo it.
        self.away = Some(Away { trip: Trip::start(visit, edge, along), keyboard, here, rests });
        self.show(Some((edge, along, 1.0)));
        const ALL: [CGEventType; 14] = [
            CGEventType::MouseMoved, CGEventType::LeftMouseDragged, CGEventType::RightMouseDragged, CGEventType::OtherMouseDragged, CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp, CGEventType::RightMouseDown, CGEventType::RightMouseUp, CGEventType::OtherMouseDown, CGEventType::OtherMouseUp,
            CGEventType::ScrollWheel, CGEventType::KeyDown, CGEventType::KeyUp, CGEventType::FlagsChanged,
        ];
        self.taps = vec![Tap::new(&ALL, CGEventTapOptions::Default, on_any).context("the Mac does not let go of mouse and keyboard")?];
        unseen(true);
        stay(rests);
        tracing::debug!(side = ?edge.side, "the pointer goes over");
        Ok(())
    }

    fn come_back(&mut self) {
        let Some(a) = self.away.take() else { return };
        tracing::debug!("the pointer is back");
        self.back = Some(Instant::now());
        self.show(None);
        let (x, y) = a.trip.end();
        CGWarpMouseCursorPosition(CGPoint { x: x.into(), y: y.into() });
        // Without that the mouse would do nothing for a moment.
        CGAssociateMouseAndMouseCursorPosition(true);
        unseen(false);
        self.at = Some((x, y));
        // The one that is at work now may be among these.
        let old = std::mem::take(&mut self.taps);
        self.listen();
        drop(old);
        (self.news)(News::Back(a.trip.visit.id));
    }

    /// Whether programs here may not see it.
    fn any(&mut self, what: CGEventType, e: &CGEvent) -> bool {
        let Some(a) = &mut self.away else { return false };
        let e = Some(e);
        let much = |f| CGEvent::double_value_field(e, f);
        let number = |f| CGEvent::integer_value_field(e, f);
        let flags = CGEvent::flags(e);
        match what {
            CGEventType::MouseMoved | CGEventType::LeftMouseDragged | CGEventType::RightMouseDragged | CGEventType::OtherMouseDragged => {
                let to = CGEvent::location(e);
                if (to.x - a.rests.x).abs() > 1.0 || (to.y - a.rests.y).abs() > 1.0 {
                    // Something here has moved it.
                    stay(a.rests);
                }
                if a.trip.by(much(CGEventField::MouseEventDeltaX) as f32, much(CGEventField::MouseEventDeltaY) as f32) {
                    self.come_back();
                }
            }
            CGEventType::ScrollWheel => {
                let (x, y) = if number(CGEventField::ScrollWheelEventIsContinuous) != 0 {
                    let of = |f| much(f) as f32 / PULL_STEP;
                    (of(CGEventField::ScrollWheelEventPointDeltaAxis2), of(CGEventField::ScrollWheelEventPointDeltaAxis1))
                } else {
                    (much(CGEventField::ScrollWheelEventFixedPtDeltaAxis2) as f32, much(CGEventField::ScrollWheelEventFixedPtDeltaAxis1) as f32)
                };
                a.keyboard.used();
                a.trip.turn(-x, -y, a.keyboard.held());
            }
            CGEventType::KeyDown | CGEventType::KeyUp | CGEventType::FlagsChanged => {
                let key = number(CGEventField::KeyboardEventKeycode) as u16;
                let does = match what {
                    CGEventType::KeyDown => a.keyboard.key(key, flags),
                    CGEventType::FlagsChanged => a.keyboard.holds(key, flags),
                    _ => None,
                };
                if a.here.contains(&key) {
                    // It goes on being held, and that was meant for something here.
                    if what == CGEventType::KeyDown {
                        return true;
                    }
                    a.here.retain(|k| *k != key);
                    return false;
                }
                if does.is_some_and(|s| a.trip.stroke(s)) {
                    self.come_back();
                }
            }
            _ => {
                let down = [CGEventType::LeftMouseDown, CGEventType::RightMouseDown, CGEventType::OtherMouseDown].contains(&what);
                let button = match what {
                    CGEventType::LeftMouseDown | CGEventType::LeftMouseUp => MouseButton::Left,
                    CGEventType::RightMouseDown | CGEventType::RightMouseUp => MouseButton::Right,
                    _ => match number(CGEventField::MouseEventButtonNumber) {
                        2 => MouseButton::Middle,
                        n => {
                            if down {
                                a.trip.aside(n == 3);
                            }
                            return true;
                        }
                    },
                };
                a.keyboard.used();
                a.trip.button(button, down, a.keyboard.held());
            }
        }
        true
    }
}

/// The pointer does not go along with the mouse from now on.
fn stay(at: CGPoint) {
    // Or the Mac hears nothing of the mouse for a quarter of a second after that.
    #[allow(deprecated, reason = "the new way is only for what a program sends itself")]
    let _ = objc2_core_graphics::CGSetLocalEventsSuppressionInterval(0.0);
    CGWarpMouseCursorPosition(at);
    CGAssociateMouseAndMouseCursorPosition(false);
}

/// Only the program in front can hide the pointer, unless it has told the Mac so. There is no public word
/// for that. If the Mac does not know this one any more, the pointer is seen where it rests.
fn unseen(is: bool) {
    type Me = unsafe extern "C" fn() -> c_int;
    type Set = unsafe extern "C" fn(c_int, c_int, *const NSString, *const NSNumber) -> c_int;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let find = |name: &CStr| {
            // SAFETY: only looks for a name.
            let f = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr().cast::<c_char>()) };
            (!f.is_null()).then_some(f)
        };
        if let (Some(me), Some(set)) = (find(c"_CGSDefaultConnection"), find(c"CGSSetConnectionProperty")) {
            // SAFETY: that is what these two are.
            unsafe {
                let (me, set): (Me, Set) = (std::mem::transmute::<*mut c_void, Me>(me), std::mem::transmute::<*mut c_void, Set>(set));
                let own = me();
                set(own, own, ns_string!("SetsCursorInBackground"), &*NSNumber::new_bool(true));
            }
        }
    });
    let d = CGMainDisplayID();
    let _ = if is { CGDisplayHideCursor(d) } else { CGDisplayShowCursor(d) };
}

type OnEvent = unsafe extern "C-unwind" fn(CGEventTapProxy, CGEventType, NonNull<CGEvent>, *mut c_void) -> *mut CGEvent;

unsafe extern "C-unwind" fn on_move(_: CGEventTapProxy, what: CGEventType, e: NonNull<CGEvent>, _: *mut c_void) -> *mut CGEvent {
    if !again(what) {
        // SAFETY: from the Mac, for as long as this takes.
        let e = Some(unsafe { e.as_ref() });
        let by = [CGEventField::MouseEventDeltaX, CGEventField::MouseEventDeltaY].map(|f| CGEvent::double_value_field(e, f));
        with(|w| w.moved(CGEvent::location(e), (by[0], by[1])));
    }
    e.as_ptr()
}

unsafe extern "C-unwind" fn on_any(_: CGEventTapProxy, what: CGEventType, e: NonNull<CGEvent>, _: *mut c_void) -> *mut CGEvent {
    // SAFETY: from the Mac, for as long as this takes.
    if !again(what) && with(|w| w.any(what, unsafe { e.as_ref() })) == Some(true) {
        return std::ptr::null_mut();
    }
    e.as_ptr()
}

/// The Mac forgets those that took too long once. It says so to them, at least.
fn again(what: CGEventType) -> bool {
    let off = [CGEventType::TapDisabledByTimeout, CGEventType::TapDisabledByUserInput].contains(&what);
    if off {
        with(|w| w.taps.iter().for_each(|t| CGEvent::tap_enable(&t.0, true)));
    }
    off
}

/// The Mac shows something here for as long as there is one of these.
struct Tap(CFRetained<CFMachPort>, CFRetained<CFRunLoopSource>);

impl Tap {
    fn new(what: &[CGEventType], how: CGEventTapOptions, on: OnEvent) -> Option<Self> {
        let mask = what.iter().fold(0, |m, t| m | 1 << t.0);
        // SAFETY: a function of this program, for this thread. Nothing is given with it.
        let port = unsafe { CGEvent::tap_create(CGEventTapLocation::SessionEventTap, CGEventTapPlacement::HeadInsertEventTap, how, mask, Some(on), std::ptr::null_mut()) }?;
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)?;
        // SAFETY: a name of the Mac.
        CFRunLoop::current()?.add_source(Some(&source), unsafe { kCFRunLoopDefaultMode });
        CGEvent::tap_enable(&port, true);
        Some(Self(port, source))
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        CGEvent::tap_enable(&self.0, false);
        self.1.invalidate();
        self.0.invalidate();
    }
}

thread_local! {
    /// Of the first thread, the only one that may have windows.
    static MARK: RefCell<Option<Mark>> = const { RefCell::new(None) };
}

/// Shows where it goes over.
struct Mark(Retained<NSWindow>);

impl Mark {
    fn show(m: MainThreadMarker, what: Option<(Side, (i32, i32), f32, f32)>) -> Result<()> {
        MARK.with_borrow_mut(|mark| {
            let Some((side, at, dots, part)) = what else {
                if let Some(w) = mark {
                    w.0.orderOut(None);
                }
                return Ok(());
            };
            let w = &mark.get_or_insert_with(|| Self::new(m)).0;
            let ([x, y, wide, high], out) = place(side, at, dots, part);
            // Twice as many dots, for the screens that have them.
            let image = image(&draw(side, wide * 2, high * 2, out * 2, true), wide, high).context("no picture")?;
            w.setBackgroundColor(Some(&NSColor::colorWithPatternImage(&image)));
            // The Mac counts from below for windows, and from above for the mouse.
            let all = CGDisplayBounds(CGMainDisplayID()).size.height;
            let at = NSRect::new(NSPoint::new(x.into(), all - f64::from(y + high)), NSSize::new(wide.into(), high.into()));
            w.setFrame_display(at, true);
            w.orderFrontRegardless();
            Ok(())
        })
    }

    fn new(m: MainThreadMarker) -> Self {
        let at = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(8.0, 8.0));
        // SAFETY: a plain window without anything in it, which this keeps.
        let w = unsafe {
            let w = NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(m), at, NSWindowStyleMask::Borderless, NSBackingStoreType::Buffered, false);
            w.setReleasedWhenClosed(false);
            w
        };
        w.setOpaque(false);
        w.setHasShadow(false);
        // Clicks go through it.
        w.setIgnoresMouseEvents(true);
        w.setLevel(NSScreenSaverWindowLevel);
        w.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::Stationary | NSWindowCollectionBehavior::IgnoresCycle);
        Self(w)
    }
}

/// `dots`: blue, green, red and how much of it, twice as many as it is to be large.
fn image(dots: &[u8], wide: i32, high: i32) -> Option<Retained<NSImage>> {
    let (w, h) = (wide as isize * 2, high as isize * 2);
    // SAFETY: with nothing given, it makes room for so many dots itself, and they are written there.
    unsafe {
        let r = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(), w, h, 8, 4, true, false, NSDeviceRGBColorSpace, w * 4, 32,
        )?;
        let to = std::slice::from_raw_parts_mut(NonNull::new(r.bitmapData())?.as_ptr(), dots.len());
        for (to, d) in to.as_chunks_mut::<4>().0.iter_mut().zip(dots.as_chunks::<4>().0) {
            *to = [d[2], d[1], d[0], d[3]];
        }
        let size = NSSize::new(wide.into(), high.into());
        r.setSize(size);
        let i = NSImage::initWithSize(NSImage::alloc(), size);
        i.addRepresentation(&r);
        Some(i)
    }
}

/// The monitors, the main one first. The Mac counts in points, for which its dots may be several.
fn rooms() -> Vec<Room> {
    all().into_iter().map(|d| {
        let (r, mm) = (CGDisplayBounds(d), CGDisplayScreenSize(d));
        let dots = (r.size.width / mm.width) as f32;
        let dots = if (1.5..30.0).contains(&dots) { dots } else { USUAL };
        Room { x: r.origin.x as i32, y: r.origin.y as i32, w: r.size.width as i32, h: r.size.height as i32, dots }
    }).collect()
}

/// All of this screen, and how large it is in millimetres.
pub fn desk() -> Result<(Area, (f32, f32))> {
    let all = rooms();
    let first = all.first().context("no monitor")?;
    let (x, y) = (all.iter().map(|r| r.x).min().unwrap_or(0), all.iter().map(|r| r.y).min().unwrap_or(0));
    let (w, h) = (all.iter().map(|r| r.x + r.w).max().unwrap_or(0) - x, all.iter().map(|r| r.y + r.h).max().unwrap_or(0) - y);
    Ok(((x as i16, y as i16, w as u16, h as u16), (w as f32 / first.dots, h as f32 / first.dots)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;
    use wunoo_core::{Hand, Msg};

    use super::*;
    use crate::input::MAC;

    fn post(e: Option<CFRetained<CGEvent>>) {
        CGEvent::post(CGEventTapLocation::HIDEventTap, e.as_deref());
    }

    /// As a mouse does it: how far it went is said even where the pointer cannot go.
    fn mouse(at: CGPoint, dx: i64, dy: i64) {
        let e = CGEvent::new_mouse_event(None, CGEventType::MouseMoved, at, CGMouseButton::Left);
        CGEvent::set_integer_value_field(e.as_deref(), CGEventField::MouseEventDeltaX, dx);
        CGEvent::set_integer_value_field(e.as_deref(), CGEventField::MouseEventDeltaY, dy);
        post(e);
    }

    fn button(at: CGPoint, what: CGEventType) {
        post(CGEvent::new_mouse_event(None, what, at, CGMouseButton::Left));
    }

    fn key(key: u16, down: bool, flags: CGEventFlags) {
        let e = CGEvent::new_keyboard_event(None, key, down);
        CGEvent::set_flags(e.as_deref(), flags);
        post(e);
    }

    /// With the real mouse of whoever runs it, if the Mac lets it.
    #[test]
    fn it_goes_over_and_comes_home() {
        let _mouse = super::super::MOUSE.lock();
        let ((x, y, w, h), size) = desk().unwrap();
        println!("{w}x{h}, {size:?} mm");
        assert!(w > 0 && size.0 > 0.0);
        if !is_trusted() {
            return println!("not allowed here");
        }
        let run = tokio::runtime::Runtime::new().unwrap();
        let (tx, news) = mpsc::channel();
        let r = Reach::new(move |n| drop(tx.send(n))).unwrap();
        let next = |what: &str| news.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| panic!("no news: {what}"));
        r.sides(vec![Side::Right], vec![Side::Right]);
        assert!(matches!(next("whether it may"), News::May(May::Yes)));
        let rests = || thread::sleep(Duration::from_millis(250));
        rests();
        let end = CGPoint { x: f64::from(x) + f64::from(w) - 1.0, y: f64::from(y) + f64::from(h) / 2.0 };
        // One that comes in pieces, as the Mac has a lot to do, is none. Then one pushes again.
        let push = || {
            for n in 1..=3 {
                mouse(CGPoint { x: end.x - 20.0, y: end.y }, 0, 0);
                rests();
                for _ in 0..60 {
                    mouse(end, 8, 0);
                    thread::sleep(Duration::from_millis(8));
                }
                match news.recv_timeout(Duration::from_secs(2)) {
                    Ok(News::Pushed(Side::Right)) => return,
                    Ok(_) => panic!("something else"),
                    Err(_) => println!("push {n} was not noticed"),
                }
            }
            panic!("no push is noticed");
        };
        push();

        let said = Arc::new(Mutex::new(vec![]));
        let to = said.clone();
        let hand = Arc::new(Hand::elsewhere(run.handle().clone(), move |m| to.lock().push(m)));
        // Until then what is pressed is meant for this Mac.
        let is_over = || {
            let until = Instant::now() + Duration::from_secs(10);
            while said.lock().is_empty() {
                assert!(Instant::now() < until, "it does not go over");
                thread::sleep(Duration::from_millis(20));
            }
            rests();
        };
        r.go(Visit { id: "v".into(), hand: hand.clone(), size: (300.0, 200.0), fingers: false });
        is_over();
        for _ in 0..10 {
            mouse(end, 10, 4);
            thread::sleep(Duration::from_millis(5));
        }
        button(end, CGEventType::LeftMouseDown);
        button(end, CGEventType::LeftMouseUp);
        post(CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Line, 1, -1, 0, 0));
        let (none, command) = (CGEventFlags(0), CGEventFlags::MaskCommand);
        for (k, down, flags) in [(0, true, none), (0, false, none), (55, true, command), (8, true, command), (8, false, command), (55, false, none)] {
            key(k, down, flags);
        }
        // The stroke of C comes last. A Mac with a lot to do takes its time.
        let until = Instant::now() + Duration::from_secs(10);
        while !said.lock().iter().any(|m| matches!(m, Msg::ScreenKey { .. })) && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
        let all: Vec<Msg> = std::mem::take(&mut *said.lock());
        let far = all.iter().filter_map(|m| if let Msg::ScreenMove { x, y, .. } = m { Some((*x, *y)) } else { None }).next_back().unwrap();
        assert!(far.0 > 0.02 && far.1 > 0.5, "{far:?}");
        let buttons: Vec<bool> = all.iter().filter_map(|m| if let Msg::ScreenTouch { button: MouseButton::Left, down, .. } = m { Some(*down) } else { None }).collect();
        assert_eq!(buttons, [true, false]);
        assert!(all.iter().any(|m| matches!(m, Msg::ScreenWheel { .. })), "{all:?}");
        assert_eq!(all.iter().filter(|m| matches!(m, Msg::ScreenType { text, .. } if text == "a")).count(), 1, "{all:?}");
        let c = u32::from('c');
        assert!(all.iter().any(|m| matches!(m, Msg::ScreenKey { key, with, .. } if *key == c && *with == 2 | MAC)), "{all:?}");
        assert!(news.try_recv().is_err(), "it is still there");

        // Pushed back over there, it is here again.
        for _ in 0..100 {
            mouse(end, -20, 0);
            thread::sleep(Duration::from_millis(2));
        }
        let News::Back(id) = next("back by the mouse") else { panic!("something else") };
        assert_eq!(id, "v");

        // Command alone leads home. Nobody waits for a device that is slow.
        thread::sleep(ARRIVES);
        push();
        said.lock().clear();
        r.go(Visit { id: "again".into(), hand: hand.clone(), size: (300.0, 200.0), fingers: false });
        is_over();
        key(55, true, command);
        key(55, false, none);
        assert!(matches!(next("back by the key"), News::Back(id) if id == "again"));
        r.go(Visit { id: "late".into(), hand, size: (300.0, 200.0), fingers: false });
        assert!(matches!(next("too late"), News::Back(id) if id == "late"));
        r.sides(vec![], vec![]);
        rests();
    }
}
