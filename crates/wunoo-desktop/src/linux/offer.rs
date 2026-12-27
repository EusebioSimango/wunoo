//! What came from another device and can be pasted here: pictures, and files, see `paste.rs`.
//!
//! Large things in the clipboard, which is what pictures are. X11 hands them over in parts, the
//! next one as soon as the other program has taken the last. Whoever waits for them, or takes
//! them, has to be patient with it, as arboard is not.

use std::{
    collections::HashMap,
    os::fd::AsRawFd,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, bail, ensure};
use parking_lot::Mutex;
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, Property, SELECTION_NOTIFY_EVENT,
            SelectionNotifyEvent, SelectionRequestEvent, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use super::{drag, programs};

/// More than this goes over in parts, which are as large as this.
const PART: usize = 1 << 20;
/// So long another program may take for each of them.
const PATIENCE: Duration = Duration::from_secs(5);
/// So long it may take to begin, before it is asked once more. Some answer only one at a time and
/// forget about the others, and the desktop asks as well. Others are busy with making the picture.
const ANSWERS: [Duration; 3] = [Duration::from_secs(3), Duration::from_secs(6), Duration::from_secs(6)];
/// The same if somebody types and waits for it.
const SOON: [Duration; 2] = [Duration::from_millis(700), Duration::from_millis(1300)];
/// Nobody means to copy more.
pub const MOST: usize = 256 << 20;

x11rb::atom_manager! {
    pub Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        INCR,
        PNG: b"image/png",
        FILES: b"text/uri-list",
        // The same for file managers, which want to know whether they were copied or cut.
        COPIED: b"x-special/gnome-copied-files",
        WUNOO_DATA,
    }
}

impl Atoms {
    /// The kind that says where files are, among those that `there` are.
    pub fn files(&self, there: &[u32]) -> Option<u32> {
        [self.FILES, self.COPIED].into_iter().find(|k| there.contains(k))
    }
}

/// Says where they are, as soon as somebody wants to know.
pub type Files = Arc<dyn Fn() -> Result<Vec<PathBuf>> + Send + Sync>;

/// What can be pasted into any program here.
#[derive(Clone)]
pub enum Has {
    /// As PNG.
    Picture(Arc<Vec<u8>>),
    Files(Files),
}

impl Has {
    fn kinds(&self, a: &Atoms) -> Vec<u32> {
        // No text says where files are: the desktop would read it each time, to keep it.
        if let Has::Files(_) = self { vec![a.TARGETS, a.COPIED, a.FILES] } else { vec![a.TARGETS, a.PNG] }
    }

    /// The same as `kind`, if there is any.
    fn read(&self, kind: u32, a: &Atoms) -> Option<Arc<Vec<u8>>> {
        let files = match self {
            Has::Picture(png) => return (kind == a.PNG).then(|| png.clone()),
            Has::Files(f) if kind == a.COPIED || kind == a.FILES => f,
            Has::Files(_) => return None,
        };
        let files = files().inspect_err(|e| tracing::warn!("what was copied elsewhere cannot be pasted: {e:#}")).ok()?;
        let files = files.iter().map(|f| programs::address(f));
        let list = if kind == a.FILES {
            files.map(|f| f + "\r\n").collect()
        } else {
            [String::from("copy")].into_iter().chain(files).collect::<Vec<_>>().join("\n")
        };
        Some(Arc::new(list.into_bytes()))
    }
}

/// Has the clipboard for as long as nothing else is copied.
pub struct Offer {
    conn: Arc<RustConnection>,
    win: u32,
    atoms: Atoms,
    now: Arc<Mutex<Option<Has>>>,
}

/// What is on its way to another program, by its window and the place where it wants to have it.
type Leaving = HashMap<(u32, u32), Rest>;

struct Rest {
    kind: u32,
    all: Arc<Vec<u8>>,
    done: usize,
}

