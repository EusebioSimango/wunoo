//! Files of another device, as if they were here: what is in a folder, and any part of a file
//! without the rest of it. Each question goes over a stream of its own, so a large answer holds
//! up nothing else, and nothing more of it comes once nobody wants it.
//!
//! Whoever reads on and on does not have to wait for each part: the longer that goes on, the more
//! of what follows is asked for in advance. So a film plays without a break, and those that only
//! look at the beginning of a file, as many programs do, cost little. Whoever wants to show what
//! is in many files gets a small picture of each, and not all of them.

use std::{
    collections::VecDeque,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Result;
use bytes::Bytes;
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Notify, Semaphore},
    task::{AbortHandle, spawn_blocking},
    time::{sleep, timeout},
};

use crate::{
    change::{self, Change, Done, Whole},
    copied::Files,
    folders::{self, Look},
    handoff::new_id,
    identity::DeviceId,
    node::{Inner, Node, WunooError},
    proto::{Entry, Msg, decode, encode, read_frame, write_frame},
};

/// So much of a file is read at a time.
const PIECE: usize = 256 * 1024;
/// Never more than this is asked for in advance.
const AHEAD: u64 = 4 * 1024 * 1024;
/// So much stays for a while after it was read. Programs ask for a little here and there, and
/// not always in that order.
const BEHIND: u64 = 1024 * 1024;
/// So many places in a file are kept in mind, from which somebody reads on. There are more only while
/// more are waited for.
const RUNS: usize = 4;
/// Nobody waits any longer for a part whose device is away for so long.
pub(crate) const GIVES_UP: Duration = Duration::from_secs(30);
/// As often it is looked whether it is there.
const SOON: Duration = Duration::from_millis(100);
/// A device that is there gives a sign of life more often than that, whatever it is busy with.
const QUIET: Duration = Duration::from_secs(15);
/// Nobody waits longer for one answer, even then.
pub(crate) const LONG: Duration = Duration::from_secs(120);
/// No list of what is in a folder is larger.
const LIST: usize = 64 * 1024 * 1024;
/// Whoever scrolls through a thousand pictures must not keep the other device busy.
static PREVIEWS: Semaphore = Semaphore::const_new(2);
/// No small picture is larger, neither in dots nor in bytes.
const SMALL: u32 = 1024;
const SMALL_BYTES: usize = 1024 * 1024;

/// Looks after the files that the others see. Each system has its own ways to.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait Keeper: Send + Sync {
    /// A small picture of what is in that file: a JPEG that is at most `side` wide and high, or
    /// nothing.
    fn preview(&self, file: String, side: u32) -> Option<Vec<u8>>;
    /// Another device has made or changed this file or folder, or it is no longer there.
    fn changed(&self, file: String);
    /// Puts it into the bin, and says where it is now. Nothing if there is no bin for it.
    fn bin(&self, file: String) -> Option<String>;
    /// What is there in the bin gets this place, where nothing is. False if that cannot be.
    fn take_back(&self, binned: String, to: String) -> bool;
}

/// What the other devices may look through.
#[derive(Clone)]
pub(crate) struct Shared {
    pub(crate) root: PathBuf,
    pub(crate) keeper: Arc<dyn Keeper>,
    /// They may change it, too.
    pub(crate) changes: bool,
    pub(crate) done: Arc<Done>,
}

/// "Let me see this." The first frame of a stream.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Want {
    /// If something is to be done, it is done only once under this name.
    #[serde(default)]
    pub(crate) name: String,
    /// Relative to what the other device shares; empty is the top.
    pub(crate) place: String,
    pub(crate) what: What,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum What {
    /// All that is in this folder, unless it is still what had this mark.
    Folder { mark: u64 },
    /// What is called so below it.
    Find { words: String },
    /// This part of the file. So many others are to come before it.
    Part { from: u64, much: u64, after: u8 },
    /// A small picture of what is in the file.
    Small { side: u32 },
    /// Something is to become of it.
    Change(Change),
    /// Pieces of the file follow, each with its place in it, see `change.rs`.
    Write,
    /// All of the file follows.
    Whole(Whole),
    /// How much room there is.
    Space,
}

