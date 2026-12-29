//! Changing the files of another device, if somebody has allowed that there: new ones, other
//! names, and what is in them, piece by piece and in any order. Each change goes over a stream of
//! its own, as each question does, see `far.rs`, and counts once the other device says it is done.
//!
//! Whoever writes into a file does not wait for each piece. But only so much is on its way that
//! the rest takes a moment at the end: otherwise a file manager says that all is copied, and then
//! stands still. If the link breaks, what was not yet said to be there goes once more over the
//! next one. Each piece says where it belongs, so it does no harm that it comes twice. Everything
//! else has a name, and what was done under that name gets the same answer again.

use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File, OpenOptions},
    hash::Hash,
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, anyhow, bail};
use bytes::Bytes;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::{sync::Notify, task::spawn_blocking, time::timeout};

use crate::{
    far::{Found, GIVES_UP, LONG, Shared, Unread, Want, What, Why, ms, no, now},
    folders,
    handoff::new_id,
    identity::DeviceId,
    node::{Inner, Node, WunooError},
    proto::{Entry, read_frame, write_frame},
};

/// No piece is larger.
const PIECE: usize = 1024 * 1024;
/// A device copies so much of a file of its own at a time. Even a slow disk has done that before somebody
/// takes it for lost, and whoever wants the copy sees that it goes on.
pub const COPIES: u64 = 16 * 1024 * 1024;
/// So much of a file may be on its way at least, and at most, whatever the link takes.
const ON_WAY: (u64, u64) = (128 * 1024, 4 * 1024 * 1024);
/// So many answers are kept in mind, and so much of what was made here lately or is in the bin.
const ANSWERS: usize = 256;
const THINGS: usize = 20_000;
/// Whoever has made a file so short a time ago may also do away with it.
const LATELY: Duration = Duration::from_secs(10 * 60);

/// What is to become of a file or folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) enum Change {
    /// There is one of that name from now on: a folder, or a file with nothing in it.
    New { folder: bool },
    /// It has this place from now on. What was there goes, if it may.
    Move { to: String, over: bool },
    /// It goes for good as far as whoever wants that knows, and into the bin here. A folder only
    /// if nothing is in it.
    Remove { folder: bool },
    /// It goes into the bin with all that is in it.
    Bin,
    /// What has this name in the bin gets this place.
    Back { bin: String },
    /// A file is so long, and was changed then.
    Set { size: Option<u64>, modified_ms: Option<u64> },
    /// `much` of it, `from` there on, is in the file `to` as well, from `at` on. No more than
    /// [`COPIES`], and `size` says how much it was. So nothing of it goes there and back.
    Copy { to: String, from: u64, at: u64, much: u64 },
}

/// All of a file, whose bytes follow.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Whole {
    size: u64,
    modified_ms: Option<u64>,
    /// What is called so there goes.
    over: bool,
}

/// Comes before the bytes of each piece. The one without any says that this was all.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Piece {
    at: u64,
    much: u64,
}

/// The answer to each piece, once it is in the file.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Written {
    why: Why,
    error: Option<String>,
    /// How the file is now.
    size: u64,
    modified_ms: u64,
}

/// Goes wrong for a reason that a program can make something of.
#[derive(Debug, thiserror::Error)]
#[error("{1}")]
pub(crate) struct Because(pub Why, pub String);

fn because<T>(why: Why, text: &str) -> Result<T> {
    Err(Because(why, text.into()).into())
}

/// The reason, as far as it is known.
pub(crate) fn why(e: &anyhow::Error) -> Why {
    if let Some(Because(w, _)) = e.downcast_ref() {
        return *w;
    }
    match e.downcast_ref::<std::io::Error>().map(std::io::Error::kind) {
        Some(ErrorKind::NotFound) => Why::Gone,
        Some(ErrorKind::AlreadyExists) => Why::Exists,
        Some(ErrorKind::DirectoryNotEmpty) => Why::NotEmpty,
        Some(ErrorKind::StorageFull | ErrorKind::QuotaExceeded) => Why::Full,
        _ => Why::Other,
    }
}

// The one that has the files

/// What others have done here, as long as this program runs.
pub(crate) struct Done {
    answers: Mutex<Last<String, Found, ANSWERS>>,
    /// Where it is, by the name that the others have for it.
    bins: Mutex<Last<String, String, THINGS>>,
    made: Mutex<Last<Id, Instant, THINGS>>,
    /// A folder with notes about files that are not whole yet.
    parts: PathBuf,
}

