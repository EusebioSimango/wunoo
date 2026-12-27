//! Notices when something is dragged with the mouse, in whatever program, and takes it if it is
//! let go over a place that stands for another device. All programs of X11 do it in the same way:
//! whoever drags something has the selection `XdndSelection` meanwhile, and tells the window
//! below the pointer about it. With Wayland nobody else learns of it.

use std::{
    ffi::OsString,
    fs::{self, DirBuilder, File},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStringExt,
            fs::DirBuilderExt,
        },
    },
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        randr::ConnectionExt as _,
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::{
            AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, KeyButMask, PropMode, Property,
            SelectionNotifyEvent, StackMode, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use super::{programs, screen::Area};

/// As often it is looked where the pointer is, as long as something is dragged.
const LOOK: Duration = Duration::from_millis(16);
/// After the button is up, so long the program has to say that it was let go here.
const LETS_GO: Duration = Duration::from_millis(600);
/// What is let go here may be on its way for so long.
const COMES: Duration = Duration::from_secs(5);
/// And so long, if the program has to make a file of it first. It may have to load it.
const MAKES: Duration = Duration::from_secs(30);
/// Which signal tells of a lease that has to end. `libc` has no name for it on most computers.
const F_SETSIG: i32 = 10;
/// Nobody means to send a longer text.
const MOST: usize = 4 << 20;
/// A picture may be larger.
const LARGE: usize = 128 << 20;
/// A file has not grown for so long, and nobody has it open to write into it, so all of it is
/// there. Not all disks can tell who has: then it takes longer.
const STILL: Duration = Duration::from_millis(120);
const LONG_STILL: Duration = Duration::from_millis(1500);

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        XdndAware,
        XdndSelection,
        XdndPosition,
        XdndStatus,
        XdndDrop,
        XdndFinished,
        XdndActionCopy,
        XdndDirectSave0,
        TARGETS,
        INCR,
        WUNOO_DRAGGED,
        LIST: b"text/uri-list",
        PAGE: b"text/x-moz-url",
        UTF8_STRING,
        PLAIN: b"text/plain;charset=utf-8",
        BYTES: b"application/octet-stream",
        PNG: b"image/png",
        PATH: b"text/plain",
    }
}

/// What is dragged.
#[derive(Debug, Clone, PartialEq)]
pub enum Goods {
    Files(Vec<PathBuf>),
    Page { url: String, title: String },
    Text(String),
    /// Something that becomes a file only when it is let go, such as a picture out of a page or
    /// what came with a mail.
    Promise,
    /// Then this is it.
    Made(Made),
}

/// A file that has no name on the disk, so nothing of it is left once it was sent.
#[derive(Debug, Clone)]
pub struct Made {
    pub name: String,
    pub file: Arc<File>,
}

impl PartialEq for Made {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.file, &other.file)
    }
}

pub enum News {
    /// Somebody drags something that another device could take, and the pointer is there. The
    /// monitors are without what the desktop has at their edges.
    Begun { goods: Goods, at: (i32, i32), rooms: Vec<Area> },
    /// It is there now.
    At(i32, i32),
    /// It was let go over the place with this name.
    Dropped(Place, Goods),
    /// It is over, however it ended.
    Over,
}

/// A name for a place, for whoever makes them.
pub type Place = usize;

struct Places {
    all: Vec<(Place, Area)>,
    above: Vec<u32>,
}

/// Has a thread of its own, which waits for the display.
pub struct Drags {
    /// None only when it ends.
    tx: Option<mpsc::Sender<Places>>,
    conn: Arc<RustConnection>,
    win: u32,
}

impl Drags {
    pub fn new(news: impl Fn(News) + Send + 'static) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn)?.reply()?;
        conn.xfixes_query_version(5, 0)?.reply()?;
        let win = conn.generate_id()?;
        let how = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        conn.create_window(0, win, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &how)?;
        let owner = SelectionEventMask::SET_SELECTION_OWNER | SelectionEventMask::SELECTION_WINDOW_DESTROY | SelectionEventMask::SELECTION_CLIENT_CLOSE;
        conn.xfixes_select_selection_input(win, atoms.XdndSelection, owner)?;
        conn.flush()?;
        let conn = Arc::new(conn);
        let (tx, rx) = mpsc::channel();
        let work = Work { conn: conn.clone(), screen, root, win, a: atoms, news, places: vec![], shown: 0, now: None };
        thread::Builder::new().name("drags".into()).spawn(move || work.run(&rx))?;
        Ok(Self { tx: Some(tx), conn, win })
    }

