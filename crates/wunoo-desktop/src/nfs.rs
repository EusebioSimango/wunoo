//! The folders of another device, for a system that takes folders from others only over a network: a Mac
//! asks for them here as it would ask a server for files (NFS 3, RFC 1813), without a driver and without a
//! password. It is asked only from this computer, and answers only whoever knows the secret that the one
//! mount is made with. Nothing is copied before somebody reads it, and then only that part, see `far.rs` in
//! the core. Nothing can be changed.

use std::{
    collections::HashMap,
    fmt::Write as _,
    fs::File,
    io::{self, Read},
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch},
    task::JoinHandle,
};
use wunoo_core::{Entry, FarFile, Node, Seen, Unread, Why};

/// For so long it is still true what is in a folder. Then it is asked again, which costs little if it is.
const FRESH: Duration = Duration::from_secs(2);
/// So long a program waits for a device that gives no sign of life. If it gives any, only the link is slow.
const PATIENCE: Duration = Duration::from_secs(10);
/// After so long it is told to ask again, or the system says that nobody answers.
const SOON: Duration = Duration::from_secs(6);
/// What nobody has read from for so long is closed. Nobody says when they are done.
const DONE: Duration = Duration::from_secs(30);
/// So many folders are kept in mind.
const FOLDERS: usize = 300;
/// And so many as they were when somebody began to read them.
const BEGUN: usize = 32;
/// The most that is read at once.
pub const PIECE: u32 = 128 * 1024;
/// No question is longer, as nobody can write.
const LONGEST: usize = 64 * 1024;
/// The most names in one answer.
const NAMES: u32 = 64 * 1024;

const TOP: u64 = 1;

/// What the numbers in an answer mean.
const NOT_THERE: u32 = 2;
const BROKEN: u32 = 5;
const NOT_ALLOWED: u32 = 13;
const NO_FOLDER: u32 = 20;
const A_FOLDER: u32 = 21;
const ONLY_TO_READ: u32 = 30;
const TOO_LONG: u32 = 63;
const STALE: u32 = 70;
const NO_HANDLE: u32 = 10001;
const ASK_AGAIN: u32 = 10008;

type Said<T> = Result<T, u32>;

/// What was asked, piece by piece. None: it is not as it should be.
struct In<'a>(&'a [u8]);

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(a)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        let all = self.take(n.checked_next_multiple_of(4)?)?;
        Some(&all[..n])
    }
}

#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn u32(&mut self, n: u32) -> &mut Self {
        self.0.extend_from_slice(&n.to_be_bytes());
        self
    }

    fn u64(&mut self, n: u64) -> &mut Self {
        self.0.extend_from_slice(&n.to_be_bytes());
        self
    }

    fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.u32(b.len() as u32).0.extend_from_slice(b);
        self.0.resize(self.0.len().next_multiple_of(4), 0);
        self
    }
}

/// How something is.
#[derive(Debug, Clone, Copy, PartialEq)]
struct About {
    folder: bool,
    size: u64,
    modified_ms: u64,
    /// Another number whenever something else is in a folder, as a part of its time.
    mark: u32,
}

/// What it is known by, and how it was when it was looked at last.
struct Known {
    place: String,
    about: About,
}

struct Tree {
    nodes: HashMap<u64, Known>,
    places: HashMap<String, u64>,
}

impl Tree {
    fn tell(&mut self, place: String, about: About) -> u64 {
        let next = self.nodes.len() as u64 + TOP;
        let node = *self.places.entry(place).or_insert_with_key(|p| {
            self.nodes.insert(next, Known { place: p.clone(), about });
            next
        });
        if let Some(k) = self.nodes.get_mut(&node) {
            k.about = about;
        }
        node
    }
}

struct Listing {
    entries: Vec<Entry>,
    names: HashMap<String, usize>,
    /// The same names, however their letters with accents are put together.
    alike: HashMap<String, usize>,
    mark: u64,
}

impl Listing {
    fn about(&self, name: &str, alike: fn(&str) -> String) -> Option<(&str, About)> {
        let i = self.names.get(name).or_else(|| self.alike.get(&alike(name)))?;
        let e = &self.entries[*i];
        Some((&e.name, about(e)))
    }
}

fn about(e: &Entry) -> About {
    About { folder: e.folder, size: e.size, modified_ms: e.modified_ms, mark: 0 }
}

/// Names that would lead anywhere else are none.
pub fn is_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && n.len() <= 255 && !n.contains(['/', '\0'])
}