/// The last ones, and no more than `MOST` of them.
struct Last<K, V, const MOST: usize> {
    all: HashMap<K, V>,
    /// As they came. Some may be gone.
    order: VecDeque<K>,
}

impl<K, V, const MOST: usize> Default for Last<K, V, MOST> {
    fn default() -> Self {
        Self { all: HashMap::new(), order: VecDeque::new() }
    }
}

impl<K: Clone + Eq + Hash, V, const MOST: usize> Last<K, V, MOST> {
    fn put(&mut self, k: K, v: V) {
        self.all.insert(k.clone(), v);
        self.order.push_back(k);
        if self.order.len() > MOST
            && let Some(k) = self.order.pop_front()
        {
            self.all.remove(&k);
        }
    }
}

impl Done {
    /// What was on its way when this program ended the last time goes away.
    pub(crate) fn new(parts: PathBuf) -> Self {
        for note in fs::read_dir(&parts).into_iter().flatten().flatten() {
            let at = PathBuf::from(fs::read_to_string(note.path()).unwrap_or_default());
            // Nothing else is ever touched because of a note.
            let gone = at.file_name() != Some(&note.file_name()) || fs::remove_file(&at).map_or_else(|e| e.kind() == ErrorKind::NotFound, |()| true);
            if gone {
                let _ = fs::remove_file(note.path());
            }
        }
        Self { answers: Mutex::default(), bins: Mutex::default(), made: Mutex::default(), parts }
    }

    /// A place beside `to` for a new one of it, so that it only has to get another name.
    fn part(&self, to: &Path) -> std::io::Result<Part> {
        let name = format!(".wunoo-{}", new_id());
        let part = Part { at: to.with_file_name(&name), note: self.parts.join(name) };
        fs::create_dir_all(&self.parts)?;
        fs::write(&part.note, part.at.to_string_lossy().as_bytes())?;
        Ok(part)
    }

    /// Does it if that was not done yet, one after the other. Either way this is what came of it.
    fn once(&self, name: String, work: impl FnOnce() -> Found) -> Found {
        let mut all = self.answers.lock();
        if let Some(f) = all.all.get(&name) {
            return f.clone();
        }
        let f = work();
        all.put(name, f.clone());
        f
    }

    fn known(&self, name: &str) -> Option<Found> {
        self.answers.lock().all.get(name).cloned()
    }

    fn made(&self, at: &Path) {
        if let Some(id) = id(at) {
            self.made.lock().put(id, Instant::now());
        }
    }

    /// Whether others made it a moment ago. It counts for one answer.
    fn was_made_lately(&self, at: &Path) -> bool {
        id(at).is_some_and(|id| self.made.lock().all.remove(&id).is_some_and(|t| t.elapsed() < LATELY))
    }
}

