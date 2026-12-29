//! The folders of another device as a folder of this computer, so every program can open what is
//! there: the file manager, whoever attaches a file to a mail, or a player. Nothing is copied
//! before somebody reads it, and then only that part, see `far.rs` in the core.
//!
//! File managers show what is in pictures and films, and would read all of each for it. Their
//! helpers get the small picture here that the other device has of it anyway.
//!
//! If the other device allows it, files can also be changed here, see `change.rs` in the core. What
//! programs hide never goes over, see `own.rs`: many write aside what they save, and all of it goes
//! over at once when it gets its real name. The bin that file managers make in these folders is the
//! one of the other device: what they move there goes into that, and what they take out comes back.

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::{self, File},
    io,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use tokio::task::AbortHandle;
use wunoo_core::{COPIES, Entry, FarFile, FarWriter, Node, Seen, Unread, Why, folders, mark};

use super::{
    fuse::{self, About, Asked, Channel, Helper, Said, TOP, What},
    own::{self, Own, Thing, below},
};

/// For so long it is still true what is in a folder. Then it is asked again, which costs little if
/// it is.
const FRESH: Duration = Duration::from_secs(2);
/// So long a program waits for a device that gives no sign of life. If it gives any, only the link
/// is slow, and all will come.
const PATIENCE: Duration = Duration::from_secs(10);
/// So many folders are kept in mind.
const FOLDERS: usize = 300;
/// The kernel need not ask again for so many seconds.
const VALID: u64 = 2;
/// File managers look into this one for what they show in place of the folder's name.
const LABEL: &str = ".xdg-volume-info";
const LABEL_NODE: u64 = 2;
/// So large are the small pictures if the helper was not told how large they may be. Of what has
/// none, it gets no more than so many bytes.
const SMALL: u32 = 256;
const LITTLE: u64 = 1024 * 1024;
/// No less than that, with nothing at the end: the helper for films gives up if a file is said to
/// be large and not even its first piece is whole. Few bytes are enough for one that begins black.
const LEAST: usize = 8192;


/// Whose folders they are.
pub struct Device {
    pub id: String,
    pub name: String,
    /// What file managers know it by.
    pub sign: &'static str,
    /// Its files can be changed from here.
    pub changes: bool,
    /// Only this is to be seen, with all that is hidden in it, see `paste.rs`. If it says nothing, it
    /// is what the others may look through there.
    pub top: String,
}

/// It is there as long as this is.
pub struct Mount {
    at: PathBuf,
    shelf: Arc<Shelf>,
    helper: Option<Helper>,
    thread: Option<JoinHandle<()>>,
}

impl Mount {
    /// The folders of `peer`, which is called `name`, in the folder `within`. `gone` is called if
    /// somebody else takes it away, such as a file manager.
    /// Whether it can be changed is up to the other device.
    pub fn new(node: Arc<Node>, d: Device, within: &Path, gone: impl FnOnce() + Send + 'static) -> Result<Self> {
        let Device { id, name, sign, changes, top } = d;
        let at = place(within, &name)?;
        let (channel, helper) = fuse::mount(&at, changes).inspect_err(|_| tidy(&at))?;
        let label = format!("[Volume Info]\nName={}\nIcon={sign}\n", name.replace(['\n', '\r'], " "));
        let shelf = Arc::new(Shelf {
            node,
            peer: id,
            changes,
            top,
            channel,
            label,
            since: now(),
            tree: Mutex::new(Tree::new()),
            folders: Mutex::default(),
            own: Own::default(),
            open: Mutex::default(),
            used: Mutex::new(Instant::now()),
            busy: Mutex::default(),
            ids: AtomicU64::new(1),
        });
        let s = shelf.clone();
        let thread = thread::Builder::new().name("folders".into()).spawn(move || {
            let mut room = vec![];
            while let Some(a) = s.channel.next(&mut room) {
                s.asked(a);
            }
            s.busy.lock().drain().for_each(|(_, t)| t.abort());
            gone();
        })?;
        tracing::debug!("its folders are at {}", at.display());
        Ok(Self { at, shelf, helper: Some(helper), thread: Some(thread) })
    }

    pub fn path(&self) -> &Path {
        &self.at
    }

    /// Where it is here, by its place on the other device.
    pub fn file(&self, place: &str) -> PathBuf {
        self.at.join(place)
    }

    /// For how long nobody has had a file of it open.
    pub fn unused(&self) -> Duration {
        let open = self.shelf.open.lock().values().any(|o| matches!(o, Open::File(_) | Open::Own(..)));
        if open { Duration::ZERO } else { self.shelf.used.lock().elapsed() }
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        if let Some(h) = self.helper.take() {
            h.end(&self.at);
        }
        self.shelf.channel.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        tidy(&self.at);
    }
}

/// What is in `there` of that device, as it is called at `at`, where it is put up.
pub fn inside(_: &Node, _: &str, _: &str, at: &Path) -> io::Result<Vec<PathBuf>> {
    fs::read_dir(at)?.map(|f| Ok(f?.path())).collect()
}

fn now() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as u64)
}

/// An empty folder with that name. If there is something else, it gets a number.
fn place(within: &Path, name: &str) -> Result<PathBuf> {
    let name: String = name.chars().map(|c| if c == '/' || c.is_control() { ' ' } else { c }).collect();
    let name = name.trim_start_matches(|c: char| c == '.' || c.is_whitespace()).trim_end();
    let name = if name.is_empty() { "Device" } else { name };
    fs::create_dir_all(within).with_context(|| format!("{} cannot be made", within.display()))?;
    for i in 1..20 {
        let at = within.join(if i == 1 { name.to_string() } else { format!("{name} {i}") });
        // One that is left from another time, if this program was ended in the middle of it.
        if fs::symlink_metadata(&at).is_err_and(|e| e.raw_os_error() == Some(libc::ENOTCONN)) {
            let _ = fuse::unmount("fusermount3", &at);
        }
        match fs::create_dir(&at) {
            Ok(()) => return Ok(at),
            // An empty one is as good, but not one that is somebody's already.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read_dir(&at).is_ok_and(|mut d| d.next().is_none()) && !is_mounted(&at) {
                    return Ok(at);
                }
            }
            Err(e) => return Err(e).with_context(|| format!("{} cannot be made", at.display())),
        }
    }
    bail!("there is no place for it in {}", within.display())
}

fn is_mounted(at: &Path) -> bool {
    let sign = |p: &Path| fs::metadata(p).ok().map(|m| std::os::unix::fs::MetadataExt::dev(&m));
    at.parent().is_none_or(|p| sign(p) != sign(at))
}

/// Takes away the folder, and the one it is in if that was the last. Never one with something in it.
fn tidy(at: &Path) {
    if fs::remove_dir(at).is_ok() && let Some(p) = at.parent() {
        let _ = fs::remove_dir(p);
    }
}

struct Shelf {
    node: Arc<Node>,
    peer: String,
    changes: bool,
    top: String,
    channel: Channel,
    label: String,
    /// When it was put there.
    since: u64,
    tree: Mutex<Tree>,
    folders: Mutex<HashMap<String, Arc<Folder>>>,
    own: Own,
    open: Mutex<HashMap<u64, Open>>,
    /// When a file was opened or closed last.
    used: Mutex<Instant>,
    /// What is still to be answered.
    busy: Mutex<HashMap<u64, AbortHandle>>,
    ids: AtomicU64,
}