/// Only one asks for it at a time, and the others get to know, too.
type Folder = tokio::sync::Mutex<Option<(Arc<Listing>, Instant)>>;

/// A file that somebody reads now.
struct Reads {
    file: Arc<FarFile>,
    /// As it was then. What was read before it was changed is no longer true.
    was: About,
    last: Instant,
}

type Piece = watch::Receiver<Option<Said<Arc<Vec<u8>>>>>;

/// Which folders.
pub struct From {
    pub peer: String,
    /// Only this is to be seen there. If it says nothing, it is what the others may look through.
    pub top: String,
    /// Makes names the same that differ only in how their letters are put together.
    pub alike: fn(&str) -> String,
}

struct Shelf {
    node: Arc<Node>,
    from: From,
    /// Whoever wants the folders has to say this, and it is said to nobody else.
    word: String,
    /// All that is asked later has this in it, which only the one who had the word was told.
    secret: [u8; 16],
    given: AtomicBool,
    owner: (u32, u32),
    since: u64,
    tree: Mutex<Tree>,
    folders: Mutex<HashMap<String, Arc<Folder>>>,
    begun: Mutex<Vec<(u64, Arc<Listing>)>>,
    reads: Mutex<HashMap<u64, Reads>>,
    /// What is on its way for somebody who was told to ask again.
    pieces: Mutex<HashMap<(u64, u64, u32), (Piece, Instant)>>,
    used: Mutex<Instant>,
    connected: AtomicUsize,
}

/// Is there as long as this is.
pub struct Serves {
    at: SocketAddr,
    shelf: Arc<Shelf>,
    task: JoinHandle<()>,
}

impl Serves {
    /// `left` is called each time that nobody is connected any more, which may mean that somebody has taken
    /// the folder away.
    pub fn new(node: Arc<Node>, from: From, left: impl Fn() + Send + Sync + 'static) -> io::Result<Self> {
        let mut dice = [0; 32];
        File::open("/dev/urandom")?.read_exact(&mut dice)?;
        let word = dice[16..].iter().fold(String::from("/"), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        });
        let since = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as u64);
        let mut tree = Tree { nodes: HashMap::new(), places: HashMap::new() };
        tree.tell(String::new(), About { folder: true, size: 0, modified_ms: since, mark: 0 });
        // SAFETY: they only say who runs this.
        let owner = unsafe { (libc::getuid(), libc::getgid()) };
        let shelf = Arc::new(Shelf {
            node: node.clone(),
            from,
            word,
            secret: dice[..16].try_into().unwrap_or_default(),
            given: AtomicBool::new(false),
            owner,
            since,
            tree: Mutex::new(tree),
            folders: Mutex::default(),
            begun: Mutex::default(),
            reads: Mutex::default(),
            pieces: Mutex::default(),
            used: Mutex::new(Instant::now()),
            connected: AtomicUsize::new(0),
        });
        let door = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        door.set_nonblocking(true)?;
        let at = door.local_addr()?;
        let s = shelf.clone();
        let left = Arc::new(left);
        let task = node.runtime().spawn(async move {
            let door = match TcpListener::from_std(door) {
                Ok(d) => d,
                Err(e) => return tracing::warn!("nobody can ask for the folders: {e}"),
            };
            // All that is asked ends with this.
            let mut all = tokio::task::JoinSet::new();
            let mut tidy = tokio::time::interval(DONE);
            loop {
                tokio::select! {
                    c = door.accept() => match c {
                        Ok((c, _)) => {
                            let (s, left) = (s.clone(), left.clone());
                            s.connected.fetch_add(1, SeqCst);
                            all.spawn(async move {
                                if let Err(e) = answers(c, s.clone()).await {
                                    tracing::debug!("whoever wanted the folders is gone: {e}");
                                }
                                if s.connected.fetch_sub(1, SeqCst) == 1 {
                                    left();
                                }
                            });
                        }
                        Err(e) => {
                            tracing::debug!("somebody could not ask for the folders: {e}");
                            tokio::time::sleep(Duration::from_millis(200)).await;
                        }
                    },
                    _ = tidy.tick() => s.tidy(),
                    Some(_) = all.join_next() => {}
                }
            }
        });
        Ok(Self { at, shelf, task })
    }

    pub fn port(&self) -> u16 {
        self.at.port()
    }

    /// What has to be asked for.
    pub fn word(&self) -> &str {
        &self.shelf.word
    }

    /// For how long nobody has read a file of it.
    pub fn unused(&self) -> Duration {
        self.shelf.used.lock().elapsed()
    }
}