impl Shared {
    /// Does it, and says which places on the disk are not as they were. The last one is where it is
    /// now, if it still is.
    fn change(&self, place: &str, c: Change) -> Result<(Vec<PathBuf>, Found)> {
        let (root, done) = (&self.root, &self.done);
        let fine = |bin| Found { allowed: true, bin, ..Default::default() };
        match c {
            Change::New { folder } => {
                let at = folders::new_place(root, place)?;
                if folder {
                    fs::create_dir(&at)?;
                } else {
                    OpenOptions::new().write(true).create_new(true).open(&at)?;
                    done.made(&at);
                }
                Ok((vec![at], fine(String::new())))
            }
            Change::Move { to, over } => {
                let (from, to) = (folders::known_place(root, place)?, folders::new_place(root, &to)?);
                if to.starts_with(&from) && to != from {
                    bail!("a folder cannot be put into itself");
                }
                // The same one with other capitals is no other.
                if !over && to.symlink_metadata().is_ok() && !same(&from, &to) {
                    return because(Why::Exists, "something is called so there");
                }
                // So programs save: what they made a moment ago takes the place of what was there. If
                // that was somebody's, so is this then.
                if to.symlink_metadata().is_ok() && done.was_made_lately(&from) {
                    as_open(&from, &to);
                    if done.was_made_lately(&to) {
                        done.made(&from);
                    }
                }
                fs::rename(&from, &to)?;
                Ok((vec![from, to], fine(String::new())))
            }
            Change::Remove { folder } => {
                let at = folders::known_place(root, place)?;
                if folder != at.is_dir() {
                    return because(Why::Gone, "it is something else by now");
                }
                if folder && !folders::all(root, place)?.is_empty() {
                    return because(Why::NotEmpty, "something is in it");
                }
                // What has nothing in it needs no bin, nor what programs make for a moment.
                let away = if folder { fs::remove_dir(&at).is_ok() } else { at.metadata()?.len() == 0 || done.was_made_lately(&at) };
                if !away {
                    self.bin(&at)?;
                } else if !folder {
                    fs::remove_file(&at)?;
                }
                Ok((vec![at], fine(String::new())))
            }
            Change::Bin => {
                let at = folders::known_place(root, place)?;
                let (bin, is) = (new_id(), self.bin(&at)?);
                done.bins.lock().put(bin.clone(), is);
                Ok((vec![at], fine(bin)))
            }
            Change::Back { bin } => {
                let to = folders::new_place(root, place)?;
                if to.symlink_metadata().is_ok() {
                    return because(Why::Exists, "something is called so there");
                }
                let is = done.bins.lock().all.remove(&bin);
                if !is.is_some_and(|b| self.keeper.take_back(b, to.to_string_lossy().into_owned())) {
                    return because(Why::Gone, "it is no longer in the bin");
                }
                Ok((vec![to], fine(String::new())))
            }
            Change::Set { size, modified_ms } => {
                let at = folders::known_place(root, place)?;
                if let Some(n) = size {
                    OpenOptions::new().write(true).open(folders::file(root, place)?)?.set_len(n)?;
                }
                if let Some(t) = modified_ms {
                    set_modified(&at, t)?;
                }
                Ok((vec![at], fine(String::new())))
            }
            Change::Copy { to, from, at, much } => {
                let (source, to) = (folders::file(root, place)?, folders::file(root, &to)?);
                let much = much.min(COPIES);
                if from.abs_diff(at) < much && same(&source, &to) {
                    bail!("a part of a file cannot be copied over itself");
                }
                let (mut a, mut b) = (File::open(source)?, OpenOptions::new().write(true).open(&to)?);
                a.seek(SeekFrom::Start(from))?;
                b.seek(SeekFrom::Start(at))?;
                // The disk may do that by itself, or only note that both have the same.
                let size = std::io::copy(&mut a.take(much), &mut b)?;
                Ok((vec![to], Found { size, ..fine(String::new()) }))
            }
        }
    }

    /// Where it is now. Nothing goes without a bin for it.
    fn bin(&self, at: &Path) -> Result<String> {
        self.keeper.bin(at.to_string_lossy().into_owned()).ok_or_else(|| anyhow!("there is no bin for it"))
    }

    fn tell_changed(&self, all: Vec<PathBuf>) {
        for p in all {
            self.keeper.changed(p.to_string_lossy().into_owned());
        }
    }

    /// Another device wants to change something here, and has this name for that.
    pub(crate) async fn change_here(self, name: String, place: String, c: Change, send: &mut quinn::SendStream) -> Result<()> {
        if !self.changes {
            return write_frame(send, &Found::default()).await;
        }
        let done = self.done.clone();
        // It does no harm twice, and nobody else has to wait for it.
        let copies = matches!(c, Change::Copy { .. });
        let work = move || match self.change(&place, c) {
            Ok((all, f)) => {
                let entry = all.last().and_then(|p| folders::entry(p));
                // More of it comes at once.
                if !copies || f.size < COPIES {
                    self.tell_changed(all);
                }
                Found { entry, ..f }
            }
            Err(e) => no(&e),
        };
        let f = spawn_blocking(move || if copies { work() } else { done.once(name, work) }).await?;
        write_frame(send, &f).await
    }

    /// Another device gives a file as a whole. What is called so here goes only once all of the new
    /// one is there.
    pub(crate) async fn take_here(self, name: String, place: String, w: Whole, send: &mut quinn::SendStream, recv: &mut quinn::RecvStream) -> Result<()> {
        if !self.changes {
            return write_frame(send, &Found::default()).await;
        }
        let done = self.done.clone();
        let (known, name) = spawn_blocking(move || (done.known(&name), name)).await?;
        let f = match known {
            Some(f) => f,
            None => self.take_whole(name, &place, &w, recv).await.unwrap_or_else(|e| no(&e)),
        };
        write_frame(send, &f).await
    }