/// Only one asks for it at a time, and the others get to know, too.
type Folder = tokio::sync::Mutex<Option<Kept>>;

struct Kept {
    listing: Arc<Listing>,
    /// None if something has been changed since.
    at: Option<Instant>,
}

#[derive(Clone)]
struct Listing {
    entries: Vec<Entry>,
    names: HashMap<String, usize>,
    mark: u64,
}

impl Listing {
    fn new(seen: Seen) -> Self {
        // Names that would lead anywhere else are none.
        let is_name = |n: &str| !n.is_empty() && n != "." && n != ".." && n.len() <= 255 && !n.contains(['/', '\0']);
        let entries: Vec<Entry> = seen.entries.into_iter().filter(|e| is_name(&e.name)).collect();
        let names = entries.iter().enumerate().map(|(i, e)| (e.name.clone(), i)).collect();
        Self { entries, names, mark: seen.mark }
    }

    /// Nobody can write there if nothing can be changed, whatever this says. But a copy that somebody
    /// makes of it is like this, too, and theirs.
    fn about(&self, name: &str) -> Option<About> {
        let e = &self.entries[*self.names.get(name)?];
        Some(About { folder: e.folder, size: e.size, modified_ms: e.modified_ms, changes: true, own: false })
    }

    /// What has that name is like this now, or gone. The other device marks the folder the same way
    /// then, unless something else is new in it as well.
    fn note(&mut self, name: &str, now: Option<Entry>) {
        match (self.names.get(name).copied(), now) {
            (Some(i), Some(e)) => self.entries[i] = e,
            (Some(i), None) => {
                self.entries.swap_remove(i);
                self.names.remove(name);
                if let Some(e) = self.entries.get(i) {
                    self.names.insert(e.name.clone(), i);
                }
            }
            (None, Some(e)) => {
                self.names.insert(name.into(), self.entries.len());
                self.entries.push(e);
            }
            (None, None) => {}
        }
        self.mark = mark(&self.entries);
    }
}

enum Open {
    File(Arc<Held>),
    /// What a program has hidden, and by which number the kernel knows it.
    Own(u64, Arc<File>),
    /// All there is to read, whatever is really in the file.
    This(Arc<Vec<u8>>),
    /// As it was when somebody began to read it.
    Folder(String, Option<Arc<Listing>>),
}

/// A file of the other device that somebody has open.
struct Held {
    node: u64,
    place: String,
    /// To read what was in it after so many changes. What was read before one is no longer true.
    reads: Mutex<(u64, Arc<FarFile>)>,
    writes: Option<FarWriter>,
}

/// The numbers by which the kernel knows files and folders.
struct Tree {
    nodes: HashMap<u64, Known>,
    places: HashMap<String, u64>,
    next: u64,
}

struct Known {
    place: String,
    about: About,
    /// As often as the kernel was told of it, less what it has forgotten.
    times: u64,
    /// So often it was written here.
    written: u64,
}

impl Tree {
    fn new() -> Self {
        Self { nodes: HashMap::new(), places: HashMap::new(), next: LABEL_NODE + 1 }
    }

    fn place(&self, node: u64) -> Said<String> {
        if node == TOP { Ok(String::new()) } else { self.nodes.get(&node).map(|k| k.place.clone()).ok_or(libc::ESTALE) }
    }

    /// The kernel is told of it now, by this number.
    fn tell(&mut self, place: String, about: About) -> u64 {
        let node = *self.places.entry(place).or_insert_with_key(|place| {
            self.next += 1;
            self.nodes.insert(self.next, Known { place: place.clone(), about, times: 0, written: 0 });
            self.next
        });
        if let Some(k) = self.nodes.get_mut(&node) {
            k.about = about;
            k.times += 1;
        }
        node
    }

    fn forget(&mut self, all: &[(u64, u64)]) {
        for (node, times) in all {
            let Some(k) = self.nodes.get_mut(node) else { continue };
            k.times = k.times.saturating_sub(*times);
            if k.times == 0 && let Some(k) = self.nodes.remove(node) {
                // Something else may be there by now.
                if self.places.get(&k.place) == Some(node) {
                    self.places.remove(&k.place);
                }
            }
        }
    }

    /// Nothing is there any more, nor below it.
    fn gone(&mut self, place: &str) {
        self.places.retain(|p, _| !below(p, place));
    }

    /// What was there, and below it, is at `to` from now on.
    fn moved(&mut self, from: &str, to: &str) {
        self.gone(to);
        let all: Vec<(String, u64)> = self.places.extract_if(|p, _| below(p, from)).collect();
        for (p, node) in all {
            let place = format!("{to}{}", &p[from.len()..]);
            if let Some(k) = self.nodes.get_mut(&node) {
                k.place = place.clone();
            }
            self.places.insert(place, node);
        }
    }
}

/// How large a picture it makes, if that is a helper which makes small ones for a file manager.
fn painter(pid: u32) -> Option<u32> {
    paints(&fs::read(format!("/proc/{pid}/cmdline")).ok()?)
}

/// By how it was started. All of them are called so, but KDE has them within another program.
fn paints(line: &[u8]) -> Option<u32> {
    let line = String::from_utf8_lossy(line);
    let words: Vec<&str> = line.split('\0').collect();
    let called = |i: usize| words.get(i).and_then(|w| w.rsplit('/').next()).unwrap_or_default();
    let program = called(0);
    let is = program.contains("thumbnail") || program == "tumblerd" || (program.starts_with("kio") && called(1) == "thumbnail.so");
    let told = words.windows(2).find(|w| w[0] == "-s" || w[0] == "--size").and_then(|w| w[1].parse().ok());
    is.then(|| told.unwrap_or(SMALL).max(64))
}

/// Programs show what these mean.
fn number(e: &Unread) -> i32 {
    match e {
        Unread::Away => libc::EHOSTDOWN,
        Unread::Refused => libc::EACCES,
        Unread::No(Why::Gone, _) => libc::ENOENT,
        Unread::No(Why::Exists, _) => libc::EEXIST,
        Unread::No(Why::NotEmpty, _) => libc::ENOTEMPTY,
        Unread::No(Why::Full, _) => libc::ENOSPC,
        Unread::No(Why::Other, _) => libc::EIO,
    }
}

fn error(e: &io::Error) -> i32 {
    e.raw_os_error().unwrap_or(libc::EIO)
}

/// Whether that program may hide something there.
fn may_hide(place: &str, pid: u32) -> Said<()> {
    let program = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    if own::may_hide(place, program.trim_end()) { Ok(()) } else { Err(libc::EACCES) }
}

/// The folder it is in, and its name there.
fn split(place: &str) -> (&str, &str) {
    place.rsplit_once('/').unwrap_or(("", place))
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() { name.into() } else { format!("{folder}/{name}") }
}