impl Drop for Serves {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Reads what is asked over one connection. Each question is answered as soon as that can be, so a slow one
/// holds up no other.
async fn answers(c: TcpStream, s: Arc<Shelf>) -> io::Result<()> {
    c.set_nodelay(true)?;
    let (from, mut to) = c.into_split();
    let mut from = BufReader::new(from);
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let busy: Arc<Mutex<Vec<u32>>> = Arc::default();
    let mut all = tokio::task::JoinSet::new();
    all.spawn(async move {
        while let Some(a) = rx.recv().await {
            // One piece, and the last.
            let head = (a.len() as u32 | 1 << 31).to_be_bytes();
            if to.write_all(&head).await.is_err() || to.write_all(&a).await.is_err() {
                return;
            }
        }
    });
    loop {
        let mut asked = vec![];
        loop {
            let head = from.read_u32().await?;
            let n = (head & !(1 << 31)) as usize;
            if asked.len() + n > LONGEST {
                return Err(io::Error::other("it asks for too much at once"));
            }
            let at = asked.len();
            asked.resize(at + n, 0);
            from.read_exact(&mut asked[at..]).await?;
            if head >> 31 == 1 {
                break;
            }
        }
        while all.try_join_next().is_some() {}
        let Some(id) = In(&asked).u32() else { continue };
        // Whoever becomes impatient asks the same once more.
        if busy.lock().contains(&id) {
            continue;
        }
        busy.lock().push(id);
        let (s, tx, busy) = (s.clone(), tx.clone(), busy.clone());
        all.spawn(async move {
            let said = s.asked(&asked).await;
            busy.lock().retain(|i| *i != id);
            if let Some(a) = said {
                let _ = tx.send(a);
            }
        });
    }
}

fn number(e: &Unread) -> u32 {
    match e {
        Unread::Refused => NOT_ALLOWED,
        Unread::No(Why::Gone, _) => NOT_THERE,
        Unread::Away | Unread::No(..) => BROKEN,
    }
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() { name.into() } else { format!("{folder}/{name}") }
}

impl Shelf {
    fn tidy(&self) {
        self.reads.lock().retain(|_, r| r.last.elapsed() < DONE);
        self.pieces.lock().retain(|_, (_, at)| at.elapsed() < DONE);
    }

    /// The answer to a whole question. None if it is not one.
    async fn asked(self: &Arc<Self>, asked: &[u8]) -> Option<Vec<u8>> {
        let mut q = In(asked);
        let id = q.u32()?;
        let (kind, version, program, of, what) = (q.u32()?, q.u32()?, q.u32()?, q.u32()?, q.u32()?);
        if (kind, version) != (0, 2) {
            return None;
        }
        // Who asks, which anybody could say.
        for _ in 0..2 {
            q.u32()?;
            q.bytes()?;
        }
        let mut a = Out::default();
        // It is an answer, the question was allowed, and nothing proves that.
        a.u32(id).u32(1).u32(0).u32(0).u32(0);
        let mut said = Out::default();
        let done = match (program, of) {
            (100_003, 3) => self.files(what, &mut q, &mut said).await,
            (100_005, 3) => self.mounts(what, &mut q, &mut said),
            // Only the third version.
            (100_003 | 100_005, _) => {
                a.u32(2).u32(3).u32(3);
                return Some(a.0);
            }
            _ => {
                a.u32(1);
                return Some(a.0);
            }
        };
        match done {
            Some(()) => a.u32(0).0.append(&mut said.0),
            None => drop(a.u32(4)),
        }
        Some(a.0)
    }

    fn handle(&self, node: u64) -> [u8; 24] {
        let mut h = [0; 24];
        h[..16].copy_from_slice(&self.secret);
        h[16..].copy_from_slice(&node.to_be_bytes());
        h
    }

    fn mounts(&self, what: u32, q: &mut In<'_>, a: &mut Out) -> Option<()> {
        match what {
            1 => {
                let word = q.bytes()?;
                if word != self.word.as_bytes() {
                    a.u32(NOT_THERE);
                } else if self.given.swap(true, SeqCst) {
                    // Another user of this computer could have seen the word by now.
                    a.u32(NOT_ALLOWED);
                } else {
                    // With the names of users, which is all that a mount without a password has.
                    a.u32(0).bytes(&self.handle(TOP)).u32(1).u32(1);
                }
            }
            // Nobody else has mounted anything, and nothing is offered.
            2 | 5 => {
                a.u32(0);
            }
            _ => {}
        }
        Some(())
    }