/// The first frame of each answer. The bytes of a file or a picture follow it as they are, and what
/// is in a folder follows it packed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Found {
    /// Others may do that here.
    pub(crate) allowed: bool,
    /// Why there is nothing: for people, and for programs.
    pub(crate) error: Option<String>,
    pub(crate) why: Why,
    /// Nothing has changed there.
    pub(crate) same: bool,
    pub(crate) mark: u64,
    /// There would be even more.
    pub(crate) more: bool,
    /// How large the file is now, or how much room there is in all.
    pub(crate) size: u64,
    pub(crate) free: u64,
    /// How it is after something was changed.
    pub(crate) entry: Option<Entry>,
    /// By this name it can be taken out of the bin again.
    pub(crate) bin: String,
}

impl Found {
    pub(crate) fn fine(self) -> Result<Self, Unread> {
        match self {
            f if !f.allowed => Err(Unread::Refused),
            Found { error: Some(e), why, .. } => Err(Unread::No(why, e)),
            f => Ok(f),
        }
    }
}

/// What a program can make something of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Why {
    /// It is not there.
    Gone,
    Exists,
    /// A folder still has something in it.
    NotEmpty,
    /// There is no room for it.
    Full,
    #[default]
    #[serde(other)]
    Other,
}

/// Why there is nothing to be seen or read, or nothing was changed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Unread {
    #[error("that device is out of reach")]
    Away,
    #[error("that device does not let the others do that with its files")]
    Refused,
    /// The other device says why.
    #[error("{1}")]
    No(Why, String),
}

/// What is in a folder of another device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    pub entries: Vec<Entry>,
    /// Another one as soon as anything in it has changed, see `mark`.
    pub mark: u64,
}

/// The same for the same things in whatever order, and never zero. So whoever has changed one of
/// them knows how the other device marks its folder now, and that nothing else is new there.
pub fn mark(all: &[Entry]) -> u64 {
    let one = |e: &Entry| {
        let mut h = blake3::Hasher::new();
        h.update(e.name.as_bytes()).update(&[0, e.folder.into()]);
        h.update(&e.size.to_le_bytes()).update(&e.modified_ms.to_le_bytes());
        let mut first = [0; 8];
        first.copy_from_slice(&h.finalize().as_bytes()[..8]);
        u64::from_le_bytes(first)
    };
    all.iter().map(one).fold(0, u64::wrapping_add).max(1)
}

// The one that has the files

impl Inner {
    /// Another device wants to see or read something here.
    pub(crate) async fn show_there(&self, want: Want, mut send: quinn::SendStream, mut recv: quinn::RecvStream) {
        // The news goes first, and what is on a screen.
        let after = if let What::Part { after, .. } = want.what { after } else { 0 };
        let _ = send.set_priority(-1 - i32::from(after));
        let said = if let Some(copied) = self.copies.at(&want.place) {
            tell_copied(copied, want.what, &mut send).await
        } else {
            self.tell_shared(want, &mut send, &mut recv).await
        };
        if let Err(e) = said {
            tracing::debug!("not all of it was told: {e:#}");
            let _ = send.reset(0u32.into());
            return;
        }
        let _ = send.finish();
        // What is still to go would go all the same if nobody wants it any more.
        if let Ok(Some(_)) = send.stopped().await {
            let _ = send.reset(0u32.into());
        }
    }

    async fn tell_shared(&self, want: Want, mut send: &mut quinn::SendStream, mut recv: &mut quinn::RecvStream) -> Result<()> {
        let shared = self.shared.lock().clone();
        match (shared, want.what) {
            (None, _) => write_frame(&mut send, &Found::default()).await,
            (Some(s), What::Folder { mark }) => tell_list(move || s.folder(&want.place, mark), &mut send).await,
            (Some(s), What::Find { words }) => tell_list(move || s.find(&want.place, &words), &mut send).await,
            (Some(s), What::Part { from, much, .. }) => tell_part(move || folders::file(&s.root, &want.place), from, much, &mut send).await,
            (Some(s), What::Small { side }) => tell_small(s, want.place, side, &mut send).await,
            (Some(s), What::Change(c)) => s.change_here(want.name, want.place, c, &mut send).await,
            (Some(s), What::Write) => s.write_here(want.place, &mut send, &mut recv).await,
            (Some(s), What::Whole(w)) => s.take_here(want.name, want.place, w, &mut send, &mut recv).await,
            (Some(s), What::Space) => tell_space(s.root, &mut send).await,
        }
    }

