//! The folders of another device as a folder of this computer, so every program can open what is
//! there: the file manager, whoever attaches a file to a mail, or a player. Nothing is copied
//! before somebody reads it, and then only that part, see `far.rs` in the core.
//!
//! File managers show what is in pictures and films, and would read all of each for it. Their
//! helpers get the small picture here that the other device has of it anyway.

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs, io,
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
use wunoo_core::{Entry, FarFile, Node, Seen, Unread, folders};

use super::fuse::{self, About, Asked, Channel, Helper, TOP, What};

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

type Said<T> = std::result::Result<T, i32>;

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
    pub fn new(node: Arc<Node>, peer: &str, name: &str, sign: &str, within: &Path, gone: impl FnOnce() + Send + 'static) -> Result<Self> {
        let at = place(within, name)?;
        let (channel, helper) = fuse::mount(&at).inspect_err(|_| tidy(&at))?;
        let label = format!("[Volume Info]\nName={}\nIcon={sign}\n", name.replace(['\n', '\r'], " "));
        let shelf = Arc::new(Shelf {
            node,
            peer: peer.into(),
            channel,
            label,
            since: now(),
            tree: Mutex::new(Tree::new()),
            folders: Mutex::default(),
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

    /// For how long nobody has had a file of it open.
    pub fn unused(&self) -> Duration {
        let open = self.shelf.open.lock().values().any(|o| matches!(o, Open::File(_)));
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
    channel: Channel,
    label: String,
    /// When it was put there.
    since: u64,
    tree: Mutex<Tree>,
    folders: Mutex<HashMap<String, Arc<Folder>>>,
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
    at: Instant,
}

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

    fn about(&self, name: &str) -> Option<About> {
        let e = &self.entries[*self.names.get(name)?];
        Some(About { folder: e.folder, size: e.size, modified_ms: e.modified_ms })
    }
}

enum Open {
    File(Arc<FarFile>),
    /// All there is to read, whatever is really in the file.
    This(Arc<Vec<u8>>),
    /// As it was when somebody began to read it.
    Folder(String, Option<Arc<Listing>>),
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
            self.nodes.insert(self.next, Known { place: place.clone(), about, times: 0 });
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
                self.places.remove(&k.place);
            }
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
        Unread::No(_) => libc::ENOENT,
    }
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() { name.into() } else { format!("{folder}/{name}") }
}