impl Shelf {
    fn asked(self: &Arc<Self>, Asked { id, node, pid, what }: Asked) {
        let said = match what {
            What::Forget(all) => return self.tree.lock().forget(&all),
            What::NoMatter(id) => {
                let Some(t) = self.busy.lock().remove(&id) else { return };
                t.abort();
                return self.channel.answer(id, Err(libc::EINTR));
            }
            What::Open { writes } if writes || (node != LABEL_NODE && painter(pid).is_none()) => {
                let place = self.tree.lock().place(node);
                place.and_then(|p| Ok(self.opened(self.hold(node, p, writes)?)))
            }
            What::OpenFolder => self.tree.lock().place(node).map(|p| self.opened(Open::Folder(p, None))),
            What::Close(file) | What::CloseFolder(file) => {
                let file = self.open.lock().remove(&file);
                if matches!(file, Some(Open::File(_) | Open::Own(..))) {
                    *self.used.lock() = Instant::now();
                }
                Ok(vec![])
            }
            What::Forbidden => Err(libc::EPERM),
            What::Other => Err(libc::ENOSYS),
            // These may have to wait for the other device.
            _ => {
                let me = self.clone();
                // Until it is in there, it cannot be over.
                let mut busy = self.busy.lock();
                let t = self.node.runtime().spawn(async move {
                    let said = me.say(node, pid, what).await;
                    if me.busy.lock().remove(&id).is_some() {
                        me.channel.answer(id, said.as_deref().map_err(|e| *e));
                    }
                });
                busy.insert(id, t.abort_handle());
                return;
            }
        };
        self.channel.answer(id, said.as_deref().map_err(|e| *e));
    }

    /// Where that is on the other device.
    fn there(&self, place: &str) -> String {
        match (self.top.as_str(), place) {
            ("", p) | (p, "") => p.into(),
            (top, p) => format!("{top}/{p}"),
        }
    }

    /// Whether it is only on this computer, because a program has hidden it.
    fn is_hidden(&self, place: &str) -> bool {
        self.top.is_empty() && own::is_hidden(place)
    }

    /// The file at that place, open to read it or also to write into it.
    fn hold(&self, node: u64, place: String, writes: bool) -> Said<Open> {
        if self.is_hidden(&place) {
            // What is in the bin is no longer to be had.
            return if let Some(Thing::File(f)) = self.own.get(&place) { Ok(Open::Own(node, f)) } else { Err(libc::ENOENT) };
        }
        let reads = (self.written(node), Arc::new(self.node.open_there(&self.peer, &self.there(&place))));
        let writes = writes.then(|| self.node.write_there(&self.peer, &place));
        Ok(Open::File(Arc::new(Held { node, place, reads: Mutex::new(reads), writes })))
    }

    fn written(&self, node: u64) -> u64 {
        self.tree.lock().nodes.get(&node).map_or(0, |k| k.written)
    }

    fn opened(&self, o: Open) -> Vec<u8> {
        let file = self.ids.fetch_add(1, Relaxed);
        let real = !matches!(o, Open::This(_));
        self.open.lock().insert(file, o);
        fuse::opened(file, real)
    }

    async fn say(&self, node: u64, pid: u32, what: What) -> Said<Vec<u8>> {
        match what {
            What::Look(name) => self.look(node, &name).await,
            What::About => Ok(fuse::about(node, self.about(node).await?, VALID)),
            What::Open { .. } if node == LABEL_NODE => Ok(self.opened(Open::This(Arc::new(self.label.clone().into())))),
            What::Open { .. } => self.small(node, painter(pid).unwrap_or(SMALL)).await,
            What::Read { file, from, much } => {
                let f = match self.open.lock().get(&file) {
                    Some(Open::File(f)) => f.clone(),
                    Some(Open::Own(_, f)) => {
                        let (mut b, mut n) = (vec![0; much as usize], 0);
                        while n < b.len() {
                            match f.read_at(&mut b[n..], from + n as u64).map_err(|e| error(&e))? {
                                0 => break,
                                more => n += more,
                            }
                        }
                        b.truncate(n);
                        return Ok(b);
                    }
                    Some(Open::This(all)) => {
                        let rest = all.get(from as usize..).unwrap_or_default();
                        return Ok(rest[..rest.len().min(much as usize)].into());
                    }
                    _ => return Err(libc::EBADF),
                };
                let f = self.reader(&f).await?;
                f.read_within(from, much as usize, PATIENCE).await.map_err(|e| {
                    tracing::debug!("nothing read there: {e}");
                    number(&e)
                })
            }
            What::List { file, from, much } => {
                let (place, seen) = match self.open.lock().get(&file) {
                    Some(Open::Folder(p, l)) => (p.clone(), l.clone().filter(|_| from > 0)),
                    _ => return Err(libc::EBADF),
                };
                let seen = match seen {
                    Some(l) => l,
                    None => {
                        let l = self.list(&place).await?;
                        if let Some(Open::Folder(_, seen)) = self.open.lock().get_mut(&file) {
                            *seen = Some(l.clone());
                        }
                        l
                    }
                };
                let names = seen.entries.iter().map(|e| (e.name.as_str(), e.folder));
                Ok(fuse::list([(".", true), ("..", true)].into_iter().chain(names), from, much))
            }
            // Nobody has to know that, and then there is always enough.
            What::Space if !self.node.reaches(&self.peer) => Ok(fuse::space(0, 0)),
            What::Space => Ok(self.node.space_there(&self.peer, PATIENCE).await.map_or_else(|_| fuse::space(0, 0), |(all, free)| fuse::space(all, free))),
            What::Settle(file) => {
                let h = match self.open.lock().get(&file) {
                    Some(Open::File(h)) if h.writes.is_some() => h.clone(),
                    _ => return Ok(vec![]),
                };
                self.settle(&h.place).await?;
                Ok(vec![])
            }
            _ if !self.changes => Err(libc::EROFS),
            What::Set { size, modified_ms } => self.set(node, size, modified_ms).await,
            What::Make { name, new, empty } => self.make(node, &name, new, empty, pid).await,
            What::MakeFolder(name) => {
                let place = self.new_place(node, &name)?;
                let about = if own::is_hidden(&place) {
                    may_hide(&place, pid)?;
                    self.own.put(place.clone(), Thing::Folder);
                    Thing::Folder.about()
                } else {
                    let new = self.node.make_there(&self.peer, &place, true, PATIENCE).await.map_err(|e| number(&e))?;
                    let modified_ms = new.as_ref().map_or_else(now, |e| e.modified_ms);
                    self.note(&place, new).await;
                    About { folder: true, size: 0, modified_ms, changes: true, own: false }
                };
                Ok(fuse::found(self.tree.lock().tell(place, about), about, VALID))
            }
            What::Remove { name, folder } => {
                let place = self.new_place(node, &name)?;
                if own::is_hidden(&place) {
                    self.own.remove(&place, folder)?;
                } else {
                    self.node.remove_there(&self.peer, &place, folder, PATIENCE).await.map_err(|e| number(&e))?;
                    self.gone(&place).await;
                }
                self.tree.lock().gone(&place);
                Ok(vec![])
            }
            What::Move { name, folder, to, over } => {
                let (from, to) = (self.new_place(node, &name)?, self.new_place(folder, &to)?);
                self.moves(&from, &to, over, pid).await?;
                Ok(vec![])
            }
            What::Write { file, at, bytes } => {
                let much = bytes.len();
                let h = match self.open.lock().get(&file) {
                    Some(Open::File(h)) => h.clone(),
                    Some(Open::Own(_, f)) => return f.write_all_at(&bytes, at).map(|()| fuse::written(much)).map_err(|e| error(&e)),
                    _ => return Err(libc::EBADF),
                };
                let w = h.writes.as_ref().ok_or(libc::EBADF)?;
                w.write(at, bytes.into(), PATIENCE).await.map_err(|e| number(&e))?;
                if let Some(k) = self.tree.lock().nodes.get_mut(&h.node) {
                    k.about.size = k.about.size.max(at + much as u64);
                    k.about.modified_ms = now();
                    k.written += 1;
                }
                Ok(fuse::written(much))
            }
            What::Copy { file, from, to, at, much } => self.copy((file, from), (to, at), much).await,
            _ => Err(libc::ENOSYS),
        }
    }