    /// Tells that device whether it may look through the files here.
    pub(crate) fn tell_shares(&self, peer: &str) {
        let shares = shares(self.shared.lock().as_ref());
        self.send(peer, shares);
    }
}

fn shares(what: Option<&Shared>) -> Msg {
    Msg::Shares { files: what.is_some(), changes: what.is_some_and(|s| s.changes) }
}

pub(crate) fn no(e: &anyhow::Error) -> Found {
    Found { allowed: true, error: Some(format!("{e:#}")), why: change::why(e), ..Default::default() }
}

impl Shared {
    fn folder(&self, place: &str, known: u64) -> Result<(Found, Vec<Entry>)> {
        let all = folders::all(&self.root, place)?;
        let mark = mark(&all);
        Ok((Found { allowed: true, same: mark == known, mark, ..Default::default() }, all))
    }

    fn find(&self, place: &str, words: &str) -> Result<(Found, Vec<Entry>)> {
        let Look { entries, more } = folders::look(&self.root, place, words)?;
        Ok((Found { allowed: true, more, ..Default::default() }, entries))
    }
}

/// The names of photos are much alike, so it is worth a lot over a slow link that they are packed.
fn pack(all: &[Entry]) -> Result<Vec<u8>> {
    let mut packs = DeflateEncoder::new(vec![], Compression::fast());
    packs.write_all(&encode(&all)?)?;
    Ok(packs.finish()?)
}

fn unpack(packed: &[u8]) -> Result<Vec<Entry>> {
    let mut all = vec![];
    DeflateDecoder::new(packed).take(LIST as u64).read_to_end(&mut all)?;
    decode(&all)
}

async fn tell_list(look: impl FnOnce() -> Result<(Found, Vec<Entry>)> + Send + 'static, send: &mut quinn::SendStream) -> Result<()> {
    let list = move || look().and_then(|(f, all)| Ok((if f.same { vec![] } else { pack(&all)? }, f)));
    match spawn_blocking(list).await? {
        Ok((all, f)) => {
            write_frame(send, &f).await?;
            Ok(send.write_chunk(Bytes::from(all)).await?)
        }
        Err(e) => write_frame(send, &no(&e)).await,
    }
}

/// It can be read, and nothing else.
async fn tell_copied(from: Result<(Arc<Files>, String)>, what: What, send: &mut quinn::SendStream) -> Result<()> {
    let (files, place) = match from {
        Ok(f) => f,
        Err(e) => return write_frame(send, &no(&e)).await,
    };
    match what {
        What::Folder { mark } => tell_list(move || files.folder(&place, mark), send).await,
        What::Part { from, much, .. } => tell_part(move || files.file(&place), from, much, send).await,
        _ => write_frame(send, &Found::default()).await,
    }
}

async fn tell_part(file: impl FnOnce() -> Result<PathBuf> + Send + 'static, from: u64, much: u64, send: &mut quinn::SendStream) -> Result<()> {
    let open = move || -> Result<(File, u64)> {
        let mut f = File::open(file()?)?;
        let size = f.metadata()?.len();
        f.seek(SeekFrom::Start(from))?;
        Ok((f, size))
    };
    let (mut file, size) = match spawn_blocking(open).await? {
        Ok(f) => f,
        Err(e) => return write_frame(send, &no(&e)).await,
    };
    write_frame(send, &Found { allowed: true, size, ..Default::default() }).await?;
    let mut left = from.saturating_add(much).min(size).saturating_sub(from);
    while left > 0 {
        let n = left.min(PIECE as u64);
        let read = move || -> std::io::Result<(File, Vec<u8>)> {
            let mut b = Vec::with_capacity(n as usize);
            (&mut file).take(n).read_to_end(&mut b)?;
            Ok((file, b))
        };
        let (f, b) = spawn_blocking(read).await??;
        // It has become shorter meanwhile.
        if b.is_empty() {
            break;
        }
        file = f;
        left -= b.len() as u64;
        send.write_chunk(Bytes::from(b)).await?;
    }
    Ok(())
}