    async fn take_whole(self, name: String, place: &str, w: &Whole, recv: &mut quinn::RecvStream) -> Result<Found> {
        let to = folders::new_place(&self.root, place)?;
        if to.is_dir() || (!w.over && to.symlink_metadata().is_ok()) {
            return because(Why::Exists, "something is called so there");
        }
        let part = self.done.part(&to)?;
        let mut file = OpenOptions::new().write(true).create_new(true).open(&part.at)?;
        let mut size = 0;
        while let Some(c) = recv.read_chunk(PIECE, true).await? {
            size += c.bytes.len() as u64;
            file = spawn_blocking(move || file.write_all(&c.bytes).map(|()| file)).await??;
        }
        if size != w.size {
            bail!("only {size} of {} bytes came", w.size);
        }
        let (modified, done) = (w.modified_ms, self.done.clone());
        let put = move || -> Result<Found> {
            if let Some(t) = modified {
                file.set_modified(UNIX_EPOCH + Duration::from_millis(t))?;
            }
            let there = to.symlink_metadata().is_ok();
            // What takes the place of something passing is no more than that.
            let passing = !there || self.done.was_made_lately(&to);
            if there {
                as_open(&part.at, &to);
            }
            fs::rename(&part.at, &to)?;
            if passing {
                self.done.made(&to);
            }
            let entry = folders::entry(&to);
            self.tell_changed(vec![to]);
            Ok(Found { allowed: true, entry, ..Default::default() })
        };
        Ok(spawn_blocking(move || done.once(name, || put().unwrap_or_else(|e| no(&e)))).await?)
    }

    /// Another device writes into this file.
    pub(crate) async fn write_here(self, place: String, send: &mut quinn::SendStream, recv: &mut quinn::RecvStream) -> Result<()> {
        if !self.changes {
            return write_frame(send, &Found::default()).await;
        }
        let root = self.root.clone();
        let open = move || -> Result<(PathBuf, File)> {
            let at = folders::file(&root, &place)?;
            let file = OpenOptions::new().write(true).open(&at)?;
            Ok((at, file))
        };
        let (at, mut file) = match spawn_blocking(open).await? {
            Ok(f) => f,
            Err(e) => return write_frame(send, &no(&e)).await,
        };
        write_frame(send, &Found { allowed: true, ..Default::default() }).await?;
        loop {
            let p: Piece = read_frame(recv).await?;
            if p.much == 0 {
                let me = self.clone();
                spawn_blocking(move || me.tell_changed(vec![at])).await?;
                return write_frame(send, &Written::default()).await;
            }
            if p.much > PIECE as u64 {
                bail!("a piece of {} bytes", p.much);
            }
            let mut bytes = vec![0; p.much as usize];
            recv.read_exact(&mut bytes).await?;
            let write = move || {
                let done = file.seek(SeekFrom::Start(p.at)).and_then(|_| file.write_all(&bytes)).and_then(|()| file.metadata());
                (file, done)
            };
            let (f, done) = spawn_blocking(write).await?;
            file = f;
            let said = match done {
                Ok(m) => Written { size: m.len(), modified_ms: folders::modified(&m), ..Default::default() },
                Err(e) => {
                    let e = e.into();
                    Written { why: why(&e), error: Some(format!("{e:#}")), ..Default::default() }
                }
            };
            write_frame(send, &said).await?;
            if said.error.is_some() {
                return Ok(());
            }
        }
    }
}

/// A file that is not whole yet. It does not stay so, nor if this program ends before it is.
struct Part {
    at: PathBuf,
    note: PathBuf,
}

impl Drop for Part {
    fn drop(&mut self) {
        // By now it may have its own name.
        let _ = fs::remove_file(&self.at);
        let _ = fs::remove_file(&self.note);
    }
}

/// Whoever may read or run the `old` file, and nobody else, may do so with the new one that takes
/// its place. Some disks know nothing of that.
fn as_open(new: &Path, old: &Path) {
    if let Ok(m) = old.metadata()
        && m.is_file()
    {
        let _ = fs::set_permissions(new, m.permissions());
    }
}

/// Whether both are names of the same thing.
fn same(a: &Path, b: &Path) -> bool {
    a == b || (id(a).is_some() && id(a) == id(b))
}

/// What it is, whatever it is called. The number of one that is gone may be given to a new one, so
/// the time when it came to be belongs to it.
type Id = (u64, u64, Option<SystemTime>);

#[cfg(unix)]
fn id(p: &Path) -> Option<Id> {
    use std::os::unix::fs::MetadataExt;
    p.symlink_metadata().ok().map(|m| (m.dev(), m.ino(), m.created().ok()))
}