impl Offer {
    pub fn new() -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let atoms = Atoms::new(&conn)?.reply()?;
        let (win, root) = (conn.generate_id()?, conn.setup().roots[screen].root);
        conn.create_window(0, win, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())?;
        conn.flush()?;
        let (conn, now) = (Arc::new(conn), Arc::new(Mutex::new(None)));
        let (c, n) = (conn.clone(), now.clone());
        thread::Builder::new().name("clipboard-offer".into()).spawn(move || {
            let mut leaving = Leaving::new();
            while let Ok(e) = c.wait_for_event() {
                if let Err(e) = serve(&c, win, &atoms, &n, &mut leaving, e) {
                    tracing::debug!("cannot hand over what was copied: {e:#}");
                }
            }
        })?;
        Ok(Self { conn, win, atoms, now })
    }

    /// The window that has the clipboard then.
    pub fn window(&self) -> u32 {
        self.win
    }

    /// What is there to be pasted now, if nothing else was copied since.
    pub fn has(&self) -> Option<Has> {
        let owner = self.conn.get_selection_owner(self.atoms.CLIPBOARD).ok()?.reply().ok()?.owner;
        self.now.lock().clone().filter(|_| owner == self.win)
    }

    /// From now on until something else is copied.
    pub fn put(&self, has: Has) -> Result<()> {
        *self.now.lock() = Some(has);
        self.conn.set_selection_owner(self.win, self.atoms.CLIPBOARD, CURRENT_TIME)?;
        self.conn.flush()?;
        Ok(())
    }
}

fn serve(conn: &RustConnection, win: u32, a: &Atoms, now: &Mutex<Option<Has>>, leaving: &mut Leaving, e: Event) -> Result<()> {
    match e {
        Event::SelectionRequest(r) => answer(conn, a, now, leaving, &r)?,
        // The last part was taken.
        Event::PropertyNotify(p) if p.state == Property::DELETE => {
            let Some(rest) = leaving.get_mut(&(p.window, p.atom)) else { return Ok(()) };
            let part = &rest.all[rest.done..(rest.done + PART).min(rest.all.len())];
            conn.change_property8(PropMode::REPLACE, p.window, p.atom, rest.kind, part)?;
            rest.done += part.len();
            // An empty one says that this was all.
            if part.is_empty() {
                leaving.remove(&(p.window, p.atom));
                if !leaving.keys().any(|k| k.0 == p.window) {
                    conn.change_window_attributes(p.window, &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT))?;
                }
            }
        }
        Event::DestroyNotify(d) => leaving.retain(|k, _| k.0 != d.window),
        // Something else was copied, unless it was given back meanwhile.
        Event::SelectionClear(_) => {
            if conn.get_selection_owner(a.CLIPBOARD)?.reply()?.owner != win {
                *now.lock() = None;
            }
        }
        _ => {}
    }
    conn.flush()?;
    Ok(())
}

fn answer(conn: &RustConnection, a: &Atoms, now: &Mutex<Option<Has>>, leaving: &mut Leaving, r: &SelectionRequestEvent) -> Result<()> {
    let property = if r.property == NONE { r.target } else { r.property };
    let has = now.lock().clone();
    let there = if r.target == a.TARGETS && let Some(h) = &has {
        conn.change_property32(PropMode::REPLACE, r.requestor, property, AtomEnum::ATOM, &h.kinds(a))?;
        true
    } else if let Some(all) = has.and_then(|h| h.read(r.target, a)) {
        if all.len() <= PART {
            conn.change_property8(PropMode::REPLACE, r.requestor, property, r.target, &all)?;
        } else {
            // It is told whenever that program has taken a part, or is gone.
            let told = EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY;
            conn.change_window_attributes(r.requestor, &ChangeWindowAttributesAux::new().event_mask(told))?;
            conn.change_property32(PropMode::REPLACE, r.requestor, property, a.INCR, &[all.len() as u32])?;
            leaving.insert((r.requestor, property), Rest { kind: r.target, all, done: 0 });
        }
        true
    } else {
        false
    };
    let told = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: r.time,
        requestor: r.requestor,
        selection: r.selection,
        target: r.target,
        property: if there { property } else { NONE },
    };
    conn.send_event(false, r.requestor, EventMask::NO_EVENT, told)?;
    Ok(())
}

/// What came of [`Reader::fetch`].
pub enum Fetched {
    All(Vec<u8>),
    /// The program has nothing of this kind after all.
    Nothing,
    /// Something else was copied before all of it was here, as this says.
    Other(Event),
}