impl Shelf {
    fn asked(self: &Arc<Self>, Asked { id, node, pid, what }: Asked) {
        let said = match what {
            What::Forget(all) => return self.tree.lock().forget(&all),
            What::Never(id) => {
                let Some(t) = self.busy.lock().remove(&id) else { return };
                t.abort();
                return self.channel.answer(id, Err(libc::EINTR));
            }
            What::Open if node != LABEL_NODE && painter(pid).is_none() => {
                self.tree.lock().place(node).map(|p| self.opened(Open::File(Arc::new(self.node.open_there(&self.peer, &p)))))
            }
            What::OpenFolder => self.tree.lock().place(node).map(|p| self.opened(Open::Folder(p, None))),
            What::Close(file) | What::CloseFolder(file) => {
                let file = self.open.lock().remove(&file);
                if matches!(file, Some(Open::File(_))) {
                    *self.used.lock() = Instant::now();
                }
                Ok(vec![])
            }
            What::Space => Ok(fuse::space()),
            What::Other => Err(libc::ENOSYS),
            // These may have to wait for the other device.
            What::Look(_) | What::About | What::Open | What::Read { .. } | What::List { .. } => {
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
            What::Open if node == LABEL_NODE => Ok(self.opened(Open::This(Arc::new(self.label.clone().into())))),
            What::Open => self.small(node, painter(pid).unwrap_or(SMALL)).await,
            What::Read { file, from, much } => {
                let f = match self.open.lock().get(&file) {
                    Some(Open::File(f)) => f.clone(),
                    Some(Open::This(all)) => {
                        let rest = all.get(from as usize..).unwrap_or_default();
                        return Ok(rest[..rest.len().min(much as usize)].into());
                    }
                    _ => return Err(libc::EBADF),
                };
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
            _ => Err(libc::ENOSYS),
        }
    }

    /// Opens it for somebody who only wants to show what is in it.
    async fn small(&self, node: u64, side: u32) -> Said<Vec<u8>> {
        let (place, size) = self.tree.lock().nodes.get(&node).map(|k| (k.place.clone(), k.about.size)).ok_or(libc::ESTALE)?;
        if folders::has_preview(&place) {
            let mut small = self.node.small_there(&self.peer, &place, side, PATIENCE).await.map_err(|e| number(&e))?;
            if !small.is_empty() {
                small.resize(small.len().max(LEAST), 0);
                return Ok(self.opened(Open::This(Arc::new(small))));
            }
        }
        if size > LITTLE {
            return Err(libc::EACCES);
        }
        Ok(self.opened(Open::File(Arc::new(self.node.open_there(&self.peer, &place)))))
    }

    async fn look(&self, node: u64, name: &OsStr) -> Said<Vec<u8>> {
        let place = self.tree.lock().place(node)?;
        if node == TOP && name == LABEL {
            return Ok(fuse::found(LABEL_NODE, self.about(LABEL_NODE).await?, 3600));
        }
        // Programs look for hidden files in every folder, and the other device tells of none.
        let Some(name) = name.to_str().filter(|n| !n.starts_with('.')) else { return Ok(fuse::not_found(3600)) };
        let Some(about) = self.list(&place).await?.about(name) else { return Ok(fuse::not_found(VALID)) };
        let node = self.tree.lock().tell(join(&place, name), about);
        Ok(fuse::found(node, about, VALID))
    }

    async fn about(&self, node: u64) -> Said<About> {
        match node {
            TOP => return Ok(About { folder: true, size: 0, modified_ms: self.since }),
            LABEL_NODE => return Ok(About { folder: false, size: self.label.len() as u64, modified_ms: self.since }),
            _ => {}
        }
        let (place, known) = self.tree.lock().nodes.get(&node).map(|k| (k.place.clone(), k.about)).ok_or(libc::ESTALE)?;
        let (folder, name) = place.rsplit_once('/').unwrap_or(("", &place));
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
            && (k.at.elapsed() < FRESH || !self.node.reaches(&self.peer))
        {
            return Ok(k.listing.clone());
        }
        let mark = kept.as_ref().map_or(0, |k| k.listing.mark);
        let listing = match (self.node.look_there(&self.peer, place, mark, PATIENCE).await, &*kept) {
            (Ok(Some(seen)), _) => Arc::new(Listing::new(seen)),
            (Ok(None), Some(k)) => k.listing.clone(),
            (Ok(None), None) => return Err(libc::EIO),
            (Err(e), _) => {
                tracing::debug!("a folder there cannot be seen: {e}");
                *kept = None;
                return Err(number(&e));
            }
        };
        *kept = Some(Kept { listing: listing.clone(), at: Instant::now() });
        Ok(listing)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Seek, SeekFrom},
        os::unix::process::CommandExt,
        process::Command,
        sync::mpsc,
    };

    use wunoo_core::{DeviceKind, Event, EventSink, NodeConfig, Previewer};

    use super::*;

    struct Sink(Mutex<mpsc::Sender<Event>>);
    impl EventSink for Sink {
        fn on_event(&self, e: Event) {
            let _ = self.0.lock().send(e);
        }
    }

    struct Previews;
    impl Previewer for Previews {
        fn preview(&self, file: String, side: u32) -> Option<Vec<u8>> {
            file.ends_with(".mp4").then(|| format!("{side} dots").into())
        }
    }

    fn device(dir: &Path, name: &str) -> (Arc<Node>, mpsc::Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let p = |s: &str| dir.join(name).join(s).display().to_string();
        let cfg = NodeConfig {
            data_dir: p("data"),
            download_dir: p("downloads"),
            name: name.into(),
            kind: DeviceKind::Desktop,
            os: "test".into(),
            port: std::net::UdpSocket::bind("[::]:0").unwrap().local_addr().unwrap().port(),
            discovery: false,
            on_battery: false,
            camera: false,
        };
        (Node::start(cfg, Arc::new(Sink(Mutex::new(tx)))).unwrap(), rx)
    }

    /// Puts a real folder there. Needs `fusermount3`.
    #[test]
    #[ignore]
    fn any_program_can_open_what_is_there() {
        let t = std::env::temp_dir().join(format!("wunoo-folders-{}", std::process::id()));
        let shared = t.join("shared");
        fs::create_dir_all(shared.join("DCIM/Camera")).unwrap();
        let film: Vec<u8> = (0..20_000_003u64).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8).collect();
        fs::write(shared.join("DCIM/film.mp4"), &film).unwrap();
        for i in 0..3000 {
            fs::write(shared.join(format!("DCIM/Camera/IMG_{i:04}.jpg")), format!("{i}")).unwrap();
        }
        let ((a, heard), (b, _b)) = (device(&t, "laptop"), device(&t, "phone"));
        b.share(shared.clone(), Arc::new(Previews));
        b.pair_with_link(format!("{}&a=127.0.0.1:{}", a.create_pair_link(), a.port())).unwrap();
        while !matches!(heard.recv_timeout(Duration::from_secs(20)).unwrap(), Event::Connected { .. }) {}

        let (gone, is_gone) = mpsc::channel();
        let within = t.join("home/Wunoo");
        let new = || {
            let gone = gone.clone();
            Mount::new(a.clone(), &b.id(), "Ana's phone", "phone", &within, move || gone.send(()).unwrap_or_default()).unwrap()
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

    #[test]
    fn the_kernel_knows_things_by_numbers() {
        let mut t = Tree::new();
        let a = About { folder: false, size: 1, modified_ms: 2 };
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
