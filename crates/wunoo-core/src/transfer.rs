//! Resumable file transfer.
//!
//! The sender offers a list of files; the receiver answers with how much of each it
//! already has; the sender streams the rest, one QUIC stream per file, followed by
//! the BLAKE3 hash of the whole file. When a connection drops, the offer is
//! repeated with the same id on the next one and continues where it stopped. Both
//! sides keep notes on disk, so this also works after a restart of either.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}},
    time::{Duration, Instant, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use bytes::Bytes;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    flow::Calm,
    handoff::new_id,
    identity::write_private_soon,
    node::{Event, FileSource, Inner},
    proto::*,
};

const CHUNK: usize = 256 * 1024;
/// The next file starts when no more than this is left to arrive of those before it.
const UNCONFIRMED: u64 = 1 << 20;
const MAX_FILES: usize = 10_000;
const PARTIALS: &str = ".wunoo-partial";
/// In the data folder: transfers still to be sent, and what arrived of the others.
const QUEUE: &str = "sending.json";
const NOTES: &str = "arriving";
const PARTIAL_LIFETIME: Duration = Duration::from_secs(3 * 24 * 3600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum Direction {
    Outgoing,
    Incoming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum TransferState {
    /// The device is offline; starts when it is back.
    Waiting,
    Active,
    /// Interrupted; resumes on reconnection.
    Paused,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct TransferUpdate {
    pub id: String,
    pub peer: String,
    pub direction: Direction,
    pub state: TransferState,
    /// File or folder name, for display.
    pub title: String,
    pub file_count: u32,
    pub total_bytes: u64,
    pub done_bytes: u64,
    pub bytes_per_second: u64,
    /// Where received files ended up. Only when `Done`.
    pub saved: Vec<String>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct StreamHeader {
    id: String,
    index: u32,
    offset: u64,
    /// The one that was offered.
    #[serde(default)]
    version: u64,
}

struct Progress {
    done: AtomicU64,
    last: Mutex<(Instant, u64, f64)>,
}

impl Progress {
    fn new() -> Self {
        Self { done: AtomicU64::new(0), last: Mutex::new((Instant::now(), 0, 0.0)) }
    }

    fn restart(&self, done: u64) {
        self.done.store(done, Relaxed);
        *self.last.lock() = (Instant::now(), done, 0.0);
    }

    /// Adds bytes; true when it is time to tell the UI.
    fn add(&self, n: u64) -> bool {
        let done = self.done.fetch_add(n, Relaxed) + n;
        let Some(mut l) = self.last.try_lock() else { return false };
        let dt = l.0.elapsed().as_secs_f64();
        if dt < 0.1 {
            return false;
        }
        let now = done.saturating_sub(l.1) as f64 / dt;
        let rate = if l.2 == 0.0 { now } else { l.2 * 0.8 + now * 0.2 };
        *l = (Instant::now(), done, rate);
        true
    }

    fn rate(&self) -> u64 {
        self.last.lock().2 as u64
    }
}

enum Source {
    Path(PathBuf),
    /// Cannot be opened again, so it does not outlive a restart.
    Open(File),
}

/// The time a file was last changed says which version it is.
fn version(p: &Path) -> u64 {
    let t = fs::metadata(p).and_then(|m| m.modified()).ok();
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_micros() as u64)
}

/// An outgoing transfer on disk.
#[derive(Serialize, Deserialize)]
struct Queued {
    peer: String,
    files: Vec<FileMeta>,
    sources: Vec<PathBuf>,
}

/// What happened to an incoming transfer, one per line.
#[derive(Serialize, Deserialize)]
enum Step {
    /// A folder of the offer, and its name here.
    Root(String, String),
    File(usize, PathBuf),
    All,
}

#[derive(Default)]
struct Recalled {
    roots: HashMap<String, String>,
    files: BTreeMap<usize, PathBuf>,
    all: bool,
}

struct Outgoing {
    peer: String,
    sources: Arc<Vec<Source>>,
    meta: Vec<FileMeta>,
    cancel: CancellationToken,
    progress: Arc<Progress>,
    state: TransferState,
    /// Distinguishes the current sending task from one that is winding down.
    run: u64,
}

struct IncomingFile {
    meta: FileMeta,
    /// Of the latest offer.
    version: AtomicU64,
    /// Held while a stream writes to the partial file.
    lock: Arc<tokio::sync::Mutex<()>>,
    done: AtomicBool,
}

struct Incoming {
    peer: String,
    files: Vec<IncomingFile>,
    cancel: CancellationToken,
    progress: Progress,
    state: Mutex<TransferState>,
    /// Top-level folder in the offer -> name it got here.
    roots: Mutex<HashMap<String, String>>,
    saved: Mutex<Vec<PathBuf>>,
}

#[derive(Default)]
pub(crate) struct Transfers {
    out: HashMap<String, Outgoing>,
    inc: HashMap<String, Arc<Incoming>>,
    /// Held while the queue is written, so that an older one never overwrites a newer.
    saving: Arc<Mutex<()>>,
}

fn title(files: &[FileMeta]) -> String {
    let first = files.first().map(|f| f.name.as_str()).unwrap_or_default();
    let root = first.split('/').next().unwrap_or(first);
    let one_root = files.iter().all(|f| f.name.split('/').next() == Some(root));
    if one_root || files.len() == 1 {
        root.to_string()
    } else {
        format!("{} and {} more", root, files.len() - 1)
    }
}

impl Outgoing {
    fn new(peer: String, sources: Vec<Source>, meta: Vec<FileMeta>) -> Self {
        Self {
            peer,
            sources: Arc::new(sources),
            meta,
            cancel: CancellationToken::new(),
            progress: Arc::new(Progress::new()),
            state: TransferState::Waiting,
            run: 0,
        }
    }

    fn update(&self, id: &str, error: Option<String>) -> Event {
        Event::Transfer {
            update: TransferUpdate {
                id: id.into(),
                peer: self.peer.clone(),
                direction: Direction::Outgoing,
                state: self.state,
                title: title(&self.meta),
                file_count: self.meta.len() as u32,
                total_bytes: self.meta.iter().map(|f| f.size).sum(),
                done_bytes: self.progress.done.load(Relaxed),
                bytes_per_second: self.progress.rate(),
                saved: vec![],
                error,
            },
        }
    }
}

impl Incoming {
    fn update(&self, id: &str, error: Option<String>) -> Event {
        let state = *self.state.lock();
        let meta: Vec<_> = self.files.iter().map(|f| f.meta.clone()).collect();
        let saved = match state {
            TransferState::Done => {
                self.saved.lock().iter().map(|p| p.display().to_string()).collect()
            }
            _ => vec![],
        };
        Event::Transfer {
            update: TransferUpdate {
                id: id.into(),
                peer: self.peer.clone(),
                direction: Direction::Incoming,
                state,
                title: title(&meta),
                file_count: meta.len() as u32,
                total_bytes: meta.iter().map(|f| f.size).sum(),
                done_bytes: self.progress.done.load(Relaxed),
                bytes_per_second: self.progress.rate(),
                saved,
                error,
            },
        }
    }
}

/// Expands paths (folders recursively) into sources with relative names.
pub fn sources_from_paths(paths: &[PathBuf]) -> Result<Vec<FileSource>> {
    fn walk(p: &Path, name: String, out: &mut Vec<FileSource>) -> Result<()> {
        let m = fs::metadata(p).with_context(|| format!("cannot read {}", p.display()))?;
        if m.is_dir() {
            let mut entries: Vec<_> = fs::read_dir(p)?.collect::<std::io::Result<_>>()?;
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                // Following links could loop, or leak files from outside the folder.
                if e.file_type()?.is_symlink() {
                    continue;
                }
                walk(&e.path(), format!("{name}/{}", e.file_name().to_string_lossy()), out)?;
            }
        } else if m.is_file() {
            if out.len() >= MAX_FILES {
                bail!("more than {MAX_FILES} files; compress the folder first");
            }
            out.push(FileSource {
                name,
                size: m.len(),
                path: Some(p.display().to_string()),
                fd: None,
            });
        }
        Ok(())
    }
    let mut out = vec![];
    for p in paths {
        let p = fs::canonicalize(p).with_context(|| format!("cannot find {}", p.display()))?;
        let name = p.file_name().context("cannot send a whole disk")?.to_string_lossy().into_owned();
        walk(&p, name, &mut out)?;
    }
    if out.is_empty() {
        bail!("there are no files to send");
    }
    Ok(out)
}

/// Makes a relative path from a peer safe to create under the download folder on
/// any filesystem.
fn safe_path(name: &str) -> Vec<String> {
    let parts: Vec<String> = name
        .split(['/', '\\'])
        .map(|part| {
            let s: String = part
                .chars()
                .filter(|c| !c.is_control())
                .map(|c| if "<>:\"|?*".contains(c) { '_' } else { c })
                .collect();
            let mut s = s.trim().trim_end_matches('.').to_string();
            // Filesystems limit names to 255 bytes; leave room for " (n)".
            if s.len() > 200 {
                let ext = Path::new(&s).extension().and_then(|e| e.to_str()).unwrap_or("");
                let ext = if ext.len() <= 16 { format!(".{ext}") } else { String::new() };
                let mut end = 200 - ext.len();
                while !s.is_char_boundary(end) {
                    end -= 1;
                }
                s = format!("{}{ext}", &s[..end]);
            }
            s
        })
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() { vec!["file".into()] } else { parts }
}

fn numbered(name: &str, n: u32) -> String {
    if n == 0 {
        return name.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
        _ => format!("{name} ({n})"),
    }
}

/// Creates an empty file under a name nobody else has, so that the rename that
/// follows cannot overwrite anything.
fn reserve_file(dir: &Path, name: &str) -> Result<PathBuf> {
    for n in 0..10_000 {
        let p = dir.join(numbered(name, n));
        match OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("cannot save to {}", dir.display())),
        }
    }
    bail!("too many files named {name}")
}