/// Reads what other programs have copied.
pub struct Reader {
    pub conn: RustConnection,
    pub root: u32,
    pub atoms: Atoms,
    pub known: Kinds,
    answers: &'static [Duration],
}

impl Reader {
    pub fn new(conn: RustConnection, screen: usize) -> Result<Self> {
        let (atoms, known, root) = (Atoms::new(&conn)?.reply()?, Kinds::new(&conn)?, conn.setup().roots[screen].root);
        Ok(Self { conn, root, atoms, known, answers: &ANSWERS })
    }

    /// What `from` has, such as the clipboard, as `kind`, unless it is larger than `most`.
    pub fn fetch(&self, from: u32, kind: u32, most: usize) -> Result<Fetched> {
        let mut asked = vec![];
        let got = self.wait((from, kind), most, &mut asked);
        for win in asked {
            self.conn.destroy_window(win)?;
        }
        self.conn.flush()?;
        got
    }

    /// `asked` gets a window for each time that it was asked for, so that an answer to the first
    /// that comes late is not taken for one to the second.
    fn wait(&self, (from, kind): (u32, u32), most: usize, asked: &mut Vec<u32>) -> Result<Fetched> {
        let (conn, a) = (&self.conn, &self.atoms);
        let take = |win: u32| -> Result<_> {
            // That it is taken away asks for the next part.
            let r = conn.get_property(true, win, a.WUNOO_DATA, AtomEnum::ANY, 0, u32::MAX / 4)?.reply()?;
            conn.flush()?;
            Ok(r)
        };
        let mut parts: Option<(u32, Vec<u8>)> = None;
        let (mut much, mut other) = (0, None);
        for &patience in self.answers {
            let win = conn.generate_id()?;
            let how = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
            conn.create_window(0, win, self.root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &how)?;
            asked.push(win);
            conn.convert_selection(win, from, kind, a.WUNOO_DATA, CURRENT_TIME)?;
            while let Some(e) = next(conn, if parts.is_some() { PATIENCE } else { patience })? {
                match e {
                    // Even so the last part is taken: there are programs that wait for that and do
                    // nothing else until then, for nobody.
                    Event::XfixesSelectionNotify(_) if parts.is_some() => other = Some(e),
                    Event::XfixesSelectionNotify(_) => return Ok(Fetched::Other(e)),
                    Event::SelectionNotify(n) if parts.is_none() && asked.contains(&n.requestor) => {
                        if n.property == NONE {
                            return Ok(Fetched::Nothing);
                        }
                        let r = take(n.requestor)?;
                        if r.type_ != a.INCR {
                            ensure!(r.value.len() <= most, "it is too large");
                            return Ok(Fetched::All(r.value));
                        }
                        parts = Some((n.requestor, vec![]));
                    }
                    Event::PropertyNotify(p) if p.atom == a.WUNOO_DATA && p.state == Property::NEW_VALUE => {
                        let Some((_, all)) = parts.as_mut().filter(|(win, _)| *win == p.window) else { continue };
                        let part = take(p.window)?.value;
                        much += part.len();
                        match other {
                            Some(e) if part.is_empty() => return Ok(Fetched::Other(e)),
                            _ if part.is_empty() => {
                                ensure!(much <= most, "it is too large");
                                return Ok(Fetched::All(std::mem::take(all)));
                            }
                            // Nobody wants it, and it takes no room.
                            _ if much > most => all.clear(),
                            _ => all.extend(part),
                        }
                    }
                    _ => {}
                }
            }
            if parts.is_some() {
                break;
            }
        }
        match other {
            Some(e) => Ok(Fetched::Other(e)),
            None => bail!("the program that has it does not hand it over"),
        }
    }
}

/// The kinds of data that programs know, by their names there.
pub struct Kinds {
    /// The best one first. The last one is not UTF-8.
    texts: [u32; 4],
    pictures: [u32; 4],
}

impl Kinds {
    pub fn new(conn: &RustConnection) -> Result<Self> {
        let all = |names: [&str; 4]| -> Result<[u32; 4]> {
            let mut atoms = [NONE; 4];
            for (a, n) in atoms.iter_mut().zip(names) {
                *a = conn.intern_atom(false, n.as_bytes())?.reply()?.atom;
            }
            Ok(atoms)
        };
        Ok(Self {
            texts: all(["UTF8_STRING", "text/plain;charset=utf-8", "text/plain", "STRING"])?,
            pictures: all(["image/png", "image/jpeg", "image/webp", "image/bmp"])?,
        })
    }