async fn tell_small(s: Shared, place: String, side: u32, send: &mut quinn::SendStream) -> Result<()> {
    // Whoever scrolls on wants others by now.
    let wanted = send.stopped();
    let _turn = tokio::select! {
        t = PREVIEWS.acquire() => t?,
        _ = wanted => return Ok(()),
    };
    let paint = move || -> Result<Option<Vec<u8>>> {
        let file = folders::file(&s.root, &place)?;
        Ok(s.keeper.preview(file.to_string_lossy().into_owned(), side.min(SMALL)))
    };
    let small = match spawn_blocking(paint).await? {
        Ok(p) => p.unwrap_or_default(),
        Err(e) => return write_frame(send, &no(&e)).await,
    };
    write_frame(send, &Found { allowed: true, size: small.len() as u64, ..Default::default() }).await?;
    Ok(send.write_chunk(Bytes::from(small)).await?)
}

async fn tell_space(root: PathBuf, send: &mut quinn::SendStream) -> Result<()> {
    let (size, free) = spawn_blocking(move || folders::space(&root)).await?;
    write_frame(send, &Found { allowed: true, size, free, ..Default::default() }).await
}

// The one that wants them

impl Inner {
    /// As soon as that device is there.
    pub(crate) async fn reach(&self, peer: &str) -> quinn::Connection {
        loop {
            if let Some(c) = self.connection(peer) {
                return c;
            }
            sleep(SOON).await;
        }
    }

    /// The question, and all that comes back. If the link breaks meanwhile it is asked again over
    /// the next one.
    pub(crate) async fn ask_there(&self, peer: &str, place: &str, what: What, patience: Duration) -> Result<(Found, Vec<u8>), Unread> {
        let want = Want { name: new_id(), place: place.into(), what };
        let ask = async {
            loop {
                let conn = self.reach(peer).await;
                match ask(&conn, &want).await {
                    Ok((f, all)) => return Ok((f.fine()?, all)),
                    Err(e) if conn.close_reason().is_none() => return Err(Unread::No(Why::Other, format!("{e:#}"))),
                    Err(e) => tracing::debug!("asking again: {e:#}"),
                }
            }
        };
        self.patiently(peer, patience, ask).await
    }

    /// The same as `ask_there`, for what is in folders.
    async fn list_there(&self, peer: &str, place: &str, what: What, patience: Duration) -> Result<(Found, Vec<Entry>), Unread> {
        let (f, all) = self.ask_there(peer, place, what, patience).await?;
        let all = if f.same { vec![] } else { unpack(&all).map_err(|e| Unread::No(Why::Other, format!("{e:#}")))? };
        Ok((f, all))
    }

    /// Waits for an answer for as long as that device is there. Over a slow link all takes its
    /// time, so only silence counts: `patience` is how long the first sign of life may take. A
    /// device that has been away for longer than that already is not waited for once more, or a
    /// program that reads a hundred files there would wait a hundred times.
    pub(crate) async fn patiently<T>(&self, peer: &str, patience: Duration, answer: impl Future<Output = Result<T, Unread>>) -> Result<T, Unread> {
        self.patiently_for(peer, patience, LONG, answer).await
    }

    /// The same, but it may take so `long`.
    pub(crate) async fn patiently_for<T>(
        &self,
        peer: &str,
        patience: Duration,
        long: Duration,
        answer: impl Future<Output = Result<T, Unread>>,
    ) -> Result<T, Unread> {
        let sign = || self.connection(peer).map(|c| (c.stable_id(), c.stats().udp_rx.datagrams));
        let begun = Instant::now();
        let (mut last, mut since, mut quiet) = (sign(), self.away_since(peer).unwrap_or(begun), patience);
        tokio::pin!(answer);
        loop {
            if let Ok(r) = timeout(SOON, &mut answer).await {
                return r;
            }
            let now = sign();
            if now.is_some() && now != last {
                (last, since, quiet) = (now, Instant::now(), patience.max(QUIET));
            }
            if since.elapsed() > quiet || begun.elapsed() > long {
                return Err(Unread::Away);
            }
        }
    }
}

async fn ask(conn: &quinn::Connection, want: &Want) -> Result<(Found, Vec<u8>)> {
    let most = if let What::Small { .. } = want.what { SMALL_BYTES } else { LIST };
    let (f, mut recv) = begin(conn, want).await?;
    Ok((f, recv.read_to_end(most).await?))
}

async fn begin(conn: &quinn::Connection, want: &Want) -> Result<(Found, quinn::RecvStream)> {
    let (mut send, mut recv) = conn.open_bi().await?;
    write_frame(&mut send, want).await?;
    send.finish()?;
    Ok((read_frame(&mut recv).await?, recv))
}

