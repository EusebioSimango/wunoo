//! Clipboard text, both ways, without polling.
//!
//! XFixes announces ownership changes. On Wayland this goes through XWayland, so it
//! sees what the compositor mirrors there.

use std::{
    sync::{Arc, mpsc::{self, RecvTimeoutError}},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use arboard::{GetExtLinux, ImageData, LinuxClipboardKind::Primary, SetExtLinux};
use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use x11rb::{
    CURRENT_TIME,
    connection::Connection,
    protocol::{
        Event,
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, WindowClass},
    },
};

use super::{loan::{Lent, Loans}, portal};
use crate::app::Input;

/// Longer than anything a person copies on purpose, and well under the frame limit.
const MAX_TEXT: usize = 512 * 1024;
/// By then it has been pasted.
const LENT: Duration = Duration::from_millis(900);
/// The desktop has to tell the programs about it first.
const TOLD: Duration = Duration::from_millis(90);

pub struct Clipboard {
    set: mpsc::Sender<Copied>,
}

enum Copied {
    Text(String),
    /// How wide and high it is, and its dots.
    Picture((u32, u32), Arc<Vec<u8>>),
    /// Only for a moment. Says so once it is there, unless nobody takes notice of it.
    Lent(String, mpsc::Sender<Lent>),
}

/// What was there before something was lent.
struct Before {
    lent: String,
    text: Option<String>,
    picture: Option<ImageData<'static>>,
    marked: Option<String>,
    until: Instant,
}

impl Before {
    fn of(c: &mut arboard::Clipboard) -> Self {
        let text = c.get_text().ok();
        let picture = if text.is_none() { c.get_image().ok() } else { None };
        Self { lent: String::new(), text, picture, marked: c.get().clipboard(Primary).text().ok(), until: Instant::now() }
    }

    /// Unless something else was copied since. Whoever remembers what was copied knows it already,
    /// or should not, if it is a password.
    fn give_back(self, c: &mut arboard::Clipboard, ours: &Mutex<Option<String>>) {
        if c.get_text().is_ok_and(|t| t != self.lent) {
            return;
        }
        let r = match (self.text, self.picture) {
            (Some(t), _) => {
                *ours.lock() = Some(t.clone());
                c.set().exclude_from_history().text(t)
            }
            (None, Some(p)) => c.set().exclude_from_history().image(p),
            (None, None) => c.clear(),
        };
        if let Err(e) = r {
            tracing::debug!("the clipboard did not get back what it had: {e}");
        }
        if let Some(t) = self.marked {
            let _ = c.set().clipboard(Primary).text(t);
        }
    }
}

/// Lends the clipboard to whoever has something to paste.
#[derive(Clone)]
pub struct Lender(mpsc::Sender<Copied>);

impl Lender {
    /// `text` can be pasted from now on, for a moment.
    pub fn lend(&self, text: &str) -> Option<Lent> {
        let (tx, there) = mpsc::channel();
        self.0.send(Copied::Lent(text.into(), tx)).ok()?;
        there.recv_timeout(Duration::from_secs(1)).ok()
    }
}

