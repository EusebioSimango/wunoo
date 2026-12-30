//! The clipboard, both ways, without polling.
//!
//! XFixes announces ownership changes. On Wayland this goes through XWayland, so it
//! sees what the compositor mirrors there.

use std::{
    path::PathBuf,
    sync::{Arc, mpsc::{self, RecvTimeoutError}},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use arboard::{GetExtLinux, ImageData, LinuxClipboardKind::Primary, SetExtLinux};
use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::{ConnectionExt as _, CreateWindowAux, WindowClass},
    },
};

pub use super::loan::Lent;
use super::{drag, loan::Loans, offer::{self, Fetched, Files, Had, Has, Offer, Reader}, portal};
use crate::{app::Input, copies, settings};

/// Longer than anything a person copies on purpose, and well under the frame limit.
const MAX_TEXT: usize = 512 * 1024;
/// By then it has been pasted.
const LENT: Duration = Duration::from_millis(900);
/// The desktop has to tell the programs about it first.
const TOLD: Duration = Duration::from_millis(90);
/// So long after it was given back it may still be heard of.
const HEARD: Duration = Duration::from_millis(600);

pub struct Clipboard {
    set: mpsc::Sender<Copied>,
}

enum Copied {
    Text(String),
    /// As PNG.
    Picture(Vec<u8>),
    /// The same, that is still to be made of so many dots.
    Dots((u32, u32), Arc<Vec<u8>>),
    Files(Files),
    /// Only for a moment. Says so once it is there, unless nobody takes notice of it.
    Lent(String, mpsc::Sender<Lent>),
}

/// To know a picture again.
fn mark(dots: &[u8]) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(dots, &mut h);
    std::hash::Hasher::finish(&h)
}

/// What was there before something was lent.
struct Before {
    lent: String,
    /// What came from another device.
    ours: Option<Has>,
    /// What else there was.
    had: Had,
    until: Instant,
}

impl Before {
    fn of(c: &mut arboard::Clipboard, offer: &Option<Offer>) -> Self {
        let ours = offer.as_ref().and_then(Offer::has);
        let had = match offer {
            Some(_) => Had::now(ours.is_some()).inspect_err(|e| tracing::debug!("nobody says what was copied before: {e:#}")).unwrap_or_default(),
            None => {
                let files = c.get().file_list().unwrap_or_default();
                let text = if files.is_empty() { c.get_text().ok() } else { None };
                let picture = if files.is_empty() && text.is_none() { c.get_image().ok() } else { None };
                let picture = picture.and_then(|i| copies::png((i.width as u32, i.height as u32), &i.bytes).ok());
                Had { files, text, picture, marked: c.get().clipboard(Primary).text().ok() }
            }
        };
        Self { lent: String::new(), ours, had, until: Instant::now() }
    }