impl Node {
    /// The other devices may look through this folder from now on, and also change what is in it if
    /// it says so. They are told.
    pub fn share(&self, root: PathBuf, keeper: Arc<dyn Keeper>, changes: bool) {
        let done = self.inner().done.clone();
        self.now_shares(Some(Shared { root, keeper, changes, done }));
    }

    fn now_shares(&self, what: Option<Shared>) {
        let now = shares(what.as_ref());
        if shares(std::mem::replace(&mut *self.inner().shared.lock(), what).as_ref()) != now {
            self.broadcast(now);
        }
    }

    /// What is in the folder at `place` of that device, or None if it is still what had this
    /// `mark`. The device has so much time to give a sign of life, and may be away until then.
    pub async fn look_there(&self, peer: &str, place: &str, mark: u64, patience: Duration) -> Result<Option<Seen>, Unread> {
        let (f, entries) = self.inner().list_there(peer, place, What::Folder { mark }, patience).await?;
        Ok((!f.same).then_some(Seen { entries, mark: f.mark }))
    }

    /// A small picture of what is in the file at `place` of that device, as a JPEG that is at most
    /// `side` wide and high. It is empty if there is none.
    pub async fn small_there(&self, peer: &str, place: &str, side: u32, patience: Duration) -> Result<Vec<u8>, Unread> {
        Ok(self.inner().ask_there(peer, place, What::Small { side }, patience).await?.1)
    }

    /// Whether that device is there now.
    pub fn reaches(&self, peer: &str) -> bool {
        self.inner().is_active(peer)
    }

    /// The file at `place` of that device. Nothing is asked for before somebody reads.
    pub fn open_there(&self, peer: &str, place: &str) -> FarFile {
        let node = self.inner().clone();
        FarFile(Arc::new(Reading { node, peer: peer.into(), place: place.into(), runs: Mutex::default(), came: Notify::new() }))
    }
}

/// The same for apps that wait. The other device has `patience` milliseconds to give a sign of life.
#[cfg_attr(feature = "ffi", uniffi::export)]
impl Node {
    /// The same as `share`.
    pub fn share_folder(&self, root: String, keeper: Arc<dyn Keeper>, changes: bool) {
        self.share(root.into(), keeper, changes);
    }

    /// The other devices may look through nothing here from now on.
    pub fn share_nothing(&self) {
        self.now_shares(None);
    }

    /// What is at `place` of that device, or what is called `find` below it.
    pub fn look_now(&self, peer: String, place: String, find: String, patience: u32) -> Result<Look, WunooError> {
        let what = if find.trim().is_empty() { What::Folder { mark: 0 } } else { What::Find { words: find } };
        let (f, entries) = now(self.inner(), self.inner().list_there(&peer, &place, what, ms(patience)))?;
        Ok(Look { entries, more: f.more })
    }

    /// See [`Node::small_there`].
    pub fn small_now(&self, peer: String, place: String, side: u32, patience: u32) -> Result<Vec<u8>, WunooError> {
        now(self.inner(), self.small_there(&peer, &place, side, ms(patience)))
    }

    pub fn open_now(&self, peer: String, place: String) -> Arc<FarFile> {
        Arc::new(self.open_there(&peer, &place))
    }
}

pub(crate) fn ms(patience: u32) -> Duration {
    Duration::from_millis(patience.into())
}

pub(crate) fn now<T>(node: &Inner, answer: impl Future<Output = Result<T, Unread>>) -> Result<T, WunooError> {
    node.runtime.block_on(answer).map_err(|e| WunooError::Failed(e.into()))
}

/// A file of another device, to read any part of it. What is still on its way is not wanted any
/// more once nobody has this.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct FarFile(Arc<Reading>);

struct Reading {
    node: Arc<Inner>,
    peer: DeviceId,
    place: String,
    runs: Mutex<Runs>,
    /// Some of it is here, or will not come.
    came: Notify,
}

#[derive(Default)]
struct Runs {
    all: Vec<Run>,
    ids: u64,
    /// Where those begin that somebody waits for, each with a number of its own. What they wait for
    /// stays: whoever lost it would ask again, and take it from the next one.
    waited: Vec<(u64, u64)>,
    /// As the other device said last.
    size: Option<u64>,
}