    /// Whose handle that is.
    fn node(&self, q: &mut In<'_>) -> Option<Said<u64>> {
        let h = q.bytes()?;
        let node = h.strip_prefix(&self.secret).and_then(|n| n.try_into().ok()).map(u64::from_be_bytes);
        Some(node.ok_or(NO_HANDLE))
    }

    async fn files(self: &Arc<Self>, what: u32, q: &mut In<'_>, a: &mut Out) -> Option<()> {
        if what == 0 {
            return Some(());
        }
        let node = self.node(q)?;
        match what {
            1 => match self.about(node).await {
                Ok((node, k)) => self.put(a.u32(0), node, k),
                Err(e) => drop(a.u32(e)),
            },
            3 => {
                let name = q.bytes()?;
                match self.look(node, name).await {
                    Ok((node, k)) => {
                        a.u32(0).bytes(&self.handle(node)).u32(1);
                        self.put(a, node, k);
                    }
                    Err(e) => drop(a.u32(e)),
                }
                a.u32(0);
            }
            4 => {
                let wants = q.u32()?;
                match self.about(node).await {
                    Ok((node, k)) => {
                        self.put(a.u32(0).u32(1), node, k);
                        // Read, look something up in it, and run.
                        a.u32(wants & (1 | 2 | 32));
                    }
                    Err(e) => drop(a.u32(e).u32(0)),
                }
            }
            // There are no links.
            5 => drop(a.u32(22).u32(0)),
            6 => {
                let (from, much) = (q.u64()?, q.u32()?);
                match self.read(node, from, much.min(PIECE)).await {
                    Ok((node, k, piece)) => {
                        self.put(a.u32(0).u32(1), node, k);
                        let end = piece.len() < much.min(PIECE) as usize || from + piece.len() as u64 >= k.size;
                        a.u32(piece.len() as u32).u32(end.into()).bytes(&piece);
                    }
                    Err(e) => drop(a.u32(e).u32(0)),
                }
            }
            16 | 17 => {
                let (from, mark) = (q.u64()?, q.u64()?);
                let mut much = q.u32()?;
                if what == 17 {
                    // The first was only for the names.
                    much = q.u32()?;
                }
                match self.names(node, from, mark, much.min(NAMES), what == 17).await {
                    Ok(mut all) => a.0.append(&mut all.0),
                    Err(e) => drop(a.u32(e).u32(0)),
                }
            }
            // How much room there is, which nobody here knows.
            18 => drop(a.u32(0).u32(0).u64(0).u64(0).u64(0).u64(0).u64(0).u64(0).u32(0)),
            19 => {
                a.u32(0).u32(0).u32(PIECE).u32(PIECE).u32(4096).u32(PIECE).u32(PIECE).u32(4096).u32(NAMES);
                // How long a file may be, how exact a time is, and that all of it is alike.
                a.u64(u64::MAX >> 1).u32(0).u32(1_000_000).u32(8);
            }
            20 => drop(a.u32(0).u32(0).u32(1).u32(255).u32(1).u32(1).u32(0).u32(1)),
            // Whatever would change something, and with how much nothing it is answered.
            2 | 7..=13 | 21 => drop(a.u32(ONLY_TO_READ).u32(0).u32(0)),
            14 => drop(a.u32(ONLY_TO_READ).u32(0).u32(0).u32(0).u32(0)),
            15 => drop(a.u32(ONLY_TO_READ).u32(0).u32(0).u32(0)),
            _ => return None,
        }
        Some(())
    }

    fn put(&self, a: &mut Out, node: u64, k: About) {
        // Only its owner can do anything with it, also with a copy that somebody makes.
        a.u32(if k.folder { 2 } else { 1 }).u32(if k.folder { 0o700 } else { 0o600 }).u32(if k.folder { 2 } else { 1 });
        a.u32(self.owner.0).u32(self.owner.1).u64(k.size).u64(k.size).u32(0).u32(0);
        a.u64(u64::from_be_bytes(self.secret[..8].try_into().unwrap_or_default())).u64(node);
        for _ in 0..3 {
            a.u32((k.modified_ms / 1000) as u32).u32((k.modified_ms % 1000) as u32 * 1_000_000 + k.mark);
        }
    }