impl Clipboard {
    pub fn start(tx: UnboundedSender<Input>) -> Result<Self> {
        let (set, sets) = mpsc::channel::<Copied>();
        // What we put there ourselves, which must not be sent back.
        let ours: Arc<Mutex<Option<String>>> = Arc::default();

        let (conn, screen) = x11rb::connect(None).context("clipboard needs X11 or XWayland")?;
        let win = conn.generate_id()?;

        let mut writer = arboard::Clipboard::new()?;
        let o = ours.clone();
        std::thread::Builder::new().name("clipboard-set".into()).spawn(move || {
            let mut before: Option<Before> = None;
            let mut loans: Option<Loans> = None;
            loop {
                let next = match &before {
                    Some(b) => sets.recv_timeout(b.until.saturating_duration_since(Instant::now())),
                    None => sets.recv().map_err(Into::into),
                };
                let c = match next {
                    Ok(c) => c,
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(b) = before.take() {
                            b.give_back(&mut writer, &o);
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                let r = match c {
                    Copied::Text(text) => {
                        before = None;
                        *o.lock() = Some(text.clone());
                        writer.set_text(text)
                    }
                    // Only text goes to the other devices.
                    Copied::Picture((w, h), dots) => {
                        before = None;
                        writer.set_image(ImageData { width: w as usize, height: h as usize, bytes: (&dots[..]).into() })
                    }
                    Copied::Lent(text, there) => {
                        let b = before.get_or_insert_with(|| Before::of(&mut writer));
                        *o.lock() = Some(text.clone());
                        b.lent = text.clone();
                        let lent = if portal::is_gnome() {
                            if loans.is_none() {
                                loans = Loans::new(win).inspect_err(|e| tracing::warn!("cannot lend a text: {e:#}")).ok();
                            }
                            loans.as_ref().and_then(|l| l.lend(&text).ok().flatten())
                        } else {
                            // Others take no notice of what a window of X11 has while it is not in
                            // front, and offer something of their own, which arboard knows.
                            let r = writer.set().clipboard(Primary).text(text.clone());
                            let r = r.and(writer.set().exclude_from_history().text(text));
                            std::thread::sleep(TOLD);
                            r.is_ok().then_some(Lent::Unheard)
                        };
                        b.until = Instant::now() + LENT;
                        if let Some(l) = lent {
                            let _ = there.send(l);
                        }
                        Ok(())
                    }
                };
                if let Err(e) = r {
                    tracing::warn!("cannot set clipboard: {e}");
                }
            }
        })?;

        let root = conn.setup().roots[screen].root;
        conn.create_window(0, win, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())?;
        let atom = |n: &str| -> Result<u32> { Ok(conn.intern_atom(false, n.as_bytes())?.reply()?.atom) };
        let (clipboard, targets, secret, prop) = (
            atom("CLIPBOARD")?,
            atom("TARGETS")?,
            atom("x-kde-passwordManagerHint")?,
            atom("WUNOO_TARGETS")?,
        );
        conn.xfixes_query_version(5, 0)?.reply()?;
        conn.xfixes_select_selection_input(win, clipboard, SelectionEventMask::SET_SELECTION_OWNER)?;
        conn.flush()?;

        let mut reader = arboard::Clipboard::new()?;
        std::thread::Builder::new().name("clipboard-watch".into()).spawn(move || {
            while let Ok(e) = conn.wait_for_event() {
                match e {
                    Event::XfixesSelectionNotify(_) => {
                        // Ask what kinds of data there are; the answer is the next arm.
                        let _ = conn.convert_selection(win, clipboard, targets, prop, CURRENT_TIME);
                        let _ = conn.flush();
                    }
                    Event::SelectionNotify(n) if n.property != 0 => {
                        let kinds: Vec<u32> = conn
                            .get_property(true, win, prop, AtomEnum::ANY, 0, 1024)
                            .ok()
                            .and_then(|c| c.reply().ok())
                            .and_then(|r| r.value32().map(|v| v.collect()))
                            .unwrap_or_default();
                        // Password managers mark their entries; those stay here.
                        if kinds.contains(&secret) {
                            continue;
                        }
                        let Ok(text) = reader.get_text() else { continue };
                        if text.is_empty() || text.len() > MAX_TEXT || ours.lock().as_deref() == Some(&text) {
                            continue;
                        }
                        *ours.lock() = None;
                        if tx.send(Input::Clipboard(text)).is_err() {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        })?;
        Ok(Self { set })
    }

    pub fn lender(&self) -> Lender {
        Lender(self.set.clone())
    }

    pub fn set(&self, text: String) {
        let _ = self.set.send(Copied::Text(text));
    }

    pub fn set_picture(&self, size: (u32, u32), dots: Arc<Vec<u8>>) {
        let _ = self.set.send(Copied::Picture(size, dots));
    }
}