    /// The best kind of text among those that `there` are.
    pub fn text(&self, there: &[u32]) -> Option<u32> {
        self.texts.iter().find(|k| there.contains(k)).copied()
    }

    pub fn picture(&self, there: &[u32]) -> Option<u32> {
        self.pictures.iter().find(|k| there.contains(k)).copied()
    }

    /// What such a text says.
    pub fn read(&self, kind: u32, bytes: Vec<u8>) -> String {
        if kind == self.texts[3] {
            return bytes.into_iter().map(char::from).collect();
        }
        String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    }
}

/// Which kinds there are of what was copied, if that is what these bytes say.
pub fn kinds(bytes: &[u8]) -> Vec<u32> {
    bytes.as_chunks::<4>().0.iter().map(|k| u32::from_ne_bytes(*k)).collect()
}

/// What can be pasted.
#[derive(Default)]
pub struct Had {
    /// A text beside them only says where they are.
    pub files: Vec<PathBuf>,
    pub text: Option<String>,
    /// If it is neither.
    pub picture: Option<Vec<u8>>,
    /// With the middle button.
    pub marked: Option<String>,
}

impl Had {
    /// Now, while somebody types and waits for it. If only `marked` counts, no more than that.
    pub fn now(marked: bool) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let r = Reader { answers: &SOON, ..Reader::new(conn, screen)? };
        let get = |from: u32, kind: u32| -> Result<Option<Vec<u8>>> {
            Ok(match r.fetch(from, kind, MOST)? {
                Fetched::All(bytes) => Some(bytes),
                _ => None,
            })
        };
        let there = |from: u32| -> Result<Vec<u32>> { Ok(get(from, r.atoms.TARGETS)?.map(|t| kinds(&t)).unwrap_or_default()) };
        // Nothing is asked for that is not there: some hand over what they have, whatever it is.
        let text = |from: u32, there: &[u32]| -> Result<Option<String>> {
            let Some(kind) = r.known.text(there) else { return Ok(None) };
            Ok(get(from, kind)?.map(|t| r.known.read(kind, t)))
        };
        let (copied, primary) = (r.atoms.CLIPBOARD, AtomEnum::PRIMARY.into());
        let kinds = if marked { vec![] } else { there(copied)? };
        let mut had = Self::default();
        if let Some(kind) = r.atoms.files(&kinds) && let Some(list) = get(copied, kind)? {
            had.files = drag::files_of(&list);
        }
        if had.files.is_empty() {
            had.text = text(copied, &kinds)?;
        }
        if had.files.is_empty() && had.text.is_none() && let Some(kind) = r.known.picture(&kinds) {
            had.picture = get(copied, kind)?;
        }
        had.marked = there(primary).and_then(|kinds| text(primary, &kinds)).ok().flatten();
        Ok(had)
    }
}