    fn place(&self, node: u64) -> Said<(String, About)> {
        self.tree.lock().nodes.get(&node).map(|k| (k.place.clone(), k.about)).ok_or(STALE)
    }

    /// Where that is on the other device.
    fn there(&self, place: &str) -> String {
        match (self.from.top.as_str(), place) {
            ("", p) | (p, "") => p.into(),
            (top, p) => format!("{top}/{p}"),
        }
    }

    async fn about(&self, node: Said<u64>) -> Said<(u64, About)> {
        let node = node?;
        let (place, known) = self.place(node)?;
        let mut k = known;
        if node == TOP {
            k.modified_ms = self.since;
        } else {
            let (folder, name) = place.rsplit_once('/').unwrap_or(("", &place));
            // If nobody can say how it is now, it is as it was.
            if let Ok(l) = self.list(folder).await {
                k = l.about(name, self.from.alike).ok_or(NOT_THERE)?.1;
                self.tree.lock().tell(place.clone(), k);
            }
        }
        // The system asks what is in a folder only if that has another time than before, and not every device
        // gives it one when something in it is new.
        if k.folder && self.is_known(&place) && let Ok(l) = self.list(&place).await {
            k.mark = short(l.mark);
        }
        Ok((node, k))
    }

    fn is_known(&self, folder: &str) -> bool {
        self.folders.lock().contains_key(folder)
    }

    async fn look(&self, node: Said<u64>, name: &[u8]) -> Said<(u64, About)> {
        let node = node?;
        let (folder, k) = self.place(node)?;
        if !k.folder {
            return Err(NO_FOLDER);
        }
        let name = std::str::from_utf8(name).map_err(|_| NOT_THERE)?;
        match name {
            "." => return self.about(Ok(node)).await,
            ".." => {
                let up = folder.rsplit_once('/').map_or("", |(f, _)| f);
                let up = self.tree.lock().places.get(up).copied().ok_or(NOT_THERE)?;
                return self.about(Ok(up)).await;
            }
            _ if name.len() > 255 => return Err(TOO_LONG),
            _ => {}
        }
        let l = self.list(&folder).await?;
        let (name, k) = l.about(name, self.from.alike).ok_or(NOT_THERE)?;
        let node = self.tree.lock().tell(join(&folder, name), k);
        self.about(Ok(node)).await
    }

    async fn read(self: &Arc<Self>, node: Said<u64>, from: u64, much: u32) -> Said<(u64, About, Arc<Vec<u8>>)> {
        let (node, k) = self.about(node).await?;
        if k.folder {
            return Err(A_FOLDER);
        }
        *self.used.lock() = Instant::now();
        if from >= k.size || much == 0 {
            return Ok((node, k, Arc::default()));
        }
        let key = (node, from, much);
        let mut piece = {
            let mut pieces = self.pieces.lock();
            let p = pieces.entry(key).or_insert_with(|| {
                let (done, p) = watch::channel(None);
                let me = self.clone();
                self.node.runtime().spawn(async move {
                    let said = match me.open(node, k) {
                        Ok(f) => f.read_within(from, much as usize, PATIENCE).await.map(Arc::new).map_err(|e| number(&e)),
                        Err(e) => Err(e),
                    };
                    let _ = done.send(Some(said));
                });
                (p, Instant::now())
            });
            p.0.clone()
        };
        let said = match tokio::time::timeout(SOON, piece.wait_for(Option::is_some)).await {
            Ok(Ok(said)) => said.clone().unwrap_or(Err(BROKEN)),
            Ok(Err(_)) => Err(BROKEN),
            // It goes on, and is there soon.
            Err(_) => return Err(ASK_AGAIN),
        };
        self.pieces.lock().remove(&key);
        Ok((node, k, said?))
    }

    fn open(&self, node: u64, now: About) -> Said<Arc<FarFile>> {
        let place = self.place(node)?.0;
        let mut all = self.reads.lock();
        let r = all.entry(node).or_insert_with(|| Reads { file: Arc::new(self.node.open_there(&self.from.peer, &self.there(&place))), was: now, last: Instant::now() });
        if r.was != now {
            r.file = Arc::new(self.node.open_there(&self.from.peer, &self.there(&place)));
            r.was = now;
        }
        r.last = Instant::now();
        Ok(r.file.clone())
    }

