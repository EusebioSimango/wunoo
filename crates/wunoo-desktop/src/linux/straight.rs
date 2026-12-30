//! Mouse and keyboard straight to the desktop, over EI, as if they were plugged in.

use std::{
    collections::{HashMap, HashSet},
    os::unix::{fs::FileExt, net::UnixStream},
    sync::Arc,
    thread,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use futures_util::StreamExt;
use parking_lot::Mutex;
use reis::{
    ei::{self, button::ButtonState, keyboard::KeyState},
    event::{Connection, Device, DeviceCapability, EiEvent},
};
use tokio::sync::oneshot;

use super::{edges::clock, keyboard::Keyboard};

/// Until the desktop has said what there is.
const PATIENCE: Duration = Duration::from_secs(2);
/// The key that Shift and the like are on.
const SHIFT: u32 = 0xffe1;
const LEVEL3: u32 = 0xfe03;
/// As X11 counts what is held.
const WITH_SHIFT: u16 = 1;
const LOCKED: u16 = 1 << 1;
const WITH_LEVEL3: u16 = 1 << 7;

/// Dropping it ends it.
pub struct Straight(Arc<Mutex<State>>, #[allow(dead_code)] oneshot::Sender<()>);

struct State {
    line: Connection,
    /// Those that take something now.
    ready: Vec<Device>,
    begun: u32,
    keys: Option<Keys>,
    over: bool,
}

/// What to press for what.
pub(super) struct Keys {
    board: Keyboard,
    /// Caps Lock, and which layout.
    now: (u16, u32),
    /// The key, and what has to be held for it. Keys as X11 counts them, from 8.
    all: HashMap<u32, (u32, u16)>,
    held: HashSet<u32>,
    /// What went down for a key only, and goes up with it.
    along: HashMap<u32, Vec<u32>>,
}

impl Straight {
    pub async fn open(line: UnixStream) -> Result<Self> {
        let (tell, told) = oneshot::channel();
        let (over, mut until) = oneshot::channel::<()>();
        // What the desktop says can only be heard where it was begun.
        thread::Builder::new().name("straight".into()).spawn(move || {
            let hears = async {
                let begun = async {
                    let context = ei::Context::new(line)?;
                    context.handshake_tokio("wunoo", ei::handshake::ContextType::Sender).await.map_err(|e| anyhow!("the desktop takes nothing: {e}"))
                };
                let (line, mut events) = match begun.await {
                    Ok(b) => b,
                    Err(e) => return drop(tell.send(Err(e))),
                };
                let state = Arc::new(Mutex::new(State { line, ready: vec![], begun: 0, keys: None, over: false }));
                if tell.send(Ok(state.clone())).is_err() {
                    return;
                }
                while let Some(Ok(e)) = tokio::select! { e = events.next() => e, _ = &mut until => None } {
                    state.lock().hear(e);
                }
                state.lock().over = true;
            };
            match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt.block_on(hears),
                Err(e) => tracing::warn!("nobody hears the desktop: {e}"),
            }
        })?;
        let me = Self(tokio::time::timeout(PATIENCE, told).await.context("the desktop says nothing")???, over);
        let there = async {
            while !me.0.lock().ready.iter().any(|d| !d.regions().is_empty()) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(PATIENCE, there).await.context("the desktop has no pointer for it")?;
        Ok(me)
    }

    /// To a place on the monitor, from 0 to 1.
    pub fn to(&self, x: f32, y: f32) -> Result<()> {
        self.0.lock().with(|d, p: ei::PointerAbsolute| {
            let Some(r) = d.regions().first() else { return };
            let at = |v: f32, from: u32, size: u32| from as f32 + (v * size as f32).min(size as f32 - 1.0);
            p.motion_absolute(at(x, r.x, r.width), at(y, r.y, r.height));
        })
    }

    pub fn by(&self, dx: f32, dy: f32) -> Result<()> {
        self.0.lock().with(|_, p: ei::Pointer| p.motion_relative(dx, dy))
    }

    pub fn button(&self, button: u32, down: bool) -> Result<()> {
        self.0.lock().with(|_, b: ei::Button| b.button(button, if down { ButtonState::Press } else { ButtonState::Released }))
    }

    pub fn wheel(&self, across: bool, clicks: i32) -> Result<()> {
        // It counts a click as 120, for wheels that know less than that.
        self.0.lock().with(|_, s: ei::Scroll| if across { s.scroll_discrete(clicks * 120, 0) } else { s.scroll_discrete(0, clicks * 120) })
    }

    pub fn scroll(&self, right: f32, down: f32) -> Result<()> {
        self.0.lock().with(|_, s: ei::Scroll| s.scroll(right, down))
    }

    /// `sym`: the number that X11 has for it.
    pub fn key(&self, sym: u32, down: bool) -> Result<()> {
        let mut s = self.0.lock();
        let strokes = s.keys.as_mut().context("no keyboard")?.strokes(sym, down);
        if strokes.is_empty() {
            tracing::debug!(sym, down, "no key for that");
        }
        strokes.into_iter().try_for_each(|(k, down)| s.with(|_, b: ei::Keyboard| b.key(k - 8, if down { KeyState::Press } else { KeyState::Released })))
    }
}

impl State {
    fn hear(&mut self, e: EiEvent) {
        match e {
            EiEvent::SeatAdded(s) => {
                use DeviceCapability::*;
                s.seat.bind_capabilities(PointerAbsolute | Pointer | Button | Scroll | Keyboard);
            }
            EiEvent::DeviceAdded(d) => {
                if let Some(k) = d.device.keymap() {
                    let map = || -> Result<Keyboard> {
                        let mut b = vec![0; k.size as usize];
                        std::fs::File::from(k.fd.try_clone()?).read_exact_at(&mut b, 0)?;
                        Keyboard::from_text(&b)
                    };
                    self.keys = map().inspect_err(|e| tracing::warn!("nobody can type there: {e:#}")).ok().map(Keys::new);
                }
            }
            EiEvent::DeviceResumed(d) => {
                self.begun += 1;
                d.device.device().start_emulating(d.serial, self.begun);
                self.ready.retain(|r| *r != d.device);
                self.ready.push(d.device);
            }
            EiEvent::DevicePaused(d) => self.ready.retain(|r| *r != d.device),
            EiEvent::DeviceRemoved(d) => self.ready.retain(|r| *r != d.device),
            EiEvent::KeyboardModifiers(m) => {
                if let Some(k) = &mut self.keys {
                    k.look((m.locked as u16 & LOCKED, m.group));
                }
            }
            _ => {}
        }
        if let Err(e) = self.line.flush() {
            tracing::warn!("the desktop does not listen: {e}");
        }
    }

    /// `f` does something with the first that can do it. The one for places on the monitor goes before the others.
    fn with<T: ei::Interface>(&mut self, f: impl FnOnce(&Device, T)) -> Result<()> {
        if self.over {
            bail!("the desktop takes nothing any more");
        }
        let able = |places: bool| self.ready.iter().filter(move |d| d.regions().is_empty() != places).find_map(|d| Some((d, d.interface::<T>()?)));
        let (d, i) = able(true).or_else(|| able(false)).context("the desktop does not take that")?;
        f(d, i);
        d.device().frame(self.line.serial(), clock());
        Ok(self.line.flush()?)
    }
}

impl Keys {
    pub(super) fn new(board: Keyboard) -> Self {
        let mut me = Self { board, now: (0, u32::MAX), all: HashMap::new(), held: HashSet::new(), along: HashMap::new() };
        me.look((0, 0));
        me
    }

    pub(super) fn board(&mut self) -> &mut Keyboard {
        &mut self.board
    }

    pub(super) fn syms(&self) -> HashSet<u32> {
        self.all.keys().copied().collect()
    }

    /// The same keys make something else with Caps Lock, or in another layout.
    pub(super) fn look(&mut self, now: (u16, u32)) {
        if now == self.now {
            return;
        }
        self.now = now;
        self.all.clear();
        for with in [0, WITH_SHIFT, WITH_LEVEL3, WITH_LEVEL3 | WITH_SHIFT] {
            if with & WITH_LEVEL3 != 0 && !self.all.contains_key(&LEVEL3) {
                break;
            }
            for code in 9..=255 {
                let sym = self.board.sym(code, with | now.0, now.1);
                if sym != 0 {
                    self.all.entry(sym).or_insert((code, with));
                }
            }
        }
    }

    /// Which keys go down or up for it, one after the other.
    pub(super) fn strokes(&mut self, sym: u32, down: bool) -> Vec<(u32, bool)> {
        let Some(&(code, with)) = self.all.get(&sym) else { return vec![] };
        if !down {
            self.held.remove(&code);
            let along = self.along.remove(&code).unwrap_or_default();
            self.held.retain(|k| !along.contains(k));
            return std::iter::once(code).chain(along.into_iter().rev()).map(|k| (k, false)).collect();
        }
        let need = [(WITH_SHIFT, SHIFT), (WITH_LEVEL3, LEVEL3)].into_iter().filter(|(bit, _)| with & bit != 0).filter_map(|(_, s)| Some(self.all.get(&s)?.0));
        let along: Vec<u32> = need.filter(|k| !self.held.contains(k)).collect();
        self.held.extend(along.iter().chain([&code]));
        let all = along.iter().chain([&code]).map(|k| (*k, true)).collect();
        self.along.insert(code, along);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_pressed_for_a_letter() {
        // Without the library, or without layouts, there is nothing to try.
        let Ok(board) = Keyboard::of_layout("pt") else { return };
        let mut k = Keys::new(board);
        // A is 38 as X11 counts, the left Shift 50. For the third sign on a key there may be more than one.
        assert_eq!(k.strokes('a' as u32, true), [(38, true)]);
        assert_eq!(k.strokes('a' as u32, false), [(38, false)]);
        assert_eq!(k.strokes('A' as u32, true), [(50, true), (38, true)]);
        assert_eq!(k.strokes('A' as u32, false), [(38, false), (50, false)]);
        let third = k.all[&LEVEL3].0;
        assert!([92, 108].contains(&third), "{third}");
        assert_eq!(k.strokes('@' as u32, true), [(third, true), (11, true)]);
        assert_eq!(k.strokes('@' as u32, false), [(11, false), (third, false)]);
        // Whoever holds Shift goes on holding it.
        assert_eq!(k.strokes(SHIFT, true), [(50, true)]);
        assert_eq!(k.strokes('A' as u32, true), [(38, true)]);
        assert_eq!(k.strokes('A' as u32, false), [(38, false)]);
        assert_eq!(k.strokes(SHIFT, false), [(50, false)]);
        // With Caps Lock on, the small one takes Shift.
        k.look((LOCKED, 0));
        assert_eq!(k.strokes('a' as u32, true), [(50, true), (38, true)]);
        assert!(k.strokes(0x0100_0000 + '👍' as u32, true).is_empty());
    }
}