    /// The other device copies it by itself, and nothing goes there and back. If it cannot, the kernel does
    /// it the long way.
    async fn copy(&self, (file, from): (u64, u64), (to, at): (u64, u64), much: u64) -> Said<Vec<u8>> {
        let held = |n: u64| match self.open.lock().get(&n) {
            Some(Open::File(h)) => Ok(h.clone()),
            Some(_) => Err(libc::EOPNOTSUPP),
            None => Err(libc::EBADF),
        };
        let (a, b) = (held(file)?, held(to)?);
        if b.writes.is_none() {
            return Err(libc::EBADF);
        }
        self.settle(&a.place).await?;
        self.settle(&b.place).await?;
        let much = much.min(COPIES);
        let (n, now) = match self.node.copy_part_there(&self.peer, &a.place, from, &b.place, at, much, PATIENCE).await {
            Ok(done) => done,
            // An older one does not know what that is. The kernel does not ask for it again then.
            Err(Unread::No(Why::Other, e)) => {
                tracing::debug!("nothing is copied over there: {e}");
                return Err(libc::ENOSYS);
            }
            Err(e) => return Err(number(&e)),
        };
        if let Some(k) = self.tree.lock().nodes.get_mut(&b.node) {
            if let Some(e) = &now {
                (k.about.size, k.about.modified_ms) = (e.size, e.modified_ms);
            }
            k.written += 1;
        }
        self.note(&b.place, now).await;
        Ok(fuse::written(n as usize))
    }

    /// Where something of that name is in that folder, or would be.
    fn new_place(&self, node: u64, name: &OsStr) -> Said<String> {
        Ok(join(&self.tree.lock().place(node)?, name.to_str().ok_or(libc::EINVAL)?))
    }

    /// How the file or folder there is now, as the other device said. If it did not, it is asked
    /// again when somebody wants to know.
    async fn note(&self, place: &str, now: Option<Entry>) {
        self.noted(place, |k, name| match now {
            Some(e) if e.name == name => k.note(name, Some(e)),
            _ => k.mark = 0,
        })
        .await;
    }

    /// Nothing is there any more, nor below it.
    async fn gone(&self, place: &str) {
        self.own.take(place);
        self.folders.lock().retain(|p, _| !below(p, place));
        self.noted(place, |k, name| k.note(name, None)).await;
    }

    async fn noted(&self, place: &str, note: impl FnOnce(&mut Listing, &str)) {
        let (folder, name) = split(place);
        let f = self.folders.lock().get(folder).cloned();
        if let Some(f) = f
            && let Some(k) = &mut *f.lock().await
        {
            note(Arc::make_mut(&mut k.listing), name);
            // Without a mark all of it is told again.
            if k.listing.mark == 0 {
                k.at = None;
            }
        }
    }

    /// Those who write into that file, or into one in that folder.
    fn writers(&self, place: &str) -> Vec<Arc<Held>> {
        let open = self.open.lock();
        let held = open.values().filter_map(|o| if let Open::File(h) = o { Some(h) } else { None });
        held.filter(|h| h.writes.is_some() && below(&h.place, place)).cloned().collect()
    }

    /// Waits until all is there that was written there.
    async fn settle(&self, place: &str) -> Said<()> {
        for h in self.writers(place) {
            let Some(w) = &h.writes else { continue };
            if let Some((size, modified_ms)) = w.settle(PATIENCE).await.map_err(|e| number(&e))? {
                if let Some(k) = self.tree.lock().nodes.get_mut(&h.node) {
                    (k.about.size, k.about.modified_ms) = (size, modified_ms);
                }
                let name = split(&h.place).1.to_string();
                self.note(&h.place, Some(Entry { name, folder: false, size, modified_ms })).await;
            }
        }
        Ok(())
    }

    /// Reads what is in the file now.
    async fn reader(&self, h: &Held) -> Said<Arc<FarFile>> {
        let written = self.written(h.node);
        if h.reads.lock().0 != written {
            self.settle(&h.place).await?;
            *h.reads.lock() = (written, Arc::new(self.node.open_there(&self.peer, &self.there(&h.place))));
        }
        Ok(h.reads.lock().1.clone())
    }

    async fn set(&self, node: u64, size: Option<u64>, modified_ms: Option<u64>) -> Said<Vec<u8>> {
        let place = self.tree.lock().place(node)?;
        if let Some(Thing::File(f)) = self.own.get(&place) {
            let set = || -> io::Result<()> {
                if let Some(n) = size {
                    f.set_len(n)?;
                }
                if let Some(t) = modified_ms {
                    f.set_modified(std::time::UNIX_EPOCH + Duration::from_millis(t))?;
                }
                Ok(())
            };
            set().map_err(|e| error(&e))?;
        } else if !own::is_hidden(&place) && (size.is_some() || modified_ms.is_some()) {
            // Or what comes later would change it again.
            self.settle(&place).await?;
            let now = self.node.set_there(&self.peer, &place, size, modified_ms, PATIENCE).await.map_err(|e| number(&e))?;
            if let (Some(k), Some(e)) = (self.tree.lock().nodes.get_mut(&node), &now) {
                (k.about.size, k.about.modified_ms) = (e.size, e.modified_ms);
                k.written += u64::from(size.is_some());
            }
            self.note(&place, now).await;
        }
        Ok(fuse::about(node, self.about(node).await?, VALID))
    }

    async fn make(&self, node: u64, name: &OsStr, new: bool, empty: bool, pid: u32) -> Said<Vec<u8>> {
        let place = self.new_place(node, name)?;
        let about = if own::is_hidden(&place) {
            match self.own.get(&place) {
                Some(_) if new => return Err(libc::EEXIST),
                Some(Thing::File(f)) if empty => f.set_len(0).map_err(|e| error(&e))?,
                Some(_) => {}
                None => {
                    may_hide(&place, pid)?;
                    self.own.put(place.clone(), Thing::File(Arc::new(own::file().map_err(|e| error(&e))?)));
                }
            }
            self.own.get(&place).ok_or(libc::ENOENT)?.about()
        } else {
            let is = match self.node.make_there(&self.peer, &place, false, PATIENCE).await {
                // It was not there a moment ago.
                Err(Unread::No(Why::Exists, _)) if !new => {
                    self.node.set_there(&self.peer, &place, empty.then_some(0), None, PATIENCE).await
                }
                made => made,
            };
            let e = is.map_err(|e| number(&e))?.ok_or(libc::EIO)?;
            let about = About { folder: e.folder, size: e.size, modified_ms: e.modified_ms, changes: true, own: false };
            self.note(&place, Some(e)).await;
            if about.folder { return Err(libc::EISDIR) } else { about }
        };
        let node = self.tree.lock().tell(place.clone(), about);
        let open = self.opened(self.hold(node, place, true)?);
        Ok([fuse::found(node, about, VALID), open].concat())
    }