    /// The names from there on, as many as fit in `much`. With `more` it also says how each is.
    async fn names(&self, node: Said<u64>, from: u64, mark: u64, much: u32, more: bool) -> Said<Out> {
        let (node, k) = self.about(node).await?;
        if !k.folder {
            return Err(NO_FOLDER);
        }
        let (place, _) = self.place(node)?;
        // Whoever has begun to read it goes on in the same, whatever is new by now.
        let begun = (from != 0).then(|| self.begun.lock().iter().find(|(n, l)| *n == node && l.mark == mark).map(|b| b.1.clone())).flatten();
        let l = match begun {
            Some(l) => l,
            None => self.list(&place).await?,
        };
        if from == 0 {
            let mut b = self.begun.lock();
            b.retain(|(n, o)| *n != node || o.mark != l.mark);
            if b.len() >= BEGUN {
                b.remove(0);
            }
            b.push((node, l.clone()));
        }
        let mut a = Out::default();
        self.put(a.u32(0).u32(1), node, About { mark: short(l.mark), ..k });
        a.u64(l.mark);
        let up = {
            let t = self.tree.lock();
            t.places.get(place.rsplit_once('/').map_or("", |(f, _)| f)).copied().unwrap_or(TOP)
        };
        let ways = [(".", node), ("..", up)];
        let mut end = true;
        for i in from as usize..ways.len() + l.entries.len() {
            let mut one = Out::default();
            one.u32(1);
            if let Some((name, node)) = ways.get(i) {
                one.u64(*node).bytes(name.as_bytes()).u64(i as u64 + 1);
                if more {
                    one.u32(0).u32(0);
                }
            } else {
                let e = &l.entries[i - ways.len()];
                let k = about(e);
                let node = self.tree.lock().tell(join(&place, &e.name), k);
                one.u64(node).bytes(e.name.as_bytes()).u64(i as u64 + 1);
                if more {
                    // One that somebody has looked into has another time, see above, and is asked for itself.
                    if k.folder && self.is_known(&join(&place, &e.name)) {
                        one.u32(0);
                    } else {
                        self.put(one.u32(1), node, k);
                    }
                    one.u32(1).bytes(&self.handle(node));
                }
            }
            if a.0.len() + one.0.len() + 8 > much as usize {
                end = false;
                break;
            }
            a.0.append(&mut one.0);
        }
        a.u32(0).u32(end.into());
        Ok(a)
    }

    /// What is in that folder, as of a moment ago.
    async fn list(&self, place: &str) -> Said<Arc<Listing>> {
        let folder = {
            let mut all = self.folders.lock();
            if all.len() >= FOLDERS && !all.contains_key(place) {
                // Those that nobody looks at now.
                all.retain(|_, f| Arc::strong_count(f) > 1);
            }
            all.entry(place.into()).or_default().clone()
        };
        let mut kept = folder.lock().await;
        if let Some((l, at)) = &*kept
            && (at.elapsed() < FRESH || !self.node.reaches(&self.from.peer))
        {
            return Ok(l.clone());
        }
        let mark = kept.as_ref().map_or(0, |k| k.0.mark);
        let l = match (self.node.look_there(&self.from.peer, &self.there(place), mark, PATIENCE).await, &*kept) {
            (Ok(Some(seen)), _) => Arc::new(self.listing(seen)),
            (Ok(None), Some(k)) => k.0.clone(),
            (Ok(None), None) => return Err(BROKEN),
            (Err(e), _) => {
                tracing::debug!("a folder there cannot be seen: {e}");
                *kept = None;
                return Err(number(&e));
            }
        };
        *kept = Some((l.clone(), Instant::now()));
        Ok(l)
    }

    fn listing(&self, seen: Seen) -> Listing {
        let entries: Vec<Entry> = seen.entries.into_iter().filter(|e| is_name(&e.name)).collect();
        let by = |of: &dyn Fn(&str) -> String| entries.iter().enumerate().map(|(i, e)| (of(&e.name), i)).collect();
        Listing { names: by(&str::to_string), alike: by(&self.from.alike), mark: seen.mark, entries }
    }
}

/// It has to be less than a millisecond.
fn short(mark: u64) -> u32 {
    (mark % 1_000_000) as u32
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Write, net::TcpStream, path::Path};

    use super::*;
    use crate::pair::two;

    /// Asks as a Mac does.
    struct Asks(TcpStream, u32);