/// Here the number also counts how often it was given. The time would mislead: a new file gets that
/// of an old one that was called the same a moment ago.
#[cfg(windows)]
fn id(p: &Path) -> Option<Id> {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        /// Fills in a `BY_HANDLE_FILE_INFORMATION`, which is 13 numbers of 32 bits.
        fn GetFileInformationByHandle(file: RawHandle, info: *mut [u32; 13]) -> i32;
    }
    const DISK: usize = 7;
    const HIGH: usize = 11;
    const LOW: usize = 12;
    let (f, mut info) = (at_all(p, 0).ok()?, [0; 13]);
    // SAFETY: the file is open until the end of this function, and there is room for all of the answer.
    let known = unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } != 0;
    known.then(|| (info[DISK].into(), u64::from(info[HIGH]) << 32 | u64::from(info[LOW]), None))
}

#[cfg(not(any(unix, windows)))]
fn id(_: &Path) -> Option<Id> {
    None
}

/// Opens whatever is there, also a folder or a link itself, with no more rights than `access`.
#[cfg(windows)]
fn at_all(p: &Path, access: u32) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    OpenOptions::new().access_mode(access).custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT).open(p)
}

/// Says when that file or folder was changed. Reading is right enough for its owner, except on Windows.
fn set_modified(at: &Path, ms: u64) -> std::io::Result<()> {
    #[cfg(windows)]
    let f = {
        const WRITE_ATTRIBUTES: u32 = 0x0100;
        at_all(at, WRITE_ATTRIBUTES)?
    };
    #[cfg(not(windows))]
    let f = File::open(at)?;
    f.set_modified(UNIX_EPOCH + Duration::from_millis(ms))
}

// The one that changes them

/// Each says how the file or folder is afterwards, as far as that device knows.
impl Node {
    async fn change_there(&self, peer: &str, place: &str, c: Change, patience: Duration) -> Result<Found, Unread> {
        Ok(self.inner().ask_there(peer, place, What::Change(c), patience).await?.0)
    }

    /// Makes a folder at `place` of that device, or a file with nothing in it.
    pub async fn make_there(&self, peer: &str, place: &str, folder: bool, patience: Duration) -> Result<Option<Entry>, Unread> {
        Ok(self.change_there(peer, place, Change::New { folder }, patience).await?.entry)
    }

    /// Gives a file or folder of that device another place. If something is there it goes, if it
    /// may be `over` it.
    pub async fn move_there(&self, peer: &str, place: &str, to: &str, over: bool, patience: Duration) -> Result<Option<Entry>, Unread> {
        Ok(self.change_there(peer, place, Change::Move { to: to.into(), over }, patience).await?.entry)
    }

    /// Does away with a file, or a folder with nothing in it. That device may still have it in its
    /// bin.
    pub async fn remove_there(&self, peer: &str, place: &str, folder: bool, patience: Duration) -> Result<(), Unread> {
        self.change_there(peer, place, Change::Remove { folder }, patience).await.map(drop)
    }

    /// Puts a file, or a folder with all that is in it, into the bin of that device. For a while it
    /// can be taken `back_there` by the name that this returns.
    pub async fn bin_there(&self, peer: &str, place: &str, patience: Duration) -> Result<String, Unread> {
        Ok(self.change_there(peer, place, Change::Bin, patience).await?.bin)
    }

    /// Takes it out of the bin of that device, to this place.
    pub async fn back_there(&self, peer: &str, bin: &str, place: &str, patience: Duration) -> Result<Option<Entry>, Unread> {
        Ok(self.change_there(peer, place, Change::Back { bin: bin.into() }, patience).await?.entry)
    }

    /// Makes a file of that device so long, and says when it was changed.
    pub async fn set_there(
        &self,
        peer: &str,
        place: &str,
        size: Option<u64>,
        modified_ms: Option<u64>,
        patience: Duration,
    ) -> Result<Option<Entry>, Unread> {
        Ok(self.change_there(peer, place, Change::Set { size, modified_ms }, patience).await?.entry)
    }

    /// That device copies a part of a file to another one that it has, `at` that place in it. Says how
    /// much that was, which is less than [`COPIES`] and than `much` only at the end of the file. Older
    /// ones cannot do that.
    #[allow(clippy::too_many_arguments)]
    pub async fn copy_part_there(
        &self,
        peer: &str,
        place: &str,
        from: u64,
        to: &str,
        at: u64,
        much: u64,
        patience: Duration,
    ) -> Result<(u64, Option<Entry>), Unread> {
        let f = self.change_there(peer, place, Change::Copy { to: to.into(), from, at, much }, patience).await?;
        Ok((f.size, f.entry))
    }