    async fn moves(&self, from: &str, to: &str, over: bool, pid: u32) -> Said<()> {
        match (own::is_hidden(from), own::is_hidden(to)) {
            (true, true) => {
                may_hide(to, pid)?;
                self.own.rename(from, to, over)?;
            }
            // Many programs write aside what they save, and then put it over what was there.
            (true, false) => self.bring_over(from, to, over).await?,
            (false, true) if own::is_bin(to) => {
                self.settle(from).await?;
                let was = self.list(split(from).0).await?.about(split(from).1).ok_or(libc::ENOENT)?;
                let bin = self.node.bin_there(&self.peer, from, PATIENCE).await.map_err(|e| match e {
                    // Then file managers ask whether it is to go for good.
                    Unread::No(Why::Other, _) => libc::EXDEV,
                    e => number(&e),
                })?;
                self.gone(from).await;
                self.own.put(to.into(), Thing::Binned(bin, was));
            }
            // It cannot be hidden there. Programs copy it then.
            (false, true) => return Err(libc::EXDEV),
            (false, false) => {
                self.settle(from).await?;
                let e = self.node.move_there(&self.peer, from, to, over, PATIENCE).await.map_err(|e| number(&e))?;
                let own = self.own.take(from);
                self.gone(from).await;
                self.gone(to).await;
                self.note(to, e).await;
                for (p, t) in own {
                    self.own.put(format!("{to}{}", &p[from.len()..]), t);
                }
            }
        }
        self.tree.lock().moved(from, to);
        self.follow()
    }

    /// What was only on this computer so far goes over, with all that is in it.
    async fn bring_over(&self, from: &str, to: &str, over: bool) -> Said<()> {
        for (p, t) in self.own.all(from) {
            let (at, modified) = (format!("{to}{}", &p[from.len()..]), t.about().modified_ms);
            let now = match t {
                Thing::File(f) => self.node.put_there(&self.peer, &at, f, Some(modified), over, PATIENCE).await,
                Thing::Folder => self.node.make_there(&self.peer, &at, true, PATIENCE).await,
                Thing::Binned(bin, _) => self.node.back_there(&self.peer, &bin, &at, PATIENCE).await,
            };
            self.note(&at, now.map_err(|e| number(&e))?).await;
        }
        if self.own.take(from).is_empty() { Err(libc::ENOENT) } else { Ok(()) }
    }

    /// Whoever has something open that has another place now goes on there.
    fn follow(&self) -> Said<()> {
        let known = |o: &Open| match o {
            Open::File(h) => Some((h.node, h.writes.is_some(), h.place.clone())),
            Open::Own(node, _) => Some((*node, true, String::new())),
            _ => None,
        };
        let all: Vec<_> = self.open.lock().iter().filter_map(|(file, o)| Some((*file, known(o)?))).collect();
        for (file, (node, writes, was)) in all {
            let Ok(now) = self.tree.lock().place(node) else { continue };
            if now != was && !own::is_hidden(&now) {
                let o = self.hold(node, now, writes)?;
                self.open.lock().insert(file, o);
            }
        }
        Ok(())
    }

    /// Opens it for somebody who only wants to show what is in it.
    async fn small(&self, node: u64, side: u32) -> Said<Vec<u8>> {
        let (place, size) = self.tree.lock().nodes.get(&node).map(|k| (k.place.clone(), k.about.size)).ok_or(libc::ESTALE)?;
        if folders::has_preview(&place) && self.top.is_empty() && !own::is_hidden(&place) {
            let mut small = self.node.small_there(&self.peer, &place, side, PATIENCE).await.map_err(|e| number(&e))?;
            if !small.is_empty() {
                small.resize(small.len().max(LEAST), 0);
                return Ok(self.opened(Open::This(Arc::new(small))));
            }
        }
        if size > LITTLE {
            return Err(libc::EACCES);
        }
        Ok(self.opened(self.hold(node, place, false)?))
    }

    async fn look(&self, node: u64, name: &OsStr) -> Said<Vec<u8>> {
        let folder = self.tree.lock().place(node)?;
        if node == TOP && name == LABEL && self.top.is_empty() {
            return Ok(fuse::found(LABEL_NODE, self.about(LABEL_NODE).await?, 3600));
        }
        let Some(name) = name.to_str() else { return Ok(fuse::not_found(3600)) };
        let place = join(&folder, name);
        let about = if self.is_hidden(&place) {
            // Programs look for such files in every folder, and the other device tells of none.
            let Some(t) = self.own.get(&place) else { return Ok(fuse::not_found(3600)) };
            t.about()
        } else if let Some(k) = self.written_now(&place) {
            k
        } else {
            let Some(about) = self.list(&folder).await?.about(name) else { return Ok(fuse::not_found(VALID)) };
            about
        };
        let node = self.tree.lock().tell(place, about);
        Ok(fuse::found(node, about, VALID))
    }

    /// Whoever writes into a file knows better than the other device how it is.
    fn written_now(&self, place: &str) -> Option<About> {
        if self.writers(place).is_empty() {
            return None;
        }
        let t = self.tree.lock();
        t.places.get(place).and_then(|n| t.nodes.get(n)).map(|k| k.about)
    }

    async fn about(&self, node: u64) -> Said<About> {
        match node {
            TOP => return Ok(About { folder: true, size: 0, modified_ms: self.since, changes: true, own: false }),
            LABEL_NODE => {
                let size = self.label.len() as u64;
                return Ok(About { folder: false, size, modified_ms: self.since, changes: false, own: false });
            }
            _ => {}
        }
        let (place, known) = self.tree.lock().nodes.get(&node).map(|k| (k.place.clone(), k.about)).ok_or(libc::ESTALE)?;
        if self.is_hidden(&place) {
            return self.own.get(&place).map(|t| t.about()).ok_or(libc::ENOENT);
        }
        if let Some(k) = self.written_now(&place) {
            return Ok(k);
        }
        let (folder, name) = split(&place);
        // If nobody can say how it is now, it is as it was.
        let Ok(l) = self.list(folder).await else { return Ok(known) };
        let about = l.about(name).ok_or(libc::ENOENT)?;
        if let Some(k) = self.tree.lock().nodes.get_mut(&node) {
            k.about = about;
        }
        Ok(about)
    }