    /// Unless something else was copied since. Whoever remembers what was copied knows it already,
    /// or should not, if it is a password.
    fn give_back(self, c: &mut arboard::Clipboard, loans: &Option<Loans>, offer: &Option<Offer>, ours: &Mutex<Option<String>>, our_picture: &Mutex<Option<u64>>) {
        let still = match loans {
            Some(l) => l.has(false),
            None => c.get_text().is_ok_and(|t| t == self.lent),
        };
        if !still {
            return;
        }
        let files = self.had.files;
        let r = match (self.had.text, self.had.picture, self.ours) {
            (.., Some(has)) => offer.as_ref().map_or(Ok(()), |o| o.put(has)),
            _ if !files.is_empty() => {
                put_files(offer, c, Arc::new(move || Ok(files.clone())));
                Ok(())
            }
            (Some(t), ..) => {
                *ours.lock() = Some(t.clone());
                c.set().exclude_from_history().text(t).map_err(Into::into)
            }
            (None, Some(p), _) => {
                put(offer, c, our_picture, copies::as_png(p));
                Ok(())
            }
            (None, None, _) => c.clear().map_err(Into::into),
        };
        if let Err(e) = r {
            tracing::debug!("the clipboard did not get back what it had: {e:#}");
        }
        match (self.had.marked, loans) {
            // Something else was marked since.
            (_, Some(l)) if !l.has(true) => {}
            (Some(t), _) => drop(c.set().clipboard(Primary).text(t)),
            (None, Some(l)) => l.unmark(),
            (None, None) => {}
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
        // What was there before is read first, which takes a moment if it is large.
        there.recv_timeout(Duration::from_secs(4)).ok()
    }
}

impl Clipboard {
    pub fn start(tx: UnboundedSender<Input>) -> Result<Self> {
        let (set, sets) = mpsc::channel::<Copied>();
        // What we put there ourselves, which must not be sent back.
        let ours: Arc<Mutex<Option<String>>> = Arc::default();
        let our_picture: Arc<Mutex<Option<u64>>> = Arc::default();
        // Until then, what is secret may be something that was lent.
        let lent_until = Arc::new(Mutex::new(Instant::now()));

        let (conn, screen) = x11rb::connect(None).context("clipboard needs X11 or XWayland")?;
        let win = conn.generate_id()?;

        let mut writer = arboard::Clipboard::new()?;
        // With Wayland, most desktops take no notice of what a window of X11 has while it is not in
        // front. There arboard has another way.
        let offer = if portal::is_needed() && !portal::is_gnome() { None } else { Some(Offer::new()?) };
        let offers = offer.as_ref().map(Offer::window);
        let (o, op, until) = (ours.clone(), our_picture.clone(), lent_until.clone());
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
                            b.give_back(&mut writer, &loans, &offer, &o, &op);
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
                    Copied::Picture(png) => {
                        before = None;
                        put(&offer, &mut writer, &op, Ok(png));
                        Ok(())
                    }
                    Copied::Dots(size, dots) => {
                        before = None;
                        put(&offer, &mut writer, &op, copies::png(size, &dots));
                        Ok(())
                    }
                    Copied::Files(files) => {
                        before = None;
                        put_files(&offer, &mut writer, files);
                        Ok(())
                    }
                    Copied::Lent(text, there) => {
                        let b = before.get_or_insert_with(|| Before::of(&mut writer, &offer));
                        *until.lock() = Instant::now() + LENT + HEARD;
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
        let secret = conn.intern_atom(false, b"x-kde-passwordManagerHint")?.reply()?.atom;
        let watch = Watch { from: Reader::new(conn, screen)?, secret };
        watch.from.conn.xfixes_query_version(5, 0)?.reply()?;
        watch.from.conn.xfixes_select_selection_input(win, watch.from.atoms.CLIPBOARD, SelectionEventMask::SET_SELECTION_OWNER)?;
        watch.from.conn.flush()?;

        std::thread::Builder::new().name("clipboard-watch".into()).spawn(move || {
            // What was copied while something else was still on its way here.
            let mut other: Option<Event> = None;
            while let Some(e) = other.take().or_else(|| watch.from.conn.wait_for_event().ok()) {
                // Not a picture that came from another device.
                if !matches!(&e, Event::XfixesSelectionNotify(n) if Some(n.owner) != offers) {
                    continue;
                }
                let sent = match watch.what(&mut other) {
                    // Such as a password. What is on its way here must not take its place.
                    Ok(None) if other.is_none() && *lent_until.lock() < Instant::now() => {
                        tracing::debug!("what was copied is only for this computer");
                        tx.send(Input::CopiedHere)
                    }
                    Ok(None) => Ok(()),
                    Ok(Some(Found::Text(text))) => {
                        if ours.lock().as_deref() == Some(&text) {
                            continue;
                        }
                        *ours.lock() = None;
                        *our_picture.lock() = None;
                        tx.send(Input::Clipboard(text))
                    }
                    Ok(Some(Found::Picture(size, dots))) => {
                        let m = Some(mark(&dots));
                        // The same one again, such as from the desktop, which keeps it for a
                        // program that was closed.
                        if std::mem::replace(&mut *our_picture.lock(), m) == m {
                            continue;
                        }
                        *ours.lock() = None;
                        tx.send(Input::CopiedPicture(size, dots))
                    }
                    // From another device, such as from a program that remembers what was copied.
                    Ok(Some(Found::Files(files, _))) if files.iter().any(|f| f.starts_with(settings::pasted_dir())) => continue,
                    Ok(Some(Found::Files(files, text))) => {
                        // This is all that some desktops keep of it once the file manager is
                        // closed. The other devices still have the files.
                        *ours.lock() = text;
                        *our_picture.lock() = None;
                        tx.send(Input::CopiedFiles(files))
                    }
                    Err(e) => {
                        tracing::warn!("what was copied stays here: {e:#}");
                        Ok(())
                    }
                };
                if sent.is_err() {
                    break;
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

    pub fn set_picture(&self, png: Vec<u8>) {
        let _ = self.set.send(Copied::Picture(png));
    }

    pub fn set_files(&self, files: Files) {
        let _ = self.set.send(Copied::Files(files));
    }

    /// `dots`: four bytes for each.
    pub fn set_dots(&self, size: (u32, u32), dots: Arc<Vec<u8>>) {
        let _ = self.set.send(Copied::Dots(size, dots));
    }
}

enum Found {
    Text(String),
    /// Four bytes for each dot.
    Picture((u32, u32), Vec<u8>),
    /// In a file manager, which may also say in a text where they are.
    Files(Vec<PathBuf>, Option<String>),
}

/// Sees what is copied here.
struct Watch {
    from: Reader,
    /// Password managers mark their entries with it.
    secret: u32,
}

impl Watch {
    /// What was copied, if it is anything for the other devices. If something else is copied
    /// meanwhile, `other` says so.
    fn what(&self, other: &mut Option<Event>) -> Result<Option<Found>> {
        let (atoms, known) = (&self.from.atoms, &self.from.known);
        let mut get = |kind: u32, most: usize| -> Result<Option<Vec<u8>>> {
            Ok(match self.from.fetch(atoms.CLIPBOARD, kind, most)? {
                Fetched::All(bytes) => Some(bytes),
                Fetched::Nothing => Some(vec![]),
                Fetched::Other(e) => {
                    *other = Some(e);
                    None
                }
            })
        };
        let Some(there) = get(atoms.TARGETS, offer::MOST)? else { return Ok(None) };
        let there = offer::kinds(&there);
        if there.contains(&self.secret) {
            return Ok(None);
        }
        // Nothing is asked for that is not there: some hand over what they have, whatever it is.
        let text = known.text(&there);
        if let Some(kind) = atoms.files(&there) {
            let Some(list) = get(kind, offer::MOST)? else { return Ok(None) };
            let files = drag::files_of(&list);
            if !files.is_empty() {
                let text = text.and_then(|kind| Some(known.read(kind, get(kind, MAX_TEXT).ok()??)));
                return Ok(Some(Found::Files(files, text)));
            }
        }
        if let Some(kind) = text {
            let Some(text) = get(kind, MAX_TEXT)? else { return Ok(None) };
            if !text.is_empty() {
                return Ok(Some(Found::Text(known.read(kind, text))));
            }
        }
        let Some(kind) = known.picture(&there) else { return Ok(None) };
        let Some(picture) = get(kind, offer::MOST)?.filter(|p| !p.is_empty()) else { return Ok(None) };
        let (size, dots) = copies::unpack(&picture)?;
        Ok(Some(Found::Picture(size, dots)))
    }
}

/// `ours`: to know it again, if arboard has it.
fn put(offer: &Option<Offer>, writer: &mut arboard::Clipboard, ours: &Mutex<Option<u64>>, png: Result<Vec<u8>>) {
    let r = png.and_then(|png| match offer {
        Some(o) => o.put(Has::Picture(Arc::new(png))),
        None => {
            let ((w, h), dots) = copies::unpack(&png)?;
            *ours.lock() = Some(mark(&dots));
            Ok(writer.set_image(ImageData { width: w as usize, height: h as usize, bytes: dots.into() })?)
        }
    });
    if let Err(e) = r {
        tracing::warn!("cannot put a picture into the clipboard: {e:#}");
    }
}

fn put_files(offer: &Option<Offer>, writer: &mut arboard::Clipboard, files: Files) {
    let r = match offer {
        Some(o) => o.put(Has::Files(files)),
        None => files().and_then(|f| Ok(writer.set().file_list(&f)?)),
    };
    if let Err(e) = r {
        tracing::warn!("cannot put files into the clipboard: {e:#}");
    }
}