/// Somebody reads on from there.
struct Run {
    /// One after the other, without anything missing in between.
    parts: VecDeque<Part>,
    /// Up to there it was asked for.
    end: u64,
    /// Up to there it was read.
    read: u64,
    /// So much more than that is asked for.
    ahead: u64,
    used: Instant,
}

struct Part {
    id: u64,
    /// Where these bytes begin, and so many they are by now.
    from: u64,
    here: VecDeque<Bytes>,
    much: u64,
    /// Where the next part begins.
    end: u64,
    over: Option<Result<(), Unread>>,
    task: AbortHandle,
}

impl Drop for Part {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// As long as this is there, somebody waits.
struct Waits<'a>(&'a Reading, u64);

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        self.0.runs.lock().waited.retain(|w| w.0 != self.1);
    }
}

impl Run {
    fn from(&self) -> u64 {
        self.parts.front().map_or(self.end, |p| p.from)
    }

    fn has(&self, at: u64) -> bool {
        (self.from()..=self.end).contains(&at)
    }

    /// These bytes, if they are here. Fewer only at the end of the file.
    fn copy(&mut self, from: u64, end: u64) -> Option<Result<Vec<u8>, Unread>> {
        let mut out = Vec::with_capacity((end - from) as usize);
        for i in 0..self.parts.len() {
            let p = &self.parts[i];
            let at = from + out.len() as u64;
            if at >= p.end {
                continue;
            }
            let mut skip = (at - p.from) as usize;
            for b in &p.here {
                let left = (end - from) as usize - out.len();
                if left == 0 {
                    return Some(Ok(out));
                }
                let whole = b.len();
                let b = &b[skip.min(b.len())..];
                skip = skip.saturating_sub(whole);
                out.extend_from_slice(&b[..b.len().min(left)]);
            }
            if out.len() as u64 == end - from {
                return Some(Ok(out));
            }
            if p.from + p.much < p.end {
                match &p.over {
                    None => return None,
                    // That was the end of the file.
                    Some(Ok(())) => return Some(Ok(out)),
                    Some(Err(e)) => {
                        // Whoever tries again asks for it anew, from where it ended.
                        let e = e.clone();
                        self.parts.truncate(i + 1);
                        let p = &mut self.parts[i];
                        (p.end, p.over) = (p.from + p.much, Some(Ok(())));
                        self.end = p.end;
                        return Some(Err(e));
                    }
                }
            }
        }
        None
    }

    /// Nobody asks for what was before this any more.
    fn forget(&mut self, before: u64) {
        while let Some(p) = self.parts.front_mut() {
            while p.here.front().is_some_and(|b| p.from + b.len() as u64 <= before) {
                let n = p.here.pop_front().map_or(0, |b| b.len() as u64);
                p.from += n;
                p.much -= n;
            }
            if p.from < p.end {
                return;
            }
            self.parts.pop_front();
        }
    }
}