    /// That device makes a copy of a whole file, which was changed then as far as others know. There is
    /// none if not all of it could be copied.
    pub async fn copy_there(&self, peer: &str, place: &str, to: &str, modified_ms: Option<u64>, patience: Duration) -> Result<Option<Entry>, Unread> {
        self.make_there(peer, to, false, patience).await?;
        let mut done = 0;
        loop {
            match self.copy_part_there(peer, place, done, to, done, COPIES, patience).await {
                Ok((n, entry)) => {
                    done += n;
                    if n < COPIES {
                        return if modified_ms.is_some() { self.set_there(peer, to, None, modified_ms, patience).await } else { Ok(entry) };
                    }
                }
                Err(e) => {
                    let _ = self.remove_there(peer, to, false, patience).await;
                    return Err(e);
                }
            }
        }
    }

    /// Makes this the file at `place` of that device, all at once: whoever looks there sees either
    /// what was there before, if it may be `over` that, or all of this.
    pub async fn put_there(
        &self,
        peer: &str,
        place: &str,
        file: Arc<File>,
        modified_ms: Option<u64>,
        over: bool,
        patience: Duration,
    ) -> Result<Option<Entry>, Unread> {
        let size = file.metadata().map_or(0, |m| m.len());
        let want = Want { name: new_id(), place: place.into(), what: What::Whole(Whole { size, modified_ms, over }) };
        let me = self.inner();
        let put = async {
            loop {
                let conn = me.reach(peer).await;
                match put(&conn, &want, &file).await {
                    Ok(f) => return Ok(f.fine()?.entry),
                    Err(e) if conn.close_reason().is_none() => return Err(Unread::No(Why::Other, format!("{e:#}"))),
                    Err(e) => tracing::debug!("giving it once more: {e:#}"),
                }
            }
        };
        // A large one takes its time.
        me.patiently_for(peer, patience, LONG + Duration::from_secs(size / 10_000), put).await
    }

    /// How much room that device has for files, and how much of it is free.
    pub async fn space_there(&self, peer: &str, patience: Duration) -> Result<(u64, u64), Unread> {
        let (f, _) = self.inner().ask_there(peer, "", What::Space, patience).await?;
        Ok((f.size, f.free))
    }

    /// To write into the file at `place` of that device, which has to be there.
    pub fn write_there(&self, peer: &str, place: &str) -> FarWriter {
        let node = self.inner().clone();
        let w = Arc::new(Writing { node, peer: peer.into(), place: place.into(), queue: Mutex::default(), moved: Notify::new() });
        FarWriter(w)
    }
}

/// The same for apps that wait, see `far.rs`.
#[cfg_attr(feature = "ffi", uniffi::export)]
impl Node {
    /// See [`Node::make_there`]. False if something is called so there.
    pub fn make_now(&self, peer: String, place: String, folder: bool, patience: u32) -> Result<bool, WunooError> {
        now(self.inner(), async { unless_there(self.make_there(&peer, &place, folder, ms(patience)).await) })
    }

    /// See [`Node::move_there`]. False if something is called so there: nothing goes over it.
    pub fn move_now(&self, peer: String, place: String, to: String, patience: u32) -> Result<bool, WunooError> {
        now(self.inner(), async { unless_there(self.move_there(&peer, &place, &to, false, ms(patience)).await) })
    }

    /// See [`Node::copy_there`]. False if something is called so there.
    pub fn copy_now(&self, peer: String, place: String, to: String, modified_ms: Option<u64>, patience: u32) -> Result<bool, WunooError> {
        now(self.inner(), async { unless_there(self.copy_there(&peer, &place, &to, modified_ms, ms(patience)).await) })
    }

    /// See [`Node::bin_there`].
    pub fn bin_now(&self, peer: String, place: String, patience: u32) -> Result<(), WunooError> {
        now(self.inner(), async { self.bin_there(&peer, &place, ms(patience)).await.map(drop) })
    }

    /// Nothing is in that file any more.
    pub fn empty_now(&self, peer: String, place: String, patience: u32) -> Result<(), WunooError> {
        now(self.inner(), async { self.set_there(&peer, &place, Some(0), None, ms(patience)).await.map(drop) })
    }

    pub fn write_now(&self, peer: String, place: String) -> Arc<FarWriter> {
        Arc::new(self.write_there(&peer, &place))
    }
}

fn unless_there<T>(r: Result<T, Unread>) -> Result<bool, Unread> {
    match r {
        Ok(_) => Ok(true),
        Err(Unread::No(Why::Exists, _)) => Ok(false),
        Err(e) => Err(e),
    }
}