    impl Asks {
        fn ask(&mut self, program: u32, what: u32, with: &Out) -> Vec<u8> {
            self.1 += 1;
            let mut q = Out::default();
            q.u32(self.1).u32(0).u32(2).u32(program).u32(3).u32(what).u32(1).bytes(b"somebody").u32(0).u32(0);
            q.0.extend_from_slice(&with.0);
            // In two pieces, as that is allowed.
            let (one, two) = q.0.split_at(20);
            for (p, last) in [(one, 0), (two, 1u32 << 31)] {
                self.0.write_all(&(p.len() as u32 | last).to_be_bytes()).unwrap();
                self.0.write_all(p).unwrap();
            }
            let mut n = [0; 4];
            self.0.read_exact(&mut n).unwrap();
            let mut a = vec![0; (u32::from_be_bytes(n) & !(1 << 31)) as usize];
            self.0.read_exact(&mut a).unwrap();
            let head: Vec<u32> = a[..24].chunks(4).map(|c| u32::from_be_bytes(c.try_into().unwrap())).collect();
            assert_eq!(head, [self.1, 1, 0, 0, 0, 0]);
            a.split_off(24)
        }

        fn look(&mut self, folder: &[u8], name: &str) -> Said<Vec<u8>> {
            let mut q = Out::default();
            q.bytes(folder).bytes(name.as_bytes());
            let a = self.ask(100_003, 3, &q);
            let mut a = In(&a);
            match a.u32().unwrap() {
                0 => Ok(a.bytes().unwrap().to_vec()),
                e => Err(e),
            }
        }

        /// Whether it is a folder, its size and its time.
        fn about(&mut self, h: &[u8]) -> (bool, u64, (u32, u32)) {
            let mut q = Out::default();
            let a = self.ask(100_003, 1, q.bytes(h));
            let mut a = In(&a);
            assert_eq!(a.u32(), Some(0));
            let folder = a.u32() == Some(2);
            a.take(16).unwrap();
            let size = a.u64().unwrap();
            a.take(8 + 8 + 16 + 8).unwrap();
            (folder, size, (a.u32().unwrap(), a.u32().unwrap()))
        }

        fn read(&mut self, h: &[u8], from: u64, much: u32) -> Said<(Vec<u8>, bool)> {
            let mut q = Out::default();
            let a = self.ask(100_003, 6, q.bytes(h).u64(from).u32(much));
            let mut a = In(&a);
            match a.u32().unwrap() {
                0 => {
                    assert_eq!(a.u32(), Some(1));
                    a.take(84).unwrap();
                    let (n, end) = (a.u32().unwrap(), a.u32().unwrap());
                    let b = a.bytes().unwrap();
                    assert_eq!(b.len(), n as usize);
                    Ok((b.to_vec(), end == 1))
                }
                e => Err(e),
            }
        }

        fn names(&mut self, h: &[u8], more: bool) -> Vec<String> {
            let (mut all, mut from, mut mark) = (vec![], 0, 0);
            loop {
                let mut q = Out::default();
                q.bytes(h).u64(from).u64(mark).u32(4096);
                if more {
                    q.u32(8192);
                }
                let a = self.ask(100_003, if more { 17 } else { 16 }, &q);
                assert!(a.len() <= if more { 8192 } else { 4096 });
                let mut a = In(&a);
                assert_eq!((a.u32(), a.u32()), (Some(0), Some(1)));
                a.take(84).unwrap();
                mark = a.u64().unwrap();
                while a.u32() == Some(1) {
                    a.u64().unwrap();
                    all.push(String::from_utf8(a.bytes().unwrap().to_vec()).unwrap());
                    from = a.u64().unwrap();
                    if more {
                        if a.u32() == Some(1) {
                            a.take(84).unwrap();
                        }
                        if a.u32() == Some(1) {
                            a.bytes().unwrap();
                        }
                    }
                }
                if a.u32() == Some(1) {
                    assert!(a.0.is_empty());
                    return all;
                }
            }
        }
    }

    fn alike(name: &str) -> String {
        name.replace("a\u{301}", "á")
    }

    fn mounted(s: &Serves) -> (Asks, Vec<u8>) {
        let mut c = Asks(TcpStream::connect((Ipv4Addr::LOCALHOST, s.port())).unwrap(), 7);
        let mut mount = |word: &str| {
            let mut q = Out::default();
            let a = c.ask(100_005, 1, q.bytes(word.as_bytes()));
            let mut a = In(&a);
            match a.u32().unwrap() {
                0 => Ok(a.bytes().unwrap().to_vec()),
                e => Err(e),
            }
        };
        assert_eq!(mount("/"), Err(NOT_THERE));
        let top = mount(s.word()).unwrap();
        // Only once.
        assert_eq!(mount(s.word()), Err(NOT_ALLOWED));
        (c, top)
    }