impl Reading {
    fn waits(&self, from: u64) -> Waits<'_> {
        let mut s = self.runs.lock();
        s.ids += 1;
        let id = s.ids;
        s.waited.push((id, from));
        Waits(self, id)
    }

    /// These bytes if they are here, and asks for them if nobody has yet.
    fn take(self: &Arc<Self>, from: u64, much: usize) -> Option<Result<Vec<u8>, Unread>> {
        let mut s = self.runs.lock();
        let Runs { all, ids, waited, size } = &mut *s;
        let most = size.unwrap_or(u64::MAX);
        let end = from.saturating_add(much as u64).min(most);
        if from >= end {
            return Some(Ok(vec![]));
        }
        // What ends there would have to ask for what another has already.
        let here = all.iter().position(|r| r.has(from) && from < r.end).or_else(|| all.iter().position(|r| r.has(from)));
        let i = here.unwrap_or_else(|| {
            let idle = |all: &[Run]| (0..all.len()).filter(|i| !waited.iter().any(|w| all[*i].has(w.1))).min_by_key(|i| all[*i].used);
            while all.len() >= RUNS
                && let Some(oldest) = idle(all)
            {
                all.swap_remove(oldest);
            }
            all.push(Run { parts: VecDeque::new(), end: from, read: 0, ahead: 0, used: Instant::now() });
            all.len() - 1
        });
        let r = &mut all[i];
        r.used = Instant::now();
        if end > r.read {
            // It goes on, so it will go on for a while.
            if r.read > 0 {
                r.ahead = (r.ahead * 2).max(2 * much as u64).min(AHEAD);
            }
            r.read = end;
        }
        let wanted = end.saturating_add(r.ahead).min(most);
        if r.end < end || (r.end < wanted && r.end - end < r.ahead / 2) {
            let after = r.parts.iter().filter(|p| p.over.is_none()).count().min(100) as u8;
            *ids += 1;
            let (id, from) = (*ids, r.end);
            let task = self.node.runtime.spawn(self.clone().bring(id, from, wanted, after)).abort_handle();
            r.parts.push_back(Part { id, from, here: VecDeque::new(), much: 0, end: wanted, over: None, task });
            r.end = wanted;
        }
        let got = r.copy(from, end)?;
        let first = waited.iter().map(|w| w.1).filter(|w| r.has(*w)).min().unwrap_or(from);
        r.forget(first.min(from.saturating_sub(BEHIND)));
        Some(got)
    }

    /// Brings a part of it here, over as many connections as that takes.
    async fn bring(self: Arc<Self>, id: u64, mut from: u64, end: u64, after: u8) {
        let mut broken = 0;
        let over = loop {
            let Ok(conn) = timeout(GIVES_UP, self.node.reach(&self.peer)).await else { break Err(Unread::Away) };
            match self.bring_some(&conn, id, &mut from, end, after).await {
                Ok(r) => break r,
                Err(e) => tracing::debug!("a part of a file did not come: {e:#}"),
            }
            // The connection is still there, so it is not because of that.
            if conn.close_reason().is_none() {
                broken += 1;
                if broken == 3 {
                    break Err(Unread::No(Why::Other, "it cannot be read".into()));
                }
            }
        };
        if let Some(p) = part(&mut self.runs.lock().all, id) {
            p.over = Some(over);
        }
        self.came.notify_waiters();
    }

    async fn bring_some(&self, conn: &quinn::Connection, id: u64, from: &mut u64, end: u64, after: u8) -> Result<Result<(), Unread>> {
        let what = What::Part { from: *from, much: end - *from, after };
        let (f, mut recv) = begin(conn, &Want { name: String::new(), place: self.place.clone(), what }).await?;
        let f = match f.fine() {
            Ok(f) => f,
            Err(e) => return Ok(Err(e)),
        };
        self.runs.lock().size = Some(f.size);
        let mut some: [Bytes; 32] = Default::default();
        while let Some(n) = recv.read_chunks(&mut some).await? {
            let mut s = self.runs.lock();
            // Nobody wants it any more.
            let Some(p) = part(&mut s.all, id) else { return Ok(Ok(())) };
            for b in &mut some[..n] {
                let b = std::mem::take(b);
                p.much += b.len() as u64;
                *from += b.len() as u64;
                p.here.push_back(b);
            }
            drop(s);
            self.came.notify_waiters();
        }
        if *from < end.min(f.size) {
            // It has become shorter.
            self.runs.lock().size = Some(*from);
        }
        Ok(Ok(()))
    }
}

fn part(all: &mut [Run], id: u64) -> Option<&mut Part> {
    all.iter_mut().flat_map(|r| &mut r.parts).find(|p| p.id == id)
}

impl FarFile {
    /// So many bytes from there on, or fewer if the file ends before. Waits for the device if it
    /// is away.
    pub async fn read(&self, from: u64, much: usize) -> Result<Vec<u8>, Unread> {
        let _waits = self.0.waits(from);
        loop {
            let came = self.0.came.notified();
            tokio::pin!(came);
            // From now on nothing is missed.
            came.as_mut().enable();
            if let Some(r) = self.0.take(from, much) {
                return r;
            }
            came.await;
        }
    }

    /// The same, but gives up on a device that gives no sign of life for so long.
    pub async fn read_within(&self, from: u64, much: usize, patience: Duration) -> Result<Vec<u8>, Unread> {
        self.0.node.patiently(&self.0.peer, patience, self.read(from, much)).await
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl FarFile {
    /// The same for apps that wait. The device has `patience` milliseconds to give a sign of life.
    pub fn read_now(&self, from: u64, much: u32, patience: u32) -> Result<Vec<u8>, WunooError> {
        now(&self.0.node, self.read_within(from, much as usize, ms(patience)))
    }
}

impl Drop for FarFile {
    fn drop(&mut self) {
        self.0.runs.lock().all.clear();
    }
}