fn reserve_dir(dir: &Path, name: &str) -> Result<String> {
    for n in 0..10_000 {
        let candidate = if n == 0 { name.to_string() } else { format!("{name} ({n})") };
        match fs::create_dir(dir.join(&candidate)) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("cannot save to {}", dir.display())),
        }
    }
    bail!("too many folders named {name}")
}

fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let s = rustix::fs::statvfs(dir).ok()?;
        Some(s.f_bavail * s.f_frsize)
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

fn valid_transfer_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Inner {
    fn downloads(&self) -> PathBuf {
        self.download_dir.lock().clone()
    }

    fn part_path(&self, peer: &str, id: &str, index: usize, version: u64) -> PathBuf {
        // Including the peer keeps devices out of each other's partial files.
        self.downloads().join(PARTIALS).join(format!("{}-{id}-{index}-{version:x}.part", &peer[..16]))
    }

    pub(crate) fn clean_stale_partials(&self) {
        for e in fs::read_dir(self.downloads().join(PARTIALS)).into_iter().flatten().flatten() {
            let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a > PARTIAL_LIFETIME) {
                let _ = fs::remove_file(e.path());
            }
        }
        // Fails, as it should, unless the folder is empty.
        let _ = fs::remove_dir(self.downloads().join(PARTIALS));
        for e in fs::read_dir(self.data_dir().join(NOTES)).into_iter().flatten().flatten() {
            let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a > PARTIAL_LIFETIME) {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    // Notes on disk

    fn data_dir(&self) -> PathBuf {
        PathBuf::from(&self.cfg.data_dir)
    }

    fn notes_path(&self, peer: &str, id: &str) -> PathBuf {
        self.data_dir().join(NOTES).join(format!("{}-{id}", &peer[..16]))
    }

    fn note(&self, peer: &str, id: &str, step: &Step) {
        let p = self.notes_path(peer, id);
        let write = || -> Result<()> {
            fs::create_dir_all(p.parent().unwrap())?;
            let mut f = OpenOptions::new().create(true).append(true).open(&p)?;
            f.write_all(format!("{}\n", serde_json::to_string(step)?).as_bytes())?;
            Ok(())
        };
        if let Err(e) = write() {
            tracing::warn!("cannot remember what arrived: {e:#}");
        }
    }

    fn recall(&self, peer: &str, id: &str) -> Recalled {
        let mut r = Recalled::default();
        let text = fs::read_to_string(self.notes_path(peer, id)).unwrap_or_default();
        for step in text.lines().filter_map(|l| serde_json::from_str(l).ok()) {
            match step {
                Step::Root(from, to) => drop(r.roots.insert(from, to)),
                Step::File(i, p) => drop(r.files.insert(i, p)),
                Step::All => r.all = true,
            }
        }
        r
    }

    /// Writes down what is still to be sent.
    fn save_queue(&self) {
        let saving = self.transfers.lock().saving.clone();
        let _one = saving.lock();
        let queue: BTreeMap<String, Queued> = {
            let t = self.transfers.lock();
            let keep = |o: &Outgoing| {
                let path = |s: &Source| match s {
                    Source::Path(p) => Some(p.clone()),
                    Source::Open(_) => None,
                };
                let sources = o.sources.iter().map(path).collect::<Option<_>>()?;
                Some(Queued { peer: o.peer.clone(), files: o.meta.clone(), sources })
            };
            t.out.iter().filter_map(|(id, o)| Some((id.clone(), keep(o)?))).collect()
        };
        let path = self.data_dir().join(QUEUE);
        let r = if queue.is_empty() {
            let _ = fs::remove_file(path);
            Ok(())
        } else {
            serde_json::to_vec(&queue).map_err(Into::into).and_then(|b| write_private_soon(&path, &b))
        };
        if let Err(e) = r {
            tracing::warn!("cannot remember what is being sent: {e:#}");
        }
    }

    /// Picks up what was still to be sent when the program ended.
    pub(crate) fn load_queue(&self) {
        let Ok(b) = fs::read(self.data_dir().join(QUEUE)) else { return };
        let queue: BTreeMap<String, Queued> = serde_json::from_slice(&b).unwrap_or_else(|e| {
            tracing::warn!("the list of files to send is unreadable: {e}");
            BTreeMap::new()
        });
        for (id, q) in queue {
            let known = self.is_paired(&q.peer);
            if !known || !valid_transfer_id(&id) || q.files.len() != q.sources.len() {
                continue;
            }
            let sources = q.sources.into_iter().map(Source::Path).collect();
            let out = Outgoing::new(q.peer, sources, q.files);
            let e = out.update(&id, None);
            self.transfers.lock().out.insert(id, out);
            self.emit(e);
        }
    }

    // Sending

    pub(crate) fn send_files(&self, peer: String, files: Vec<FileSource>) -> Result<String> {
        // Take ownership of descriptors first so that errors do not leak them.
        let mut sources = vec![];
        let mut meta = vec![];
        for f in files {
            let version = f.path.as_ref().map_or(0, |p| version(Path::new(p)));
            meta.push(FileMeta { name: f.name, size: f.size, version });
            sources.push(match (f.fd, f.path) {
                #[cfg(unix)]
                (Some(fd), _) => {
                    use std::os::fd::{FromRawFd, OwnedFd};
                    if fd < 0 {
                        bail!("invalid file");
                    }
                    // SAFETY: the caller transfers ownership of an open descriptor.
                    Source::Open(File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
                }
                (_, Some(p)) => Source::Path(p.into()),
                _ => bail!("file without content"),
            });
        }
        if meta.is_empty() {
            bail!("there are no files to send");
        }
        if meta.len() > MAX_FILES {
            bail!("more than {MAX_FILES} files; compress the folder first");
        }
        let id = new_id();
        let offer = Msg::TransferOffer { id: id.clone(), files: meta.clone() };
        if encode(&offer)?.len() > MAX_FRAME {
            bail!("too many files at once; compress the folder first");
        }
        let out = Outgoing::new(peer.clone(), sources, meta);
        let e = out.update(&id, None);
        // Registered before offering: the answer can be faster than we are.
        self.transfers.lock().out.insert(id.clone(), out);
        self.emit(e);
        self.send(&peer, offer);
        self.save_queue();
        Ok(id)
    }

    pub(crate) fn on_accept(self: &Arc<Self>, peer: &str, id: &str, have: Vec<FileProgress>) {
        let Some(conn) = self.connection(peer) else { return };
        let (event, sources, meta, cancel, progress, run) = {
            let mut t = self.transfers.lock();
            let Some(o) = t.out.get_mut(id).filter(|o| o.peer == peer) else { return };
            if have.len() != o.meta.len() {
                return;
            }
            // Replaces a task from a previous connection, if any.
            o.cancel.cancel();
            o.cancel = CancellationToken::new();
            o.run += 1;
            o.state = TransferState::Active;
            let done = o.meta.iter().zip(&have).map(|(m, h)| if h.done { m.size } else { h.offset.min(m.size) });
            o.progress.restart(done.sum());
            (
                o.update(id, None),
                o.sources.clone(),
                o.meta.clone(),
                o.cancel.clone(),
                o.progress.clone(),
                o.run,
            )
        };
        self.emit(event);
        let (me, id) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            let work = async {
                let _calm = Calm::on(&conn);
                let mut on_its_way = VecDeque::new();
                for (i, (m, h)) in meta.iter().zip(&have).enumerate() {
                    if h.done {
                        continue;
                    }
                    while on_its_way.iter().map(|(n, _)| n).sum::<u64>() > UNCONFIRMED {
                        let (_, s): (u64, quinn::SendStream) = on_its_way.pop_front().unwrap();
                        if let Some(code) = s.stopped().await? {
                            return Err(quinn::WriteError::Stopped(code).into());
                        }
                    }
                    let s = me
                        .stream_file(&conn, &id, i, &sources, m, h.offset.min(m.size), &progress, run)
                        .await
                        .with_context(|| m.name.clone())?;
                    on_its_way.push_back((m.size, s));
                }
                for (_, s) in on_its_way {
                    let _ = s.stopped().await;
                }
                anyhow::Ok(())
            };
            let r = tokio::select! {
                r = work => r,
                _ = cancel.cancelled() => return,
            };
            // Success is declared by the receiver, once everything is verified.
            let Err(e) = r else { return };
            if e.chain().any(|e| matches!(e.downcast_ref(), Some(quinn::WriteError::Stopped(_)))) {
                // The receiver gave up or cancelled, and its message says which.
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            if conn.close_reason().is_some() {
                return; // `pause_transfers` takes it from here.
            }
            tracing::warn!("sending failed: {e:#}");
            me.fail_outgoing(&id, run, format!("{e:#}"));
        });
    }

    #[allow(clippy::too_many_arguments)]
    async fn stream_file(
        &self,
        conn: &quinn::Connection,
        id: &str,
        index: usize,
        sources: &Arc<Vec<Source>>,
        meta: &FileMeta,
        mut offset: u64,
        progress: &Progress,
        run: u64,
    ) -> Result<quinn::SendStream> {
        let mut s = conn.open_uni().await?;
        // Messages and calls must not queue behind a large file, and files go in order:
        // sharing the link would leave all of them unfinished until the end.
        let _ = s.set_priority(-1 - index as i32);
        // Changed since the offer? Then from the start; should this one break off, the next
        // offer announces the new version.
        if let Source::Path(p) = &sources[index]
            && version(p) != meta.version
        {
            progress.done.fetch_sub(offset, Relaxed);
            offset = 0;
        }
        let h = StreamHeader { id: id.into(), index: index as u32, offset, version: meta.version };
        write_frame(&mut s, &h).await?;

        // Disk and hashing on a blocking thread, network here.
        let (tx, mut rx) = mpsc::channel::<Bytes>(8);
        let (sources, size) = (sources.clone(), meta.size);
        let reader = tokio::task::spawn_blocking(move || -> Result<blake3::Hash> {
            let opened;
            let mut f: &File = match &sources[index] {
                Source::Path(p) => {
                    opened = File::open(p).context("it is no longer there")?;
                    if opened.metadata()?.len() != size {
                        bail!("it changed since; send it again");
                    }
                    &opened
                }
                Source::Open(f) => f,
            };
            f.seek(SeekFrom::Start(0))?;
            let mut hasher = blake3::Hasher::new();
            let mut at = 0u64;
            while at < size {
                let mut buf = vec![0u8; CHUNK.min((size - at) as usize)];
                let n = f.read(&mut buf)?;
                if n == 0 {
                    bail!("the file changed while it was being sent");
                }
                buf.truncate(n);
                hasher.update(&buf);
                let skip = offset.saturating_sub(at).min(n as u64) as usize;
                at += n as u64;
                if skip < n && tx.blocking_send(Bytes::from(buf).slice(skip..)).is_err() {
                    bail!("stopped");
                }
            }
            Ok(hasher.finalize())
        });
        while let Some(b) = rx.recv().await {
            let n = b.len() as u64;
            s.write_chunk(b).await?;
            if progress.add(n) {
                self.emit_outgoing(id, run);
            }
        }
        let hash = reader.await??;
        s.write_all(hash.as_bytes()).await?;
        s.finish()?;
        let st = conn.stats();
        tracing::debug!(
            rtt = ?st.path.rtt, cwnd = st.path.cwnd, mtu = st.path.current_mtu,
            lost = st.path.lost_packets, sent = st.path.sent_packets, "file sent"
        );
        Ok(s)
    }

    fn emit_outgoing(&self, id: &str, run: u64) {
        let e = {
            let t = self.transfers.lock();
            t.out.get(id).filter(|o| o.run == run && o.state == TransferState::Active).map(|o| o.update(id, None))
        };
        if let Some(e) = e {
            self.emit(e);
        }
    }

    fn fail_outgoing(&self, id: &str, run: u64, error: String) {
        let o = {
            let mut t = self.transfers.lock();
            if t.out.get(id).is_none_or(|o| o.run != run) {
                return;
            }
            t.out.remove(id).unwrap()
        };
        self.send(&o.peer, Msg::TransferCancel { id: id.into(), reason: error.clone() });
        self.finish_outgoing(id, o, TransferState::Failed, Some(error));
    }

    fn finish_outgoing(&self, id: &str, mut o: Outgoing, state: TransferState, error: Option<String>) {
        o.state = state;
        o.cancel.cancel();
        if state == TransferState::Done {
            o.progress.done.store(o.meta.iter().map(|f| f.size).sum(), Relaxed);
        }
        self.emit(o.update(id, error));
        self.save_queue();
    }

    pub(crate) fn on_done(&self, peer: &str, id: &str) {
        let o = {
            let mut t = self.transfers.lock();
            if t.out.get(id).is_none_or(|o| o.peer != peer) {
                return;
            }
            t.out.remove(id).unwrap()
        };
        self.finish_outgoing(id, o, TransferState::Done, None);
    }

    // Receiving

    pub(crate) fn on_offer(self: &Arc<Self>, peer: &str, id: String, files: Vec<FileMeta>) {
        if !valid_transfer_id(&id) || files.is_empty() || files.len() > MAX_FILES {
            return;
        }
        let known = {
            let t = self.transfers.lock();
            t.inc.get(&id).cloned()
        };
        let inc = match known {
            Some(i) if i.peer != peer || i.files.len() != files.len() => return,
            Some(i) => {
                for (n, (f, new)) in i.files.iter().zip(&files).enumerate() {
                    let old = f.version.swap(new.version, Relaxed);
                    if old != new.version {
                        let _ = fs::remove_file(self.part_path(peer, &id, n, old));
                    }
                }
                i
            }
            None => {
                let before = self.recall(peer, &id);
                if before.all {
                    // Everything arrived, but the news of it did not.
                    self.send(peer, Msg::TransferDone { id });
                    return;
                }
                let missing = files.iter().enumerate().filter(|(i, _)| !before.files.contains_key(i));
                if let Err(e) = self.check_room(missing.map(|(_, f)| f.size)) {
                    self.send(peer, Msg::TransferCancel { id, reason: format!("{e:#}") });
                    return;
                }
                let i = Arc::new(Incoming {
                    peer: peer.into(),
                    files: files
                        .into_iter()
                        .enumerate()
                        .map(|(i, meta)| IncomingFile {
                            version: meta.version.into(),
                            meta,
                            lock: Default::default(),
                            done: AtomicBool::new(before.files.contains_key(&i)),
                        })
                        .collect(),
                    cancel: CancellationToken::new(),
                    progress: Progress::new(),
                    state: Mutex::new(TransferState::Active),
                    roots: Mutex::new(before.roots),
                    saved: Mutex::new(before.files.into_values().collect()),
                });
                self.transfers.lock().inc.insert(id.clone(), i.clone());
                i
            }
        };
        let me = self.clone();
        tokio::spawn(async move {
            let mut have = Vec::with_capacity(inc.files.len());
            let mut total = 0;
            for (i, f) in inc.files.iter().enumerate() {
                // Waits for a stream of the previous connection to wind down.
                let _g = f.lock.lock().await;
                let done = f.done.load(Relaxed);
                let part = fs::metadata(me.part_path(&inc.peer, &id, i, f.version.load(Relaxed))).map(|m| m.len());
                let offset = if done { f.meta.size } else { part.unwrap_or(0).min(f.meta.size) };
                total += offset;
                have.push(FileProgress { offset, done });
            }
            *inc.state.lock() = TransferState::Active;
            inc.progress.restart(total);
            me.emit(inc.update(&id, None));
            me.send(&inc.peer, Msg::TransferAccept { id, files: have });
        });
    }

    fn check_room(&self, sizes: impl Iterator<Item = u64>) -> Result<()> {
        let dir = self.downloads();
        fs::create_dir_all(dir.join(PARTIALS)).context("cannot write to the download folder")?;
        let need = sizes.fold(0u64, |a, s| a.saturating_add(s));
        if free_space(&dir).is_some_and(|free| free < need.saturating_add(64 << 20)) {
            bail!("not enough free space on the other device");
        }
        Ok(())
    }

    pub(crate) async fn receive_file(self: Arc<Self>, peer: String, mut s: quinn::RecvStream) {
        let Ok(h) = read_frame::<StreamHeader>(&mut s).await else { return };
        let inc = {
            let t = self.transfers.lock();
            t.inc.get(&h.id).filter(|i| i.peer == peer).cloned()
        };
        let Some(inc) = inc else { return };
        let index = h.index as usize;
        if index >= inc.files.len() {
            return;
        }
        let r = tokio::select! {
            r = self.receive_into(&inc, &h, &mut s) => r,
            _ = inc.cancel.cancelled() => return,
        };
        match r {
            Ok(()) if inc.files.iter().all(|f| f.done.load(Relaxed)) => {
                if self.transfers.lock().inc.remove(&h.id).is_none() {
                    return;
                }
                *inc.state.lock() = TransferState::Done;
                let _ = fs::remove_file(self.notes_path(&peer, &h.id));
                self.note(&peer, &h.id, &Step::All);
                self.send(&peer, Msg::TransferDone { id: h.id.clone() });
                self.emit(inc.update(&h.id, None));
            }
            Ok(()) => {}
            Err(e) if e.downcast_ref::<Interrupted>().is_some() => {
                tracing::debug!("transfer interrupted: {e:#}");
            }
            Err(e) => {
                let reason = format!("{e:#}");
                tracing::warn!("receiving failed: {reason}");
                self.send(&peer, Msg::TransferCancel { id: h.id.clone(), reason: reason.clone() });
                self.end_incoming(&h.id, TransferState::Failed, Some(reason));
            }
        }
    }

    async fn receive_into(
        &self,
        inc: &Arc<Incoming>,
        h: &StreamHeader,
        s: &mut quinn::RecvStream,
    ) -> Result<()> {
        let index = h.index as usize;
        let file = &inc.files[index];
        let guard = Arc::new(file.lock.clone().lock_owned().await);
        if file.done.load(Relaxed) {
            return Ok(());
        }
        let (offset, size) = (h.offset, file.meta.size);
        if offset > size {
            bail!("the sender is confused about the file size");
        }
        if h.version != file.version.load(Relaxed) {
            return Err(Interrupted("a newer version is on its way".into()).into());
        }
        let part = self.part_path(&inc.peer, &h.id, index, h.version);

        let (tx, mut rx) = mpsc::channel::<Bytes>(16);
        // It goes on for a moment when the transfer is cancelled, so it holds the lock too.
        let (p, g) = (part.clone(), guard.clone());
        let writer = tokio::task::spawn_blocking(move || -> Result<blake3::Hash> {
            let _g = g;
            let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&p)?;
            if f.metadata()?.len() < offset {
                bail!("the partial file disappeared");
            }
            // What is there beyond the offset stays: an answer to an earlier offer may say
            // less than one to a later offer, and the content is the same.
            let mut hasher = blake3::Hasher::new();
            if offset > 0 {
                hasher.update_reader((&mut f).take(offset))?;
            }
            while let Some(b) = rx.blocking_recv() {
                hasher.update(&b);
                f.write_all(&b).map_err(|e| match e.kind() {
                    std::io::ErrorKind::StorageFull => anyhow!("not enough free space on the other device"),
                    _ => e.into(),
                })?;
            }
            Ok(hasher.finalize())
        });

        let mut left = size - offset;
        let mut broken = None;
        while left > 0 {
            match s.read_chunk(CHUNK.min(left as usize), true).await {
                Ok(Some(c)) => {
                    let n = c.bytes.len() as u64;
                    left -= n;
                    if tx.send(c.bytes).await.is_err() {
                        break; // The writer failed; its error is reported below.
                    }
                    if inc.progress.add(n) {
                        self.emit(inc.update(&h.id, None));
                    }
                }
                Ok(None) => {
                    broken = Some("stream ended early".to_string());
                    break;
                }
                Err(e) => {
                    broken = Some(e.to_string());
                    break;
                }
            }
        }
        drop(tx);
        // Always wait: whatever arrived must be on disk before the lock is released.
        let hash = writer.await??;
        if let Some(why) = broken {
            return Err(Interrupted(why).into());
        }
        let mut expected = [0u8; 32];
        s.read_exact(&mut expected).await.map_err(|e| Interrupted(e.to_string()))?;
        if hash != blake3::Hash::from_bytes(expected) {
            let _ = fs::remove_file(&part);
            bail!("{} arrived damaged", file.meta.name);
        }
        let saved = self.move_into_place(inc, &h.id, &file.meta.name, &part)?;
        self.note(&inc.peer, &h.id, &Step::File(index, saved.clone()));
        inc.saved.lock().push(saved);
        file.done.store(true, Relaxed);
        Ok(())
    }

    fn move_into_place(&self, inc: &Incoming, id: &str, name: &str, part: &Path) -> Result<PathBuf> {
        let mut parts = safe_path(name);
        let file_name = parts.pop().unwrap();
        let mut dir = self.downloads();
        if !parts.is_empty() {
            let root = parts.remove(0);
            let mut roots = inc.roots.lock();
            let mapped = match roots.get(&root) {
                Some(m) => m.clone(),
                None => {
                    let m = reserve_dir(&dir, &root)?;
                    self.note(&inc.peer, id, &Step::Root(root.clone(), m.clone()));
                    roots.insert(root, m.clone());
                    m
                }
            };
            dir.push(mapped);
            dir.extend(parts);
            fs::create_dir_all(&dir)?;
        }
        let target = reserve_file(&dir, &file_name)?;
        if fs::rename(part, &target).is_err() {
            fs::copy(part, &target).context("cannot save the file")?;
            let _ = fs::remove_file(part);
        }
        Ok(target)
    }

    fn end_incoming(&self, id: &str, state: TransferState, error: Option<String>) {
        let Some(inc) = self.transfers.lock().inc.remove(id) else { return };
        inc.cancel.cancel();
        *inc.state.lock() = state;
        let parts = inc.files.iter().enumerate();
        let parts = parts.map(|(i, f)| (f.lock.clone(), self.part_path(&inc.peer, id, i, f.version.load(Relaxed))));
        let parts: Vec<_> = parts.collect();
        self.runtime.spawn(async move {
            for (lock, part) in parts {
                // Whoever still writes to it would bring it back.
                let _g = lock.lock().await;
                let _ = fs::remove_file(part);
            }
        });
        let _ = fs::remove_file(self.notes_path(&inc.peer, id));
        self.emit(inc.update(id, error));
    }

    // Lifecycle

    pub(crate) fn cancel_transfer(&self, id: &str) {
        let (out, inc_peer) = {
            let mut t = self.transfers.lock();
            (t.out.remove(id), t.inc.get(id).map(|i| i.peer.clone()))
        };
        let cancel = Msg::TransferCancel { id: id.into(), reason: String::new() };
        if let Some(o) = out {
            self.send(&o.peer, cancel);
            self.finish_outgoing(id, o, TransferState::Cancelled, None);
        } else if let Some(peer) = inc_peer {
            self.send(&peer, cancel);
            self.end_incoming(id, TransferState::Cancelled, None);
        }
    }

    pub(crate) fn on_cancel(&self, peer: &str, id: &str, reason: String) {
        let state = if reason.is_empty() { TransferState::Cancelled } else { TransferState::Failed };
        let error = (!reason.is_empty()).then_some(reason);
        let (out, inc) = {
            let mut t = self.transfers.lock();
            let mine = t.out.get(id).is_some_and(|o| o.peer == peer);
            (
                if mine { t.out.remove(id) } else { None },
                t.inc.get(id).is_some_and(|i| i.peer == peer),
            )
        };
        if let Some(o) = out {
            self.finish_outgoing(id, o, state, error);
        } else if inc {
            self.end_incoming(id, state, error);
        }
    }

    pub(crate) fn pause_transfers(&self, peer: &str) {
        let mut events = vec![];
        {
            let mut t = self.transfers.lock();
            for (id, o) in t.out.iter_mut().filter(|(_, o)| o.peer == peer) {
                o.cancel.cancel();
                if o.state == TransferState::Active {
                    o.state = TransferState::Paused;
                }
                events.push(o.update(id, None));
            }
            for (id, i) in t.inc.iter().filter(|(_, i)| i.peer == peer) {
                *i.state.lock() = TransferState::Paused;
                events.push(i.update(id, None));
            }
        }
        events.into_iter().for_each(|e| self.emit(e));
    }

    pub(crate) fn resume_transfers(&self, peer: &str) {
        let offers: Vec<Msg> = {
            let mut t = self.transfers.lock();
            for o in t.out.values_mut().filter(|o| o.peer == peer) {
                for (s, m) in o.sources.iter().zip(&mut o.meta) {
                    if let Source::Path(p) = s {
                        m.version = version(p);
                    }
                }
            }
            t.out
                .iter()
                .filter(|(_, o)| o.peer == peer)
                .map(|(id, o)| Msg::TransferOffer { id: id.clone(), files: o.meta.clone() })
                .collect()
        };
        for o in offers {
            self.send(peer, o);
        }
    }

    pub(crate) fn drop_transfers(&self, peer: &str) {
        let ids: Vec<String> = {
            let t = self.transfers.lock();
            let out = t.out.iter().filter(|(_, o)| o.peer == peer).map(|(id, _)| id.clone());
            let inc = t.inc.iter().filter(|(_, i)| i.peer == peer).map(|(id, _)| id.clone());
            out.chain(inc).collect()
        };
        for id in ids {
            self.cancel_transfer(&id);
        }
    }
}