    #[test]
    fn a_mac_can_read_what_is_there() {
        let t = tempfile(line!());
        let shared = t.join("shared");
        fs::create_dir_all(shared.join("DCIM/Camera")).unwrap();
        let film: Vec<u8> = (0..3_000_003u64).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8).collect();
        fs::write(shared.join("DCIM/film.mp4"), &film).unwrap();
        fs::write(shared.join("olá.txt"), "olá").unwrap();
        for i in 0..1500 {
            fs::write(shared.join(format!("DCIM/Camera/IMG_{i:04}.jpg")), format!("{i}")).unwrap();
        }
        let (a, b) = two(&t, false);
        let (left, is_left) = std::sync::mpsc::channel();
        let s = Serves::new(a.clone(), From { peer: b.id(), top: String::new(), alike }, move || left.send(()).unwrap_or_default()).unwrap();
        let (mut c, top) = mounted(&s);

        for more in [false, true] {
            let mut all = c.names(&top, more);
            all.sort();
            assert_eq!(all, [".", "..", "DCIM", "olá.txt"]);
        }
        let dcim = c.look(&top, "DCIM").unwrap();
        let film_there = c.look(&dcim, "film.mp4").unwrap();
        assert_eq!(c.look(&dcim, "none"), Err(NOT_THERE));
        assert_eq!(c.look(&film_there, "x"), Err(NO_FOLDER));
        assert_eq!(c.look(&dcim, "..").unwrap(), top);
        // As the Mac writes it.
        let ola = c.look(&top, "ola\u{301}.txt").unwrap();
        assert_eq!(c.read(&ola, 0, 100).unwrap(), ("olá".into(), true));
        let camera = c.look(&dcim, "Camera").unwrap();
        for more in [false, true] {
            let mut all = c.names(&camera, more);
            all.sort();
            assert_eq!((all.len(), all[1501].as_str()), (1502, "IMG_1499.jpg"));
        }

        let k = c.about(&film_there);
        assert_eq!((k.0, k.1), (false, film.len() as u64));
        let mut all = vec![];
        loop {
            let (piece, end) = c.read(&film_there, all.len() as u64, PIECE).unwrap();
            all.extend(piece);
            if end {
                break;
            }
        }
        assert!(all == film);
        assert_eq!(c.read(&film_there, 1_234_567, 10).unwrap().0, film[1_234_567..1_234_577]);
        assert_eq!(c.read(&film_there, 1 << 40, 10).unwrap(), (vec![], true));
        assert_eq!(c.read(&dcim, 0, 10), Err(A_FOLDER));
        assert!(s.unused() < Duration::from_secs(5));

        // Nothing can be changed, and nobody who guesses gets anything.
        let mut q = Out::default();
        let a12 = c.ask(100_003, 12, q.bytes(&dcim).bytes(b"film.mp4"));
        assert_eq!(In(&a12).u32(), Some(ONLY_TO_READ));
        let mut other = top.clone();
        other[3] ^= 1;
        assert_eq!(c.look(&other, "DCIM"), Err(NO_HANDLE));

        // What is new there is seen here, and the folder has another time then.
        let was = c.about(&camera).2;
        assert_eq!(c.about(&camera).2, was);
        fs::write(shared.join("DCIM/Camera/new.txt"), "new").unwrap();
        fs::write(shared.join("DCIM/film.mp4"), "other").unwrap();
        std::thread::sleep(FRESH + Duration::from_millis(200));
        assert_ne!(c.about(&camera).2, was);
        let new = c.look(&camera, "new.txt").unwrap();
        assert_eq!(c.read(&new, 0, 10).unwrap().0, b"new");
        assert_eq!(c.read(&film_there, 0, 10).unwrap(), (b"other".to_vec(), true));

        assert!(is_left.try_recv().is_err());
        drop(c);
        is_left.recv_timeout(Duration::from_secs(25)).unwrap();
        fs::remove_dir_all(t).unwrap();
    }

    fn tempfile(n: u32) -> std::path::PathBuf {
        let t: &Path = &std::env::temp_dir();
        t.join(format!("wunoo-nfs-{}-{n}", std::process::id()))
    }
}
