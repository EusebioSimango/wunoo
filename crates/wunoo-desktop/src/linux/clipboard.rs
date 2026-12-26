//! Clipboard text, both ways, without polling.
//!
//! XFixes announces ownership changes. On Wayland this goes through XWayland, so it
//! sees what the compositor mirrors there.

use std::sync::{Arc, mpsc};

use anyhow::{Context, Result};
use arboard::ImageData;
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

use crate::app::Input;

/// Longer than anything a person copies on purpose, and well under the frame limit.
const MAX_TEXT: usize = 512 * 1024;

pub struct Clipboard {
    set: mpsc::Sender<Copied>,
}

enum Copied {
    Text(String),
    /// How wide and high it is, and its dots.
    Picture((u32, u32), Arc<Vec<u8>>),
}

impl Clipboard {
    pub fn start(tx: UnboundedSender<Input>) -> Result<Self> {
        let (set, sets) = mpsc::channel::<Copied>();
        // What we put there ourselves, which must not be sent back.
        let ours: Arc<Mutex<Option<String>>> = Arc::default();

        let mut writer = arboard::Clipboard::new()?;
        let o = ours.clone();
        std::thread::Builder::new().name("clipboard-set".into()).spawn(move || {
            while let Ok(c) = sets.recv() {
                let r = match c {
                    Copied::Text(text) => {
                        *o.lock() = Some(text.clone());
                        writer.set_text(text)
                    }
                    // Only text goes to the other devices.
                    Copied::Picture((w, h), dots) => {
                        writer.set_image(ImageData { width: w as usize, height: h as usize, bytes: (&dots[..]).into() })
                    }
                };
                if let Err(e) = r {
                    tracing::warn!("cannot set clipboard: {e}");
                }
            }
        })?;

        let (conn, screen) = x11rb::connect(None).context("clipboard needs X11 or XWayland")?;
        let root = conn.setup().roots[screen].root;
        let win = conn.generate_id()?;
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

    pub fn set(&self, text: String) {
        let _ = self.set.send(Copied::Text(text));
    }

    pub fn set_picture(&self, size: (u32, u32), dots: Arc<Vec<u8>>) {
        let _ = self.set.send(Copied::Picture(size, dots));
    }
}