async fn put(conn: &quinn::Connection, want: &Want, file: &Arc<File>) -> Result<Found> {
    let (mut send, mut recv) = conn.open_bi().await?;
    let _ = send.set_priority(-1);
    let give = async {
        write_frame(&mut send, want).await?;
        let mut f = file.try_clone()?;
        // From the beginning, whoever had it before.
        f.seek(SeekFrom::Start(0))?;
        loop {
            let (g, b) = spawn_blocking(move || -> std::io::Result<(File, Vec<u8>)> {
                let mut b = Vec::with_capacity(PIECE);
                (&mut f).take(PIECE as u64).read_to_end(&mut b)?;
                Ok((f, b))
            })
            .await??;
            f = g;
            if b.is_empty() {
                return Ok(send.finish()?);
            }
            send.write_chunk(Bytes::from(b)).await?;
        }
    };
    let gave: Result<()> = give.await;
    // It may have said why it does not want any more of it.
    match read_frame(&mut recv).await {
        Ok(f) => Ok(f),
        Err(e) => gave.and(Err(e)),
    }
}

/// A file of another device, to write into it. What is still on its way gets there even if nobody
/// has this any more.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct FarWriter(Arc<Writing>);

struct Writing {
    node: Arc<Inner>,
    peer: DeviceId,
    place: String,
    queue: Mutex<Queue>,
    /// Something was put into the queue, or got there.
    moved: Notify,
}

#[derive(Default)]
struct Queue {
    /// What is not yet said to be there, and where it belongs.
    pieces: VecDeque<(u64, Bytes)>,
    /// So many of the first of them are on their way, over the connection that there is now.
    sent: usize,
    /// So many bytes are in all of them.
    much: u64,
    /// Somebody carries them there.
    runs: bool,
    /// Nothing more will come.
    last: bool,
    /// How large the file was, and when it was changed, once the last of it was there.
    now: Option<(u64, u64)>,
    error: Option<Unread>,
}

impl Writing {
    /// What the link takes in a moment.
    fn room(&self) -> u64 {
        self.node.connection(&self.peer).map_or(0, |c| 2 * c.stats().path.cwnd).clamp(ON_WAY.0, ON_WAY.1)
    }

    /// Waits until `look` has something to say, which may change whenever something has moved.
    async fn until<T>(&self, mut look: impl FnMut() -> Option<T>) -> T {
        loop {
            let moved = self.moved.notified();
            tokio::pin!(moved);
            // From now on nothing is missed.
            moved.as_mut().enable();
            if let Some(t) = look() {
                return t;
            }
            moved.await;
        }
    }

    /// Carries all of it there, over as many connections as that takes.
    async fn carry(self: Arc<Self>) {
        let mut broken = 0;
        let error = loop {
            let Ok(conn) = timeout(GIVES_UP, self.node.reach(&self.peer)).await else { break Unread::Away };
            self.queue.lock().sent = 0;
            match self.carry_over(&conn).await {
                Ok(Ok(())) => return,
                Ok(Err(e)) => break e,
                Err(e) => tracing::debug!("not all of a file got there: {e:#}"),
            }
            // The connection is still there, so it is not because of that.
            if conn.close_reason().is_none() {
                broken += 1;
                if broken == 3 {
                    break Unread::No(Why::Other, "it cannot be written".into());
                }
            }
        };
        *self.queue.lock() = Queue { runs: true, error: Some(error), ..Default::default() };
        self.moved.notify_waiters();
    }

    async fn carry_over(&self, conn: &quinn::Connection) -> Result<Result<(), Unread>> {
        let (mut send, mut recv) = conn.open_bi().await?;
        let _ = send.set_priority(-1);
        write_frame(&mut send, &Want { name: String::new(), place: self.place.clone(), what: What::Write }).await?;
        let there = async {
            loop {
                let next = self.until(|| {
                    let mut q = self.queue.lock();
                    let p = q.pieces.get(q.sent).cloned();
                    q.sent += usize::from(p.is_some());
                    // One without any bytes is the last one.
                    p.or_else(|| q.last.then(Default::default))
                });
                let (at, bytes) = next.await;
                write_frame(&mut send, &Piece { at, much: bytes.len() as u64 }).await?;
                if bytes.is_empty() {
                    send.finish()?;
                    std::future::pending::<()>().await;
                }
                send.write_chunk(bytes).await?;
            }
        };
        let back = async {
            if let Err(e) = read_frame::<Found>(&mut recv).await?.fine() {
                return Ok(Err(e));
            }
            loop {
                let w: Written = read_frame(&mut recv).await?;
                if let Some(e) = w.error {
                    return Ok(Err(Unread::No(w.why, e)));
                }
                {
                    let mut q = self.queue.lock();
                    let Some((_, b)) = q.pieces.pop_front() else { return Ok(Ok(())) };
                    q.sent -= 1;
                    q.much -= b.len() as u64;
                    q.now = Some((w.size, w.modified_ms));
                }
                self.moved.notify_waiters();
            }
        };
        tokio::select! {
            r = there => r,
            r = back => r,
        }
    }
}

