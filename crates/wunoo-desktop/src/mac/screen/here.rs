//! Where the pointer of the Mac is, and what it looks like.

use std::{hash::{DefaultHasher, Hash, Hasher}, sync::{Arc, mpsc}, thread, time::{Duration, Instant}};

use anyhow::{Context, Result};
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSBitmapImageRep, NSCursor};
use parking_lot::Mutex;

use crate::{film::{Area, pointer::{Mouse, Shape, is_on}}, system::{input, on_main, programs}};

/// The Mac does not say when it moves, but asking takes next to nothing.
const EVERY: Duration = Duration::from_millis(8);
/// How often it is looked whether it looks different. That takes more.
const LOOKS: Duration = Duration::from_millis(80);

pub struct Here {
    /// What is shown.
    area: Arc<Mutex<Area>>,
    now: Option<(f64, f64)>,
    looked: Instant,
    /// Of the one that was told last.
    known: Option<u64>,
    /// Those that the first thread has seen.
    seen: Option<mpsc::Receiver<Option<(u64, Shape)>>>,
}

fn now() -> Option<(f64, f64)> {
    input::pointer().map(|p| (p.x, p.y))
}

impl Here {
    pub fn new(area: Arc<Mutex<Area>>) -> Result<Self> {
        Ok(Self { area, now: now(), looked: Instant::now() - LOOKS, known: None, seen: None })
    }
}

impl Mouse for Here {
    fn shape(&mut self) -> Result<Option<Shape>> {
        if self.seen.is_none() && self.looked.elapsed() >= LOOKS {
            self.looked = Instant::now();
            let (tx, rx) = mpsc::channel();
            on_main(move |_| {
                let _ = tx.send(autoreleasepool(|_| looks().inspect_err(|e| tracing::debug!("what the pointer looks like: {e:#}")).ok()));
            });
            self.seen = Some(rx);
        }
        let Some(came) = self.seen.as_ref().and_then(|s| s.try_recv().ok()) else { return Ok(None) };
        self.seen = None;
        Ok(came.filter(|c| self.known.replace(c.0) != Some(c.0)).map(|c| c.1))
    }

    fn at(&mut self) -> Result<Option<(f32, f32)>> {
        let (x, y, w, h) = *self.area.lock();
        let at = self.now.map(|n| ((n.0 as f32 - f32::from(x)) / f32::from(w), (n.1 as f32 - f32::from(y)) / f32::from(h)));
        Ok(at.filter(is_on))
    }

    fn wait(&mut self, at_most: Duration) -> Result<()> {
        let until = Instant::now() + at_most;
        loop {
            let now = now();
            let left = until.saturating_duration_since(Instant::now());
            if now != self.now || left.is_zero() {
                self.now = now;
                return Ok(());
            }
            thread::sleep(left.min(EVERY));
        }
    }
}

/// With a number by which it is known again.
fn looks() -> Result<(u64, Shape)> {
    // There is no other way to know that of the pointer of other programs.
    #[allow(deprecated)]
    let c = NSCursor::currentSystemCursor().context("nobody knows")?;
    let (image, hot) = (c.image(), c.hotSpot());
    let tiff = image.TIFFRepresentation().context("it has no picture")?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff).context("it has no picture")?;
    let png = programs::png(&rep).context("it has no picture")?;
    let mut h = DefaultHasher::new();
    png.hash(&mut h);
    let i = image::load_from_memory(&png)?.into_rgba8();
    // Its picture has more dots than the Mac counts for it.
    let (w, high) = (image.size().width.max(1.0), i.height());
    let by = f64::from(i.width()) / w;
    let dots = i.pixels().flat_map(|p| [p[0], p[1], p[2], 255].map(|v| (u16::from(v) * u16::from(p[3]) / 255) as u8)).collect();
    let hot = [hot.x * by, hot.y * by].map(|v| v.max(0.0) as u16);
    Ok((h.finish(), Shape { size: (i.width() as u16, high as u16), hot: (hot[0], hot[1]), dots }))
}