    /// Where something can be let go from now on, in dots of the screen. They lie over the windows
    /// `above`, and those over everything else.
    pub fn places(&self, all: Vec<(Place, Area)>, above: Vec<u32>) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Places { all, above });
        }
        self.wake();
    }

    /// The thread waits for the display.
    fn wake(&self) {
        let _ = self.conn.send_event(false, self.win, EventMask::NO_EVENT, ClientMessageEvent::new(32, self.win, NONE, [0; 5]));
        let _ = self.conn.flush();
    }
}

impl Drop for Drags {
    fn drop(&mut self) {
        self.tx = None;
        self.wake();
    }
}

struct Work<F> {
    conn: Arc<RustConnection>,
    screen: usize,
    root: u32,
    win: u32,
    a: Atoms,
    news: F,
    /// The windows that take it. Nobody sees them, they only lie over what is drawn there.
    places: Vec<(u32, Place)>,
    /// So many of them are there now.
    shown: usize,
    now: Option<Drag>,
}

/// While something is dragged.
struct Drag {
    /// Which kinds of it are there, once that is known.
    kinds: Option<Vec<u32>>,
    /// What is on its way here, and the parts of it, if it comes in such.
    gets: Option<(u32, Option<Vec<u8>>)>,
    goods: Option<Goods>,
    at: Option<(i32, i32)>,
    /// Since when no button is held any more.
    up: Option<Instant>,
    /// It was let go over a place, and is on its way here.
    dropped: Option<Early>,
    /// The program was told where to put it.
    saves: Option<Saves>,
}

impl Drag {
    fn has(&self, kind: u32) -> bool {
        self.kinds.as_ref().is_some_and(|all| all.contains(&kind))
    }
}

#[derive(Clone, Copy)]
struct Early {
    place: Place,
    /// The windows of that program, and of the place.
    from: u32,
    on: u32,
    since: Instant,
}