/// The connection went away; not a failure, the transfer resumes later.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Interrupted(String);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_names_stay_inside_the_download_folder() {
        assert_eq!(safe_path("a/b.txt"), ["a", "b.txt"]);
        assert_eq!(safe_path("../../etc/passwd"), ["etc", "passwd"]);
        assert_eq!(safe_path("/abs"), ["abs"]);
        assert_eq!(safe_path("..\\..\\win"), ["win"]);
        assert_eq!(safe_path("a:b?\n"), ["a_b_"]);
        assert_eq!(safe_path("../.."), ["file"]);
        assert!(safe_path(&format!("{}.jpg", "é".repeat(300)))[0].ends_with(".jpg"));
    }

    #[test]
    fn never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let names: Vec<_> = (0..3)
            .map(|_| reserve_file(d.path(), "a.tar").unwrap().file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["a.tar", "a (1).tar", "a (2).tar"]);
        assert_eq!(numbered(".profile", 1), ".profile (1)");
    }

    #[test]
    fn titles_describe_the_batch() {
        let f = |n: &str| FileMeta { name: n.into(), ..Default::default() };
        assert_eq!(title(&[f("trip/a.jpg"), f("trip/b.jpg")]), "trip");
        assert_eq!(title(&[f("a.jpg"), f("b.jpg"), f("c.jpg")]), "a.jpg and 2 more");
    }
}
