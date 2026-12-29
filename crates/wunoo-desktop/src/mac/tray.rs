//! The icon in the menu bar.

use std::{cell::RefCell, ptr::NonNull, sync::Arc, time::{Duration, Instant}};

use anyhow::Result;
use block2::RcBlock;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel};
use objc2_app_kit::{NSApplication, NSApplicationDidBecomeActiveNotification, NSBitmapImageRep, NSDeviceRGBColorSpace, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObject, NSSize, NSString};
use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;

use super::on_main;
use crate::{app::{Action, Input}, status::{Icon, Line, mark}};

/// As tall as the bar has it.
const SIZE: f64 = 18.0;
/// It may come to the front by itself when it starts, also if it is to be hidden.
const STARTS: Duration = Duration::from_secs(4);

thread_local! {
    /// Only the first thread has one.
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

struct Own {
    icon: Arc<Mutex<Icon>>,
    /// What the lines of the menu do, by their number.
    all: RefCell<Vec<Action>>,
}

define_class!(
    // SAFETY: nothing of the class above it is changed.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Own]
    struct Chooses;

    impl Chooses {
        #[unsafe(method(chosen:))]
        fn chosen(&self, line: &NSMenuItem) {
            let all = self.ivars().all.borrow();
            if let Some(a) = usize::try_from(line.tag()).ok().and_then(|i| all.get(i)) {
                self.ivars().icon.lock().act(a.clone());
            }
        }
    }
);

struct Shown {
    item: Retained<NSStatusItem>,
    chooses: Retained<Chooses>,
}

pub struct Handle(Arc<Mutex<Icon>>);

impl Handle {
    pub async fn update(&self, how: impl FnOnce(&mut Icon)) {
        how(&mut self.0.lock());
        on_main(|m| SHOWN.with_borrow(|s| if let Some(s) = s { s.refresh(m) }));
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        on_main(|_| {
            if let Some(s) = SHOWN.take() {
                NSStatusBar::systemStatusBar().removeStatusItem(&s.item);
            }
        });
    }
}

pub async fn start(tx: UnboundedSender<Input>) -> Result<Handle> {
    let icon = Arc::new(Mutex::new(Icon::new(tx.clone())));
    let (i, back) = (icon.clone(), icon.clone());
    on_main(move |m| {
        super::services::offer(m, tx);
        // -1: as wide as it is.
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-1.0);
        let chooses = Chooses::alloc(m).set_ivars(Own { icon: i, all: RefCell::default() });
        // SAFETY: as every object begins.
        let s = Shown { item, chooses: unsafe { msg_send![super(chooses), init] } };
        s.refresh(m);
        SHOWN.set(Some(s));
        come_back(back);
    });
    Ok(Handle(icon))
}

/// Whoever opens Wunoo while it runs without a window wants to see it. The Mac starts no second one.
fn come_back(icon: Arc<Mutex<Icon>>) {
    let begun = Instant::now();
    let came = RcBlock::new(move |_: NonNull<NSNotification>| {
        let Some(m) = MainThreadMarker::new() else { return };
        let seen = NSApplication::sharedApplication(m).windows().iter().any(|w| w.isVisible() && w.canBecomeKeyWindow());
        if !seen && begun.elapsed() > STARTS {
            icon.lock().act(Action::Show);
        }
    });
    // SAFETY: the Mac tells it in the first thread, as it does for all that is about windows. It listens
    // for as long as Wunoo runs.
    std::mem::forget(unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(NSApplicationDidBecomeActiveNotification), None, None, &came)
    });
}

impl Shown {
    fn refresh(&self, m: MainThreadMarker) {
        let own = self.chooses.ivars();
        let (lines, about, on) = {
            let i = own.icon.lock();
            (i.menu(), i.about().join("\n"), !i.devices.is_empty())
        };
        if let Some(b) = self.item.button(m) {
            b.setImage(drawn(on).as_deref());
            b.setToolTip(Some(&NSString::from_str(&about)));
        }
        let mut all = vec![];
        self.item.setMenu(Some(&made(m, lines, &mut all, &self.chooses)));
        own.all.replace(all);
    }
}

/// `all`: what its lines do, by their number.
fn made(m: MainThreadMarker, lines: Vec<Line>, all: &mut Vec<Action>, to: &Chooses) -> Retained<NSMenu> {
    let menu = NSMenu::new(m);
    menu.setAutoenablesItems(false);
    for l in lines {
        let line = match l {
            Line::Between => NSMenuItem::separatorItem(m),
            Line::Do(label, on, a) => {
                let i = NSMenuItem::new(m);
                i.setTitle(&NSString::from_str(&label));
                i.setEnabled(on);
                i.setTag(all.len() as isize);
                all.push(a);
                // SAFETY: it has a method of that name, and lives as long as the menu is there.
                unsafe {
                    i.setTarget(Some(to));
                    i.setAction(Some(sel!(chosen:)));
                }
                i
            }
            Line::More(label, on, lines) => {
                let i = NSMenuItem::new(m);
                i.setTitle(&NSString::from_str(&label));
                i.setEnabled(on);
                i.setSubmenu(Some(&made(m, lines, all, to)));
                i
            }
        };
        menu.addItem(&line);
    }
    menu
}

/// The Mac gives it the colour that goes with the bar.
fn drawn(on: bool) -> Option<Retained<NSImage>> {
    const DOTS: i32 = SIZE as i32 * 2;
    let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(SIZE, SIZE));
    // SAFETY: with nothing given it makes room of its own, as much as it says.
    unsafe {
        let r = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(), DOTS as isize, DOTS as isize, 8, 4, true, false, NSDeviceRGBColorSpace, DOTS as isize * 4, 32,
        )?;
        let to = std::slice::from_raw_parts_mut(r.bitmapData(), (DOTS * DOTS * 4) as usize);
        to.chunks_exact_mut(4).zip(mark(DOTS, on)).for_each(|(d, a)| d.copy_from_slice(&[0, 0, 0, (a * 255.0) as u8]));
        r.setSize(NSSize::new(SIZE, SIZE));
        image.addRepresentation(&r);
    }
    image.setTemplate(true);
    Some(image)
}