impl<F: Fn(News)> Work<F> {
    fn run(mut self, rx: &mpsc::Receiver<Places>) {
        loop {
            let done = match self.next() {
                Ok(Some(e)) => self.event(e),
                Ok(None) => self.look(),
                Err(e) => return tracing::debug!("nobody notices any more what is dragged: {e:#}"),
            };
            if let Err(e) = done {
                tracing::debug!("lost sight of what is dragged: {e:#}");
                self.over();
            }
            loop {
                match rx.try_recv() {
                    Ok(p) => {
                        if let Err(e) = self.put(&p) {
                            tracing::warn!("nothing can be dropped on a device: {e:#}");
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
        }
    }

    /// None if it is time to look where the pointer is.
    fn next(&self) -> Result<Option<Event>> {
        self.conn.flush()?;
        if let Some(e) = self.conn.poll_for_event()? {
            return Ok(Some(e));
        }
        let wait = if self.now.is_some() { LOOK.as_millis() as i32 } else { -1 };
        let mut p = libc::pollfd { fd: self.conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one of them.
        unsafe { libc::poll(&mut p, 1, wait) };
        Ok(self.conn.poll_for_event()?)
    }

    fn event(&mut self, e: Event) -> Result<()> {
        let a = self.a;
        match e {
            Event::XfixesSelectionNotify(n) if n.owner == NONE => {
                // It is over, if nothing of it is still on its way here.
                if self.now.as_ref().is_some_and(|d| d.dropped.is_none()) {
                    self.over();
                }
            }
            Event::XfixesSelectionNotify(_) => {
                self.over();
                // Nothing can be seen through a window if nobody puts the picture together.
                let puts = self.conn.intern_atom(false, format!("_NET_WM_CM_S{}", self.screen).as_bytes())?.reply()?.atom;
                if self.conn.get_selection_owner(puts)?.reply()?.owner != NONE {
                    self.now = Some(Drag { kinds: None, gets: None, goods: None, at: None, up: None, dropped: None, saves: None });
                    self.get(a.TARGETS)?;
                }
            }
            Event::SelectionNotify(n) => self.comes(&n)?,
            Event::PropertyNotify(p) if p.atom == a.WUNOO_DRAGGED && p.state == Property::NEW_VALUE => {
                let Some((kind, Some(mut all))) = self.now.as_mut().and_then(|d| d.gets.take_if(|g| g.1.is_some())) else { return Ok(()) };
                let part = self.take()?.1;
                let end = part.is_empty();
                all.extend(part);
                if end || all.len() > if kind == a.BYTES || kind == a.PNG { LARGE } else { MOST } {
                    self.has(kind, &all)?;
                } else if let Some(d) = &mut self.now {
                    d.gets = Some((kind, Some(all)));
                }
            }
            Event::ClientMessage(m) if m.type_ == a.XdndPosition => {
                let from = m.data.as_data32()[0];
                let takes = self.now.as_ref().is_some_and(|d| d.goods.is_some() || d.gets.is_some());
                // It wants to hear of every movement, and only copies.
                let say = [m.window, u32::from(takes) | 2, 0, 0, if takes { a.XdndActionCopy } else { NONE }];
                self.conn.send_event(false, from, EventMask::NO_EVENT, ClientMessageEvent::new(32, from, a.XdndStatus, say))?;
            }
            Event::ClientMessage(m) if m.type_ == a.XdndDrop => {
                let (from, place) = (m.data.as_data32()[0], self.places.iter().find(|p| p.0 == m.window).map(|p| p.1));
                let (Some(d), Some(place)) = (&mut self.now, place) else { return self.finish(from, m.window, false) };
                let early = Early { place, from, on: m.window, since: Instant::now() };
                if d.goods.is_none() && d.gets.is_some() {
                    d.dropped = Some(early);
                    return Ok(());
                }
                if d.goods == Some(Goods::Promise) {
                    d.dropped = Some(early);
                    return self.save(from);
                }
                let goods = d.goods.take();
                self.finish(from, m.window, goods.is_some())?;
                if let Some(g) = goods {
                    (self.news)(News::Dropped(place, g));
                }
                self.now = None;
                (self.news)(News::Over);
            }
            _ => {}
        }
        Ok(())
    }

    /// Lets the program know what became of it.
    fn finish(&self, from: u32, place: u32, taken: bool) -> Result<()> {
        let say = [place, taken.into(), if taken { self.a.XdndActionCopy } else { NONE }, 0, 0];
        self.conn.send_event(false, from, EventMask::NO_EVENT, ClientMessageEvent::new(32, from, self.a.XdndFinished, say))?;
        Ok(())
    }

    /// Where the pointer is, and whether it still drags something.
    fn look(&mut self) -> Result<()> {
        let Some(d) = &mut self.now else { return Ok(()) };
        if let Some(e) = d.dropped {
            if let Some(s) = &mut d.saves
                && d.gets.is_none()
                && let Some(file) = s.done()
            {
                let name = s.name.clone();
                return self.made(name, file);
            }
            if e.since.elapsed() > if d.saves.is_some() { MAKES } else { COMES } {
                self.finish(e.from, e.on, false)?;
                self.over();
            }
            return Ok(());
        }
        let p = self.conn.query_pointer(self.root)?.reply()?;
        let at = (p.root_x.into(), p.root_y.into());
        let held = p.mask & (KeyButMask::BUTTON1 | KeyButMask::BUTTON2 | KeyButMask::BUTTON3) != KeyButMask::from(0u16);
        if held {
            d.up = None;
            if d.at.replace(at) != Some(at) && d.goods.is_some() {
                (self.news)(News::At(at.0, at.1));
            }
        } else if d.up.get_or_insert_with(Instant::now).elapsed() > LETS_GO {
            self.over();
        }
        Ok(())
    }

    fn over(&mut self) {
        if self.now.take().is_some_and(|d| d.goods.is_some()) {
            (self.news)(News::Over);
        }
    }

    /// Tells the program where to put it. Browsers and mail programs do that for the desktop, too.
    fn save(&mut self, from: u32) -> Result<()> {
        let a = self.a;
        let r = self.conn.get_property(false, from, a.XdndDirectSave0, AtomEnum::ANY, 0, 1024)?.reply()?;
        let s = Saves::new(&for_saves()?, &name(&String::from_utf8_lossy(&r.value)))?;
        self.conn.change_property8(PropMode::REPLACE, from, a.XdndDirectSave0, a.PATH, programs::address(&s.dir.join(&s.name)).as_bytes())?;
        if let Some(d) = &mut self.now {
            d.saves = Some(s);
        }
        self.get(a.XdndDirectSave0)
    }

    /// It is a file now.
    fn made(&mut self, name: String, file: File) -> Result<()> {
        let Some(e) = self.now.take().and_then(|d| d.dropped) else { return Ok(()) };
        (self.news)(News::Dropped(e.place, Goods::Made(Made { name, file: Arc::new(file) })));
        (self.news)(News::Over);
        self.finish(e.from, e.on, true)
    }

    /// Asks the program for what it drags, as `kind`.
    fn get(&mut self, kind: u32) -> Result<()> {
        self.conn.convert_selection(self.win, self.a.XdndSelection, kind, self.a.WUNOO_DRAGGED, CURRENT_TIME)?;
        if let Some(d) = &mut self.now {
            d.gets = Some((kind, None));
        }
        Ok(())
    }

    /// Its kind, and what there is of it. That it is taken away asks for the next part.
    fn take(&self) -> Result<(u32, Vec<u8>)> {
        let r = self.conn.get_property(true, self.win, self.a.WUNOO_DRAGGED, AtomEnum::ANY, 0, u32::MAX / 4)?.reply()?;
        self.conn.flush()?;
        Ok((r.type_, r.value))
    }

    fn comes(&mut self, n: &SelectionNotifyEvent) -> Result<()> {
        if self.now.as_mut().is_none_or(|d| d.gets.take_if(|g| g.0 == n.target).is_none()) {
            return Ok(());
        }
        let (kind, all) = if n.property == NONE { (NONE, vec![]) } else { self.take()? };
        if kind == self.a.INCR {
            if let Some(d) = &mut self.now {
                d.gets = Some((n.target, Some(vec![])));
            }
            return Ok(());
        }
        self.has(n.target, &all)
    }

    /// All of it is here.
    fn has(&mut self, kind: u32, all: &[u8]) -> Result<()> {
        let a = self.a;
        let Some(d) = &mut self.now else { return Ok(()) };
        // It was told where to put it.
        if let Some(s) = &d.saves {
            if kind == a.XdndDirectSave0 && all.first() == Some(&b'S') {
                return Ok(());
            }
            if kind != a.XdndDirectSave0 && !all.is_empty() && all.len() <= LARGE {
                let name = if kind == a.PNG { Path::new(&s.name).with_extension("png").display().to_string() } else { s.name.clone() };
                return self.made(name, in_memory(all)?);
            }
            // It does not do that. Some have it ready instead.
            let order = [a.XdndDirectSave0, a.BYTES, a.PNG];
            let after = order.iter().position(|k| *k == kind).map_or(order.len(), |i| i + 1);
            return match order[after..].iter().copied().find(|k| d.has(*k)) {
                Some(k) => self.get(k),
                None => {
                    if let Some(e) = d.dropped {
                        self.finish(e.from, e.on, false)?;
                    }
                    self.over();
                    Ok(())
                }
            };
        }
        if kind == a.TARGETS {
            d.kinds = Some(all.as_chunks::<4>().0.iter().map(|k| u32::from_ne_bytes(*k)).collect());
        } else {
            d.goods = match kind {
                k if k == a.LIST => of_list(all),
                k if k == a.PAGE => of_page(all),
                _ => of_text(&String::from_utf8_lossy(all)),
            };
        }
        // A picture in a page has an address, too, or belongs to a link. But whoever drags it means
        // what is to be seen below the pointer. Those that have files ready give all of them.
        let promised = d.has(a.XdndDirectSave0);
        if promised && !matches!(d.goods, Some(Goods::Files(_))) {
            d.goods = (kind == a.LIST || !d.has(a.LIST)).then_some(Goods::Promise);
        }
        if let Some(g) = d.goods.clone() {
            if let (Goods::Promise, Some(e)) = (&g, d.dropped) {
                return self.save(e.from);
            }
            if let Some(e) = d.dropped {
                self.finish(e.from, e.on, true)?;
                (self.news)(News::Dropped(e.place, g));
                self.now = None;
                (self.news)(News::Over);
                return Ok(());
            }
            let p = self.conn.query_pointer(self.root)?.reply()?;
            (self.news)(News::Begun { goods: g, at: (p.root_x.into(), p.root_y.into()), rooms: self.rooms()? });
            return Ok(());
        }
        // The next best kind that there is. A page has its title in one of its own. The files in a
        // list may be on another computer, or thrown away: then nobody wants their addresses either.
        let order = if promised { [a.LIST; 4] } else { [a.PAGE, a.LIST, a.UTF8_STRING, a.PLAIN] };
        let after = order.iter().position(|k| *k == kind).map_or(0, |i| if kind == a.LIST { order.len() } else { i + 1 });
        let next = order[after..].iter().copied().find(|k| d.has(*k));
        match (next, d.dropped) {
            (Some(k), _) => self.get(k),
            (None, Some(e)) => {
                self.finish(e.from, e.on, false)?;
                self.now = None;
                Ok(())
            }
            (None, None) => Ok(()),
        }
    }

    /// The monitors, without what the desktop has at their edges.
    fn rooms(&self) -> Result<Vec<Area>> {
        let numbers = |name: &str| -> Result<Vec<u32>> {
            let a = self.conn.intern_atom(false, name.as_bytes())?.reply()?.atom;
            let r = self.conn.get_property(false, self.root, a, AtomEnum::CARDINAL, 0, 1024)?.reply()?;
            Ok(r.value32().map(Iterator::collect).unwrap_or_default())
        };
        let desktop = numbers("_NET_CURRENT_DESKTOP")?.first().copied().unwrap_or(0);
        // GNOME says it for each monitor, all others for all of them together.
        let mut free = numbers(&format!("_GTK_WORKAREAS_D{desktop}"))?;
        if free.is_empty() {
            free = numbers("_NET_WORKAREA")?;
        }
        let free: Vec<Area> = free.as_chunks::<4>().0.iter().map(|a| (a[0] as i16, a[1] as i16, a[2] as u16, a[3] as u16)).collect();
        let all = self.conn.randr_get_monitors(self.root, true)?.reply()?.monitors;
        Ok(all.iter().map(|m| without_edges((m.x, m.y, m.width, m.height), &free)).collect())
    }

    fn put(&mut self, Places { all, above }: &Places) -> Result<()> {
        let c = &self.conn;
        for w in above {
            c.configure_window(*w, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
        }
        while self.places.len() < all.len() {
            let w = c.generate_id()?;
            c.create_window(0, w, self.root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new().override_redirect(1))?;
            // The version of all that.
            c.change_property32(PropMode::REPLACE, w, self.a.XdndAware, AtomEnum::ATOM, &[5])?;
            // Some take no notice of a window without a name.
            c.change_property8(PropMode::REPLACE, w, AtomEnum::WM_NAME, AtomEnum::STRING, b"Wunoo")?;
            self.places.push((w, 0));
        }
        for ((w, name), (place, (x, y, wide, high))) in self.places.iter_mut().zip(all) {
            *name = *place;
            let at = ConfigureWindowAux::new().x(i32::from(*x)).y(i32::from(*y)).width(u32::from(*wide).max(1)).height(u32::from(*high).max(1));
            c.configure_window(*w, &at.stack_mode(StackMode::ABOVE))?;
            c.map_window(*w)?;
        }
        for (w, _) in self.places.iter().take(self.shown).skip(all.len()) {
            c.unmap_window(*w)?;
        }
        self.shown = all.len();
        Ok(())
    }
}

/// A folder for one file, which another program writes into it.
struct Saves {
    dir: PathBuf,
    name: String,
    /// How large it is, and since when.
    size: (u64, Instant),
}

impl Saves {
    fn new(within: &Path, name: &str) -> Result<Self> {
        let dir = within.join(format!(".wunoo-{}", wunoo_core::handoff::new_id()));
        DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Self { dir, name: name.into(), size: (0, Instant::now()) })
    }

    /// The file, as soon as all of it is there.
    fn done(&mut self) -> Option<File> {
        let file = File::open(self.dir.join(&self.name)).ok()?;
        let size = file.metadata().ok().filter(|m| m.is_file())?.len();
        if size != self.size.0 {
            self.size = (size, Instant::now());
        }
        // Some make an empty one first.
        let still = self.size.1.elapsed();
        let done = size > 0 && still > STILL && is_written(&file).map_or(still > LONG_STILL, |w| !w);
        done.then_some(file)
    }
}

/// Many browsers cannot write anywhere else.
fn for_saves() -> Result<PathBuf> {
    dirs::download_dir().filter(|d| d.is_dir()).or_else(dirs::home_dir).context("there is no place for it")
}

/// Whether some program has this file open to write into it, if that can be told.
fn is_written(f: &File) -> Option<bool> {
    let fd = f.as_raw_fd();
    // SAFETY: only numbers.
    unsafe {
        // The kernel lets nobody else change a file who has such a lease on it without a word, and
        // does not give any while somebody can. Should that happen in this very moment, the signal
        // is one that does nothing.
        if libc::fcntl(fd, F_SETSIG, libc::SIGURG) == 0 && libc::fcntl(fd, libc::F_SETLEASE, libc::F_RDLCK) == 0 {
            libc::fcntl(fd, libc::F_SETLEASE, libc::F_UNLCK);
            return Some(false);
        }
    }
    (io::Error::last_os_error().raw_os_error() == Some(libc::EAGAIN)).then_some(true)
}

impl Drop for Saves {
    fn drop(&mut self) {
        // Whoever has opened a file can still read it.
        for e in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let _ = fs::remove_file(e.path());
        }
        if let Err(e) = fs::remove_dir(&self.dir) {
            tracing::warn!("{} is left behind: {e}", self.dir.display());
        }
    }
}

/// What a program calls it, but no place outside the folder, and nothing hidden.
fn name(said: &str) -> String {
    let own = said.rsplit(['/', '\\']).next().unwrap_or_default();
    let own: String = own.chars().filter(|c| !c.is_control()).collect();
    let own = own.trim().trim_start_matches('.');
    // The longest that any disk takes, with room for a number in front of the ending.
    let (stem, end) = own.rsplit_once('.').filter(|(s, e)| !s.is_empty() && e.len() < 12).unwrap_or((own, ""));
    let stem: String = stem.char_indices().take_while(|(i, c)| i + c.len_utf8() <= 200).map(|(_, c)| c).collect();
    match (stem.trim(), end) {
        ("", _) => "Picture".into(),
        (s, "") => s.into(),
        (s, e) => format!("{s}.{e}"),
    }
}

/// A file without a place on any disk.
fn in_memory(all: &[u8]) -> Result<File> {
    // SAFETY: a new descriptor, which is ours.
    let mut f = unsafe {
        let fd = libc::memfd_create(c"wunoo".as_ptr(), libc::MFD_CLOEXEC);
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        File::from_raw_fd(fd)
    };
    f.write_all(all)?;
    Ok(f)
}

/// What is left of a monitor, if this is `free`.
fn without_edges(m: Area, free: &[Area]) -> Area {
    let both = |a: &Area| {
        let (x, y) = (i32::from(a.0.max(m.0)), i32::from(a.1.max(m.1)));
        let right = (i32::from(a.0) + i32::from(a.2)).min(i32::from(m.0) + i32::from(m.2));
        let below = (i32::from(a.1) + i32::from(a.3)).min(i32::from(m.1) + i32::from(m.3));
        (x as i16, y as i16, (right - x).max(0) as u16, (below - y).max(0) as u16)
    };
    let largest = free.iter().map(both).max_by_key(|a| u32::from(a.2) * u32::from(a.3));
    // Whoever says that hardly anything is left is wrong.
    largest.filter(|a| a.2 >= m.2 / 2 && a.3 >= m.3 / 2).unwrap_or(m)
}

/// A line for each, with addresses of files or of pages.
fn of_list(all: &[u8]) -> Option<Goods> {
    let files = files_of(all);
    if !files.is_empty() {
        return Some(Goods::Files(files));
    }
    let all = String::from_utf8_lossy(all);
    lines(&all).find(|l| is_page(l)).map(|l| Goods::Page { url: l.into(), title: String::new() })
}

/// Those of them that are files on this computer.
pub fn files_of(list: &[u8]) -> Vec<PathBuf> {
    lines(&String::from_utf8_lossy(list)).filter_map(file).collect()
}

fn lines(list: &str) -> impl Iterator<Item = &str> {
    list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// If it is an address and nothing else, it is meant as one.
fn of_text(text: &str) -> Option<Goods> {
    let t = text.trim();
    if is_page(t) && !t.contains(char::is_whitespace) {
        return Some(Goods::Page { url: t.into(), title: String::new() });
    }
    (!t.is_empty() && text.len() <= MOST).then(|| Goods::Text(text.into()))
}

fn is_page(address: &str) -> bool {
    ["http://", "https://"].iter().any(|s| address.get(..s.len()).is_some_and(|b| b.eq_ignore_ascii_case(s)))
}

/// Where that file is. It has to be on this computer.
fn file(address: &str) -> Option<PathBuf> {
    let at = address.strip_prefix("file:")?;
    let path = match at.strip_prefix("//") {
        // The name of a computer may stand before the path.
        Some(rest) => &rest[rest.find('/')?..],
        None => at,
    };
    path.starts_with('/').then(|| OsString::from_vec(programs::written(path)).into())
}

/// Two lines, the address and the title, in the way that Windows writes letters.
fn of_page(all: &[u8]) -> Option<Goods> {
    let text = String::from_utf16_lossy(&all.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>());
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(|l| l.trim_matches(['\0', ' ', '\t']));
    let url = lines.next().filter(|u| is_page(u))?.to_string();
    let title = lines.next().filter(|t| *t != url).unwrap_or_default().to_string();
    Some(Goods::Page { url, title })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_pages_and_nothing_else() {
        let list = |t: &str| of_list(t.as_bytes());
        let two = list("# two of them\r\nfile:///home/a/my%20trip%3B%20%C3%A7%C3%A3o.mp4\r\nfile://desk/tmp/b\r\n");
        assert_eq!(two, Some(Goods::Files(vec!["/home/a/my trip; \u{e7}\u{e3}o.mp4".into(), "/tmp/b".into()])));
        assert_eq!(list("file:/tmp/c\n"), Some(Goods::Files(vec!["/tmp/c".into()])));
        assert_eq!(list("https://a.b/c?d=%20e"), Some(Goods::Page { url: "https://a.b/c?d=%20e".into(), title: String::new() }));
        for other in ["", "trash:///a", "mailto:a@b.c", "file://", "file:a", "javascript:alert(1)", "ht", "smb://desk/a"] {
            assert_eq!(list(other), None, "{other}");
        }
        // Not every name of a file is made of letters.
        let Some(Goods::Files(odd)) = list("file:///tmp/%FF%FE") else { panic!() };
        assert_eq!(odd[0].as_os_str().as_encoded_bytes(), b"/tmp/\xff\xfe");
    }

    #[test]
    fn a_text_is_a_page_only_if_it_is_nothing_else() {
        let page = |u: &str| Some(Goods::Page { url: u.into(), title: String::new() });
        assert_eq!(of_text(" https://a.b/c?d=1\n"), page("https://a.b/c?d=1"));
        assert_eq!(of_text("see https://a.b"), Some(Goods::Text("see https://a.b".into())));
        assert_eq!(of_text("https://a.b and more"), Some(Goods::Text("https://a.b and more".into())));
        assert_eq!(of_text(" x "), Some(Goods::Text(" x ".into())));
        assert_eq!(of_text(" \n"), None);
    }

    #[test]
    fn whatever_a_program_calls_it_stays_in_the_folder() {
        for (said, is) in [
            ("p.png", "p.png"),
            ("My trip; \u{e7}\u{e3}o.jpg", "My trip; \u{e7}\u{e3}o.jpg"),
            ("../../.bashrc", "bashrc"),
            ("/etc/passwd", "passwd"),
            ("C:\\x\\y.gif", "y.gif"),
            ("a\0b\n.png", "ab.png"),
            ("", "Picture"),
            ("..", "Picture"),
            ("a/", "Picture"),
            (".png", "png"),
        ] {
            assert_eq!(name(said), is, "{said:?}");
        }
        let long = name(&format!("{}.jpeg", "\u{e7}".repeat(300)));
        assert!(long.ends_with("\u{e7}.jpeg") && long.len() <= 205, "{}", long.len());
    }

    #[test]
    fn a_file_is_there_once_nobody_writes_to_it() {
        let mut s = Saves::new(&std::env::temp_dir(), "p.png").unwrap();
        let (dir, path) = (s.dir.clone(), s.dir.join("p.png"));
        // As some do: an empty one first, and then what is in it.
        drop(File::create(&path).unwrap());
        thread::sleep(STILL * 2);
        assert!(s.done().is_none());
        let mut f = File::create(&path).unwrap();
        f.write_all(b"one").unwrap();
        assert!(s.done().is_none());
        f.write_all(b"two").unwrap();
        // As if it came slowly.
        thread::sleep(STILL * 2);
        assert!(s.done().is_none());
        assert_eq!(is_written(&File::open(&path).unwrap()), Some(true));
        drop(f);
        let end = Instant::now() + Duration::from_secs(5);
        let mut got = loop {
            if let Some(f) = s.done() {
                break f;
            }
            assert!(Instant::now() < end);
            thread::sleep(LOOK);
        };
        drop(s);
        // It can still be read, but nothing of it is left.
        assert!(!dir.exists());
        let mut all = String::new();
        io::Read::read_to_string(&mut got, &mut all).unwrap();
        assert_eq!(all, "onetwo");
    }

    #[test]
    fn a_monitor_without_what_the_desktop_has_at_its_edges() {
        let two = [(0, 32, 1920, 1048), (1990, 0, 1850, 1080)];
        assert_eq!(without_edges((0, 0, 1920, 1080), &two), (0, 32, 1920, 1048));
        assert_eq!(without_edges((1920, 0, 1920, 1080), &two), (1990, 0, 1850, 1080));
        // One for all of them together.
        assert_eq!(without_edges((1920, 0, 1920, 1080), &[(70, 32, 3770, 1048)]), (1920, 32, 1920, 1048));
        assert_eq!(without_edges((0, 0, 1366, 768), &[]), (0, 0, 1366, 768));
        assert_eq!(without_edges((0, 0, 1366, 768), &[(0, 0, 10, 10)]), (0, 0, 1366, 768));
    }

    #[test]
    fn a_page_brings_its_title() {
        let as_written = |t: &str| t.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let page = |t: &str| of_page(&as_written(t));
        assert_eq!(page("https://a.b/c\nA caf\u{e9} \u{1f600}"), Some(Goods::Page { url: "https://a.b/c".into(), title: "A caf\u{e9} \u{1f600}".into() }));
        // Some repeat the address instead of a title.
        assert_eq!(page("https://a.b/c\nhttps://a.b/c\0"), Some(Goods::Page { url: "https://a.b/c".into(), title: String::new() }));
        assert_eq!(page("file:///tmp/a\na"), None);
        assert_eq!(of_page(b"x"), None);
    }
}