/// None if nothing happens for so long.
fn next(conn: &RustConnection, at_most: Duration) -> Result<Option<Event>> {
    conn.flush()?;
    let until = Instant::now() + at_most;
    loop {
        if let Some(e) = conn.poll_for_event()? {
            return Ok(Some(e));
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        let mut p = libc::pollfd { fd: conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one of them.
        unsafe { libc::poll(&mut p, 1, left.as_micros().div_ceil(1000) as i32) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a display that nobody uses: `DISPLAY=:98 cargo test … -- --ignored`.
    #[test]
    #[ignore]
    fn what_is_large_comes_in_parts_and_all_of_it() {
        let offer = Offer::new().unwrap();
        let (conn, screen) = x11rb::connect(None).unwrap();
        let r = Reader::new(conn, screen).unwrap();
        let fetch = |kind: u32, most: usize| r.fetch(r.atoms.CLIPBOARD, kind, most);
        // Nothing, one part, exactly two, and far more than one request of X11 can hold.
        for size in [0, 1000, 2 * PART, 40_000_000] {
            let all: Vec<u8> = (0..size).map(|i| (i ^ (i >> 9)) as u8).collect();
            offer.put(Has::Picture(Arc::new(all.clone()))).unwrap();
            let owner = r.conn.get_selection_owner(r.atoms.CLIPBOARD).unwrap().reply().unwrap().owner;
            assert_eq!(owner, offer.window());
            let since = Instant::now();
            let Fetched::All(got) = fetch(r.atoms.PNG, MOST).unwrap() else { panic!("{size}") };
            assert!(got == all, "{size}: {} came", got.len());
            println!("{size} in {:?}", since.elapsed());
        }
        // More than is wanted is taken all the same, and the next one gets it as well.
        assert!(fetch(r.atoms.PNG, 5 * PART).is_err());
        assert!(matches!(fetch(r.atoms.PNG, MOST).unwrap(), Fetched::All(b) if b.len() == 40_000_000));
        assert!(matches!(fetch(r.atoms.INCR, MOST).unwrap(), Fetched::Nothing));
        // Whoever copies next has it.
        arboard::Clipboard::new().unwrap().set_text("text").unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(offer.now.lock().is_none());
    }

    #[test]
    #[ignore]
    fn where_files_are_is_asked_only_once_somebody_wants_to_know() {
        let offer = Offer::new().unwrap();
        let (conn, screen) = x11rb::connect(None).unwrap();
        let r = Reader::new(conn, screen).unwrap();
        let get = |kind: u32| match r.fetch(r.atoms.CLIPBOARD, kind, MOST).unwrap() {
            Fetched::All(all) => Some(all),
            _ => None,
        };
        let (asked, there) = (Arc::new(Mutex::new(0)), vec![PathBuf::from("/tmp/a b"), "/tmp/\u{e7}".into()]);
        let (a, t) = (asked.clone(), there.clone());
        offer
            .put(Has::Files(Arc::new(move || {
                *a.lock() += 1;
                Ok(t.clone())
            })))
            .unwrap();
        assert_eq!(kinds(&get(r.atoms.TARGETS).unwrap()), [r.atoms.TARGETS, r.atoms.COPIED, r.atoms.FILES]);
        assert!(get(r.atoms.PNG).is_none() && *asked.lock() == 0);
        assert_eq!(get(r.atoms.FILES).unwrap(), b"file:///tmp/a%20b\r\nfile:///tmp/%C3%A7\r\n");
        assert_eq!(get(r.atoms.COPIED).unwrap(), b"copy\nfile:///tmp/a%20b\nfile:///tmp/%C3%A7");
        let had = Had::now(false).unwrap();
        assert!(matches!(offer.has(), Some(Has::Files(_))) && Had::now(true).unwrap().files.is_empty());
        assert!(had.files == there && had.text.is_none() && had.picture.is_none());
        // They are gone by now.
        offer.put(Has::Files(Arc::new(|| bail!("gone")))).unwrap();
        assert!(get(r.atoms.FILES).is_none());
    }

    /// As `xclip` does it: whoever asks while another is served hears nothing.
    #[test]
    #[ignore]
    fn who_forgets_about_it_is_asked_again() {
        let (conn, screen) = x11rb::connect(None).unwrap();
        let (a, root) = (Atoms::new(&conn).unwrap().reply().unwrap(), conn.setup().roots[screen].root);
        let c = conn;
        let win = c.generate_id().unwrap();
        c.create_window(0, win, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new()).unwrap();
        c.set_selection_owner(win, a.CLIPBOARD, CURRENT_TIME).unwrap();
        c.flush().unwrap();
        thread::spawn(move || {
            let (now, mut leaving, mut asked) = (Mutex::new(Some(Has::Picture(Arc::new(vec![7; 3 * PART])))), Leaving::new(), 0);
            while let Ok(e) = c.wait_for_event() {
                // Others look at what was copied as well.
                asked += i32::from(matches!(&e, Event::SelectionRequest(r) if r.target == a.PNG));
                if asked > 1 {
                    serve(&c, win, &a, &now, &mut leaving, e).unwrap();
                }
            }
        });
        let r = Reader::new(x11rb::connect(None).unwrap().0, screen).unwrap();
        let since = Instant::now();
        let Fetched::All(got) = r.fetch(a.CLIPBOARD, a.PNG, MOST).unwrap() else { panic!() };
        assert!(got.len() == 3 * PART && since.elapsed() >= ANSWERS[0]);
    }
}