impl FarWriter {
    /// These bytes belong there. Returns once they are on their way, and the device has given a
    /// sign of life within `patience`. If something goes wrong with them, the next call says so.
    pub async fn write(&self, at: u64, bytes: Bytes, patience: Duration) -> Result<(), Unread> {
        let (w, much) = (&self.0, bytes.len() as u64);
        let put = w.until(|| {
            let room = w.room();
            let mut q = w.queue.lock();
            if let Some(e) = &q.error {
                return Some(Err(e.clone()));
            }
            if q.much > 0 && q.much + much > room {
                return None;
            }
            q.much += much;
            let from = |i: usize| i * PIECE;
            let pieces = (0..bytes.len().div_ceil(PIECE)).map(|i| (at + from(i) as u64, bytes.slice(from(i)..from(i + 1).min(bytes.len()))));
            q.pieces.extend(pieces);
            if !std::mem::replace(&mut q.runs, true) {
                w.node.runtime.spawn(w.clone().carry());
            }
            Some(Ok(()))
        });
        let done = w.node.patiently(&w.peer, patience, put).await;
        w.moved.notify_waiters();
        done
    }

    /// Waits until all of it is there, and says how large the file is now and when it was changed,
    /// if anything was written since this was asked last.
    pub async fn settle(&self, patience: Duration) -> Result<Option<(u64, u64)>, Unread> {
        let w = &self.0;
        let all = w.until(|| {
            let mut q = w.queue.lock();
            q.error.clone().map(Err).or_else(|| q.pieces.is_empty().then(|| Ok(q.now.take())))
        });
        w.node.patiently(&w.peer, patience, all).await
    }
}

/// The same for apps that wait, see `far.rs`.
#[cfg_attr(feature = "ffi", uniffi::export)]
impl FarWriter {
    /// See [`FarWriter::write`].
    pub fn put_now(&self, at: u64, bytes: Vec<u8>, patience: u32) -> Result<(), WunooError> {
        now(&self.0.node, self.write(at, bytes.into(), ms(patience)))
    }

    /// See [`FarWriter::settle`].
    pub fn settle_now(&self, patience: u32) -> Result<(), WunooError> {
        now(&self.0.node, async { self.settle(ms(patience)).await.map(drop) })
    }
}

impl Drop for FarWriter {
    fn drop(&mut self) {
        self.0.queue.lock().last = true;
        self.0.moved.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_ones_are_kept_in_mind() {
        let mut l = Last::<u32, u32, 3>::default();
        (0..5).for_each(|i| l.put(i, i * 10));
        assert_eq!((l.all.len(), l.all.get(&1), l.all.get(&2)), (3, None, Some(&20)));
        assert_eq!(l.all.remove(&4), Some(40));
        l.put(5, 50);
        assert_eq!((l.all.get(&2), l.all.get(&5), l.order.len()), (None, Some(&50), 3));
    }

    #[test]
    fn what_was_on_its_way_does_not_stay() {
        let dir = tempfile::tempdir().unwrap();
        let (dir, notes) = (dir.path(), dir.path().join("data/parts"));
        let all = |at: &Path| fs::read_dir(at).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        let film = dir.join("film.mp4");
        fs::write(&film, "old").unwrap();
        let done = Done::new(notes.clone());
        drop(done.part(&film).unwrap());
        assert_eq!((all(dir).len(), all(&notes).len()), (2, 0));
        // It ends in the middle.
        let part = done.part(&film).unwrap();
        fs::write(&part.at, "ne").unwrap();
        std::mem::forget(part);
        fs::write(notes.join("film.mp4 2"), film.to_str().unwrap()).unwrap();
        assert_eq!((all(dir).len(), all(&notes).len()), (3, 2));
        Done::new(notes.clone());
        assert_eq!((all(dir).len(), all(&notes).len(), fs::read_to_string(&film).unwrap().as_str()), (2, 0, "old"));
    }
}