    /// What is in that folder, as of a moment ago.
    async fn list(&self, place: &str) -> Said<Arc<Listing>> {
        if self.is_hidden(place) {
            let entry = |(name, a): (String, About)| Entry { name, folder: a.folder, size: a.size, modified_ms: a.modified_ms };
            return Ok(Arc::new(Listing::new(Seen { entries: self.own.list(place).into_iter().map(entry).collect(), mark: 0 })));
        }
        let folder = {
            let mut all = self.folders.lock();
            if all.len() >= FOLDERS && !all.contains_key(place) {
                // Those that nobody looks at now.
                all.retain(|_, f| Arc::strong_count(f) > 1);
            }
            all.entry(place.into()).or_default().clone()
        };
        let mut kept = folder.lock().await;
        if let Some(k) = &*kept
            && (k.at.is_some_and(|t| t.elapsed() < FRESH) || !self.node.reaches(&self.peer))
        {
            return Ok(k.listing.clone());
        }
        let mark = kept.as_ref().map_or(0, |k| k.listing.mark);
        let listing = match (self.node.look_there(&self.peer, &self.there(place), mark, PATIENCE).await, &*kept) {
            (Ok(Some(seen)), _) => Arc::new(Listing::new(seen)),
            (Ok(None), Some(k)) => k.listing.clone(),
            (Ok(None), None) => return Err(libc::EIO),
            (Err(e), _) => {
                tracing::debug!("a folder there cannot be seen: {e}");
                *kept = None;
                return Err(number(&e));
            }
        };
        *kept = Some(Kept { listing: listing.clone(), at: Some(Instant::now()) });
        Ok(listing)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Seek, SeekFrom, Write},
        os::{fd::AsRawFd, unix::process::CommandExt},
        process::Command,
        sync::mpsc,
    };

    use super::*;
    use crate::pair::{Keeps, two};

    fn phone(b: &Node, changes: bool) -> Device {
        Device { id: b.id(), name: "Ana's phone".into(), sign: "phone", changes, top: String::new() }
    }

    fn film() -> Vec<u8> {
        (0..20_000_003u64).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8).collect()
    }

    /// Puts a real folder there. Needs `fusermount3`.
    #[test]
    #[ignore]
    fn any_program_can_open_what_is_there() {
        let t = std::env::temp_dir().join(format!("wunoo-folders-{}", std::process::id()));
        let shared = t.join("shared");
        fs::create_dir_all(shared.join("DCIM/Camera")).unwrap();
        let film = film();
        fs::write(shared.join("DCIM/film.mp4"), &film).unwrap();
        for i in 0..3000 {
            fs::write(shared.join(format!("DCIM/Camera/IMG_{i:04}.jpg")), format!("{i}")).unwrap();
        }
        let (a, b) = two(&t, false);
        let (gone, is_gone) = mpsc::channel();
        let within = t.join("home/Wunoo");
        let new = || {
            let gone = gone.clone();
            Mount::new(a.clone(), phone(&b, false), &within, move || gone.send(()).unwrap_or_default()).unwrap()
        };
        let m = new();
        let at = m.path().to_path_buf();
        assert_eq!(at, within.join("Ana's phone"));
        let names = |p: &str| {
            let mut all: Vec<String> = fs::read_dir(at.join(p)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            all.sort();
            all
        };
        assert_eq!(names(""), ["DCIM"]);
        assert_eq!(names("DCIM"), ["Camera", "film.mp4"]);
        let many = names("DCIM/Camera");
        assert!(many.len() == 3000 && many[2999] == "IMG_2999.jpg");
        assert_eq!(fs::read_to_string(at.join("DCIM/Camera/IMG_1234.jpg")).unwrap(), "1234");
        assert!(fs::read_to_string(at.join(LABEL)).unwrap().contains("Name=Ana's phone\nIcon=phone"));
        let m1 = fs::metadata(at.join("DCIM/film.mp4")).unwrap();
        let m2 = fs::metadata(shared.join("DCIM/film.mp4")).unwrap();
        assert_eq!(m1.len(), m2.len());
        let off = m1.modified().unwrap().duration_since(m2.modified().unwrap()).unwrap_or_else(|e| e.duration());
        assert!(m1.is_file() && off < Duration::from_millis(1));

        // All of it, a little here and there, and with somebody else's program.
        let start = Instant::now();
        assert!(fs::read(at.join("DCIM/film.mp4")).unwrap() == film);
        println!("{:.0} MB/s", film.len() as f64 / 1e6 / start.elapsed().as_secs_f64());
        let mut f = fs::File::open(at.join("DCIM/film.mp4")).unwrap();
        let mut b8 = [0; 8];
        for i in [19_999_990usize, 5, 12_345_678, 12_345_670, 700_000] {
            f.seek(SeekFrom::Start(i as u64)).unwrap();
            f.read_exact(&mut b8).unwrap();
            assert_eq!(b8, film[i..i + 8]);
        }
        assert!(Command::new("cp").arg(at.join("DCIM/film.mp4")).arg(t.join("copy")).status().unwrap().success());
        assert!(Command::new("cmp").arg(t.join("copy")).arg(shared.join("DCIM/film.mp4")).status().unwrap().success());
        // Nobody can write there, but into a copy of it.
        assert!(fs::write(at.join("DCIM/film.mp4"), "").is_err() && fs::write(at.join("new"), "").is_err());
        assert!(!fs::metadata(t.join("copy")).unwrap().permissions().readonly());

        // A helper of a file manager gets what is worth showing, and nobody else gets that then.
        let helper = t.join("film-thumbnailer");
        fs::copy("/bin/cat", &helper).unwrap();
        let shows = |p: &str| Command::new(&helper).arg(at.join(p)).output().unwrap();
        // Its first piece is whole, however little there is to show.
        let film_shown = shows("DCIM/film.mp4").stdout;
        assert_eq!((&film_shown[..9], film_shown.len()), (&b"256 dots\0"[..], LEAST));
        // As large as it was told to make it.
        let told = Command::new("sh").arg0(&helper).args(["-c", r#"read -r x < "$2"; echo "$x""#, "-s", "128"]).arg(at.join("DCIM/film.mp4")).output();
        assert_eq!(told.unwrap().stdout, b"128 dots\n");
        assert_eq!(shows("DCIM/Camera/IMG_0007.jpg").stdout, b"7");
        assert!(fs::read(at.join("DCIM/film.mp4")).unwrap() == film);
        fs::write(shared.join("DCIM/large.txt"), vec![b'x'; 1 << 21]).unwrap();
        thread::sleep(FRESH + Duration::from_millis(300));
        assert!(!shows("DCIM/large.txt").status.success());
        assert_eq!(fs::read(at.join("DCIM/large.txt")).unwrap().len(), 1 << 21);

        // Nothing can be changed, and nothing else be found.
        let refused = |r: io::Result<()>| r.unwrap_err().raw_os_error();
        assert_eq!(refused(fs::write(at.join("new"), "x")), Some(libc::EROFS));
        assert_eq!(refused(fs::remove_file(at.join("DCIM/film.mp4"))), Some(libc::EROFS));
        assert_eq!(refused(fs::rename(at.join("DCIM"), at.join("D"))), Some(libc::EROFS));
        assert_eq!(refused(fs::metadata(at.join("DCIM/none")).map(drop)), Some(libc::ENOENT));
        assert_eq!(refused(fs::metadata(at.join(".hidden")).map(drop)), Some(libc::ENOENT));
        assert_eq!(refused(fs::read_dir(at.join("DCIM/film.mp4")).map(drop)), Some(libc::ENOTDIR));

        // What is new there is seen here soon.
        fs::write(shared.join("DCIM/new.txt"), "new").unwrap();
        thread::sleep(FRESH + Duration::from_millis(300));
        assert_eq!(fs::read_to_string(at.join("DCIM/new.txt")).unwrap(), "new");

        // It is no longer shared, then the other device goes away. Nobody waits for ever.
        b.share_nothing();
        thread::sleep(FRESH + Duration::from_millis(300));
        assert_eq!(refused(fs::read_dir(at.join("DCIM/Camera")).and_then(|mut d| d.next().unwrap().map(drop))), Some(libc::EACCES));
        b.shutdown();
        // And whoever does not want to wait can be ended.
        let mut waits = Command::new("cat").arg(at.join("DCIM/Camera/IMG_0002.jpg")).spawn().unwrap();
        thread::sleep(Duration::from_millis(500));
        assert!(waits.try_wait().unwrap().is_none());
        waits.kill().unwrap();
        let start = Instant::now();
        waits.wait().unwrap();
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
        let start = Instant::now();
        assert!(fs::read(at.join("DCIM/Camera/IMG_0001.jpg")).is_err());
        assert!(start.elapsed() < PATIENCE * 3, "{:?}", start.elapsed());

        // Somebody takes it away, and then it is put there again. It is only gone once nobody has
        // anything open in it any more.
        assert!(is_gone.try_recv().is_err());
        drop(f);
        fuse::unmount("fusermount3", &at).unwrap();
        is_gone.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(m);
        assert!(!within.exists());
        let m = new();
        assert!(m.path().is_dir());
        drop(m);
        assert!(!within.exists());
        fs::remove_dir_all(&t).unwrap();
    }

    /// The same, with the programs that people have.
    #[test]
    #[ignore]
    fn any_program_can_change_what_is_there() {
        let t = std::env::temp_dir().join(format!("wunoo-changes-{}", std::process::id()));
        let (shared, bin) = (t.join("shared"), t.join("bin"));
        fs::create_dir_all(shared.join("Trip")).unwrap();
        fs::write(shared.join("Trip/notes.txt"), "first\nsecond\n").unwrap();
        let film = film();
        fs::write(t.join("film"), &film).unwrap();
        let (a, b) = two(&t, true);
        let m = Mount::new(a.clone(), phone(&b, true), &t.join("home"), || {}).unwrap();
        let at = m.path().to_path_buf();
        // SAFETY: this always works.
        let own_bin = format!(".Trash-{}", unsafe { libc::getuid() });
        let run = |what: &str| {
            let o = Command::new("sh").args(["-ec", what]).current_dir(&at).env("T", &t).env("BIN", &own_bin).output().unwrap();
            assert!(o.status.success(), "{what}\n{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8(o.stdout).unwrap()
        };
        let has = |p: &str| Command::new("which").arg(p).output().is_ok_and(|o| o.status.success());
        let there = |p: &str| fs::read_to_string(shared.join(p)).unwrap();

        // New ones, and what is in them.
        run("mkdir 'Second trip'; echo hello > 'Second trip/a.txt'; echo world >> 'Second trip/a.txt'");
        assert_eq!((there("Second trip/a.txt"), run("cat Second*/a.txt; ls")), ("hello\nworld\n".into(), "hello\nworld\nSecond trip\nTrip\n".into()));
        let start = Instant::now();
        run("touch -d '2021-05-06 07:08:09.123' \"$T/film\"; cp -p \"$T/film\" Trip/film.mp4; cmp \"$T/film\" Trip/film.mp4");
        println!("{:.0} MB/s there and back", film.len() as f64 / 1e6 / start.elapsed().as_secs_f64());
        let changed = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
        assert!(fs::read(shared.join("Trip/film.mp4")).unwrap() == film && changed(&shared.join("Trip/film.mp4")) == changed(&t.join("film")));
        assert_eq!(changed(&at.join("Trip/film.mp4")), changed(&t.join("film")));

        // The other device copies its files by itself, as much at a time as it wants to.
        let (from, to) = (File::open(at.join("Trip/film.mp4")).unwrap(), File::create_new(at.join("Trip/copy.mp4")).unwrap());
        let mut parts = vec![];
        loop {
            // SAFETY: both are open, and each goes on where it was.
            match unsafe { libc::copy_file_range(from.as_raw_fd(), std::ptr::null_mut(), to.as_raw_fd(), std::ptr::null_mut(), 1 << 30, 0) } {
                0 => break,
                n => parts.push(u64::try_from(n).expect("the kernel copies it")),
            }
        }
        drop((from, to));
        assert_eq!(parts, [COPIES, film.len() as u64 - COPIES], "it is copied over there");
        assert!(fs::read(shared.join("Trip/copy.mp4")).unwrap() == film && fs::read(at.join("Trip/copy.mp4")).unwrap() == film);
        run("cp Trip/film.mp4 Trip/again.mp4; cmp Trip/film.mp4 Trip/again.mp4; rm Trip/copy.mp4 Trip/again.mp4");

        // In the middle of it, while it gets another name, and its end cut off.
        let open = || File::options().read(true).write(true).open(at.join("Trip/film.mp4")).unwrap();
        let (f, mut also) = (open(), open());
        f.write_all_at(b"middle", 10_000_000).unwrap();
        let mut b6 = [0; 6];
        also.read_exact_at(&mut b6, 10_000_000).unwrap();
        run("mv Trip/film.mp4 'Second trip/Film.mp4'; ! test -e Trip/film.mp4");
        f.write_all_at(b"later", 11_000_000).unwrap();
        also.seek(SeekFrom::End(-3)).unwrap();
        also.write_all(b"the end").unwrap();
        drop((f, also));
        let now = fs::read(shared.join("Second trip/Film.mp4")).unwrap();
        assert_eq!((&b6, &now[10_000_000..10_000_006], &now[11_000_000..11_000_005]), (b"middle", &b"middle"[..], &b"later"[..]));
        assert_eq!((&now[20_000_000..], &now[..1000]), (&b"the end"[..], &film[..1000]));
        run("truncate -s 5 'Second trip/Film.mp4'");
        assert_eq!(fs::read(shared.join("Second trip/Film.mp4")).unwrap(), film[..5]);

        // The ways in which programs save.
        run("echo saved > .goutputstream-ABC123; mv .goutputstream-ABC123 Trip/notes.txt");
        assert_eq!(there("Trip/notes.txt"), "saved\n");
        run("sed -i s/saved/stream/ Trip/notes.txt");
        assert_eq!(there("Trip/notes.txt"), "stream\n");
        if has("vim") {
            run("vim -u NONE -N -es -c 's/stream/vim/' -c wq Trip/notes.txt");
            assert_eq!(there("Trip/notes.txt"), "vim\n");
        }
        let mut f = File::create(at.join(".xdp-letter-1")).unwrap();
        f.write_all(b"while ").unwrap();
        run("mv .xdp-letter-1 letter.txt");
        f.write_all(b"open").unwrap();
        drop(f);
        assert_eq!(there("letter.txt"), "while open");
        run("mkdir -p .fr-abc/Photos/1; echo x > .fr-abc/Photos/1/x; mv .fr-abc/Photos Photos; rmdir .fr-abc");
        assert_eq!(there("Photos/1/x"), "x\n");

        // What would not get there is refused, and nothing hidden is over there.
        run("! mkdir .git && ! touch Trip/.env && ! mv Trip/notes.txt Trip/.notes.txt && ! ln -s Trip t && test -e Trip/notes.txt");
        let hidden = Command::new("find").arg(&shared).args(["-name", ".*"]).output().unwrap();
        assert!(hidden.stdout.is_empty(), "{}", String::from_utf8_lossy(&hidden.stdout));
        assert_eq!(fs::rename(at.join("Photos"), at.join("Trip")).unwrap_err().raw_os_error(), Some(libc::ENOTEMPTY));

        // Many small ones.
        fs::create_dir(t.join("many")).unwrap();
        (0..300).for_each(|i| fs::write(t.join(format!("many/{i}")), format!("{i}")).unwrap());
        let start = Instant::now();
        run("cp -r \"$T/many\" Trip/");
        println!("300 files in {:?}", start.elapsed());
        assert_eq!((run("ls Trip/many | wc -l"), there("Trip/many/299")), ("300\n".into(), "299".into()));
        run("rm -r Trip/many; ! test -e Trip/many");

        // Into the bin over there, and out of it again.
        fs::write(shared.join("mine.txt"), "mine").unwrap();
        thread::sleep(FRESH + Duration::from_millis(300));
        run("rm mine.txt");
        assert!(!shared.join("mine.txt").exists() && fs::read_to_string(bin.join("mine.txt")).unwrap() == "mine");
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 1, "what was made a moment ago is not kept");
        if has("gio") {
            run("gio trash 'Second trip'; ! test -e 'Second trip'; test -d \"$BIN/files/Second trip\"; grep -q Path=Second%20trip $BIN/info/*");
            assert!(bin.join("Second trip/Film.mp4").exists() && !shared.join("Second trip").exists());
            run("mv \"$BIN/files/Second trip\" 'Back again'; test -s 'Back again/a.txt'");
            assert_eq!(there("Back again/a.txt"), "hello\nworld\n");
            run("gio trash 'Back again'; rm -r $BIN; ! test -e $BIN");
            assert!(bin.join("Second trip").exists() || bin.join("Back again").exists());
        }
        let free: Vec<u64> = run("df -B1 --output=size,avail . | tail -n 1").split_whitespace().map(|n| n.parse().unwrap()).collect();
        assert!(free[0] > free[1] && free[1] > 0);

        // It may no longer.
        b.share(shared.clone(), Arc::new(Keeps(bin.clone())), false);
        thread::sleep(FRESH + Duration::from_millis(300));
        assert_eq!(fs::write(at.join("Trip/notes.txt"), "x").unwrap_err().raw_os_error(), Some(libc::EACCES));
        assert_eq!(there("Trip/notes.txt").lines().count(), 1);
        drop(m);
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn a_folder_is_known_without_asking_again_what_was_changed_in_it() {
        let e = |name: &str, size| Entry { name: name.into(), size, ..Default::default() };
        let seen = |all: &[Entry]| Seen { entries: all.into(), mark: mark(all) };
        let mut l = Listing::new(seen(&[e("a", 1), e("b", 2), e("c", 3)]));
        l.note("a", None);
        l.note("d", Some(e("d", 4)));
        l.note("c", Some(e("c", 5)));
        l.note("none", None);
        assert_eq!(l.mark, mark(&[e("b", 2), e("c", 5), e("d", 4)]));
        assert_eq!((l.about("c").unwrap().size, l.about("d").unwrap().size, l.about("a")), (5, 4, None));
    }

    #[test]
    fn the_kernel_knows_things_by_numbers() {
        let mut t = Tree::new();
        let a = About { folder: false, size: 1, modified_ms: 2, changes: false, own: false };
        let one = t.tell("DCIM/a.jpg".into(), a);
        assert_eq!(t.tell("DCIM/a.jpg".into(), About { size: 3, ..a }), one);
        let other = t.tell("DCIM/b.jpg".into(), a);
        assert!(one != other && one > LABEL_NODE && other > LABEL_NODE);
        assert_eq!((t.place(one), t.nodes[&one].about.size), (Ok("DCIM/a.jpg".into()), 3));
        t.forget(&[(one, 1), (TOP, 5)]);
        assert!(t.place(one).is_ok());
        t.forget(&[(one, 1)]);
        assert_eq!(t.place(one), Err(libc::ESTALE));
        assert_ne!(t.tell("DCIM/a.jpg".into(), a), one);
        assert_eq!(t.place(TOP), Ok("".into()));

        // Whatever was known goes along with its folder, and gives way to what is put there.
        let (day, note) = (t.tell("Trip/day 1".into(), a), t.tell("Trip/day 1/note".into(), a));
        let (other, near) = (t.tell("Old/day".into(), a), t.tell("Trip/day 10".into(), a));
        t.moved("Trip/day 1", "Old/day");
        assert_eq!((t.place(day), t.place(note), t.place(near)), (Ok("Old/day".into()), Ok("Old/day/note".into()), Ok("Trip/day 10".into())));
        assert_eq!((t.tell("Old/day".into(), a), t.tell("Old/day/note".into(), a)), (day, note));
        t.forget(&[(other, 1)]);
        assert_eq!(t.tell("Old/day".into(), a), day);
        t.gone("Old");
        assert_ne!(t.tell("Old/day/note".into(), a), note);
    }

    #[test]
    fn helpers_are_known_by_their_names() {
        let is = |words: &[&str]| paints(words.join("\0").as_bytes());
        assert_eq!(is(&["/usr/bin/totem-video-thumbnailer", "-s", "512", "file:///x"]), Some(512));
        assert_eq!(is(&["gnome-thumbnail-font", "--size", "128", "file:///x"]), Some(128));
        assert_eq!(is(&["ffmpegthumbnailer", "-i", "x", "-s"]), Some(SMALL));
        assert_eq!(is(&["/usr/lib/x86_64-linux-gnu/tumbler-1/tumblerd"]), Some(SMALL));
        assert_eq!(is(&["/usr/libexec/kf6/kioworker", "/usr/lib/qt6/plugins/kf6/kio/thumbnail.so", "thumbnail", ""]), Some(SMALL));
        // What they open does not matter.
        assert_eq!((is(&["/usr/bin/eog", "/home/me/thumbnail.so"]), is(&["cp", "thumbnailer"]), is(&[""])), (None, None, None));
    }

    #[test]
    fn names_that_lead_elsewhere_are_none() {
        let e = |name: &str| Entry { name: name.into(), size: 5, ..Default::default() };
        let all = ["a.txt", "..", "a/b", "", ".", "x\0y", "\u{e7}\u{e3}o"];
        let l = Listing::new(Seen { entries: all.iter().map(|n| e(n)).collect(), mark: 1 });
        assert_eq!(l.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["a.txt", "\u{e7}\u{e3}o"]);
        assert_eq!(l.about("\u{e7}\u{e3}o").unwrap().size, 5);
        assert_eq!(l.about(".."), None);
    }

    #[test]
    fn it_gets_a_folder_of_its_own() {
        let t = std::env::temp_dir().join(format!("wunoo-mount-{}", std::process::id()));
        let within = t.join("Wunoo");
        let one = place(&within, "Ana's phone").unwrap();
        assert_eq!(one, within.join("Ana's phone"));
        // An empty one is taken again, but not one with something in it.
        assert_eq!(place(&within, "Ana's phone").unwrap(), one);
        fs::write(one.join("mine"), "x").unwrap();
        assert_eq!(place(&within, "Ana's phone").unwrap(), within.join("Ana's phone 2"));
        assert_eq!(place(&within, "../..").unwrap(), within.join("Device"));
        assert_eq!(place(&within, " a/b\n").unwrap(), within.join("a b"));
        tidy(&one);
        assert!(one.join("mine").exists());
        for n in ["Ana's phone 2", "Device", "a b"] {
            tidy(&within.join(n));
        }
        fs::remove_file(one.join("mine")).unwrap();
        tidy(&one);
        assert!(!within.exists());
        fs::remove_dir(&t).unwrap();
    }
}
