//! A folder that is made up here, for all other programs. The kernel asks this program what is in
//! it, with the protocol of Linux's `fuse.h`. Only for looking and reading: nothing in it can be
//! changed. `fusermount3` puts it in its place, which nobody needs any rights for.

use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, IoSlice, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::Path,
    process::{Child, Command, Stdio},
};

use anyhow::{Context, Result, bail};

/// The version of the protocol that is spoken here. Newer kernels know it, too.
const VERSION: (u32, u32) = (7, 31);
/// The first one that is new enough: Linux 4.20.
const OLDEST: u32 = 28;
/// What the kernel may do: ask for more of a file before it has got the last part, forget what it
/// kept of one that has changed, look for several names in a folder at once, and ask for much.
const CAN: u32 = 1 | 1 << 12 | 1 << 18 | 1 << 22;
/// So many pages it may ask for at a time.
const PAGES: u16 = 256;
/// There is room for any question in this.
const ROOM: usize = 64 * 1024;
/// It may keep what it has read of a file until that changes.
const KEEP: u32 = 1 << 1;
/// Whoever opened a file reads past the memory for all, and to the end of what is told, however
/// large the file is said to be.
const DIRECT: u32 = 1;

/// The top of it.
pub const TOP: u64 = 1;

/// What the kernel wants, about the file or folder `node`.
#[derive(Debug, PartialEq)]
pub struct Asked {
    pub id: u64,
    pub node: u64,
    /// For this program.
    pub pid: u32,
    pub what: What,
}

#[derive(Debug, PartialEq)]
pub enum What {
    /// What has this name in it.
    Look(OsString),
    About,
    /// So often it had asked for these, and has forgotten them now. There is no answer to that.
    Forget(Vec<(u64, u64)>),
    Open,
    OpenFolder,
    /// `file` is what it was told when it was opened.
    Read { file: u64, from: u64, much: u32 },
    List { file: u64, from: u64, much: u32 },
    Close(u64),
    CloseFolder(u64),
    /// How much room there is.
    Space,
    /// Nobody waits any more for the answer to this one.
    Never(u64),
    /// What cannot be done here.
    Other,
}

/// What there is to say about a file or folder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct About {
    pub folder: bool,
    pub size: u64,
    pub modified_ms: u64,
}

/// Takes the numbers out of a question, one after the other.
struct Numbers<'a>(&'a [u8]);

impl Numbers<'_> {
    fn u32(&mut self) -> Option<u32> {
        let (n, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(u32::from_ne_bytes(*n))
    }

    fn u64(&mut self) -> Option<u64> {
        let (n, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(u64::from_ne_bytes(*n))
    }
}

/// None if it makes no sense.
fn understood(b: &[u8]) -> Option<(u32, Asked)> {
    let mut n = Numbers(b);
    let (long, does, id, node) = (n.u32()?, n.u32()?, n.u64()?, n.u64()?);
    let (_user, _group, pid, _) = (n.u32()?, n.u32()?, n.u32()?, n.u32()?);
    if long as usize != b.len() {
        return None;
    }
    let what = match does {
        1 => What::Look(OsStr::from_bytes(n.0.strip_suffix(&[0])?).into()),
        2 => What::Forget(vec![(node, n.u64()?)]),
        3 => What::About,
        14 => What::Open,
        15 | 28 => {
            let (file, from, much) = (n.u64()?, n.u64()?, n.u32()?);
            if does == 15 { What::Read { file, from, much } } else { What::List { file, from, much } }
        }
        17 => What::Space,
        18 => What::Close(n.u64()?),
        27 => What::OpenFolder,
        29 => What::CloseFolder(n.u64()?),
        36 => What::Never(n.u64()?),
        42 => {
            let (many, _) = (n.u32()?, n.u32()?);
            What::Forget((0..many).map_while(|_| Some((n.u64()?, n.u64()?))).collect())
        }
        _ => What::Other,
    };
    Some((does, Asked { id, node, pid, what }))
}

/// Puts numbers behind each other.
#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn u16(mut self, n: u16) -> Self {
        self.0.extend(n.to_ne_bytes());
        self
    }

    fn u32(mut self, n: u32) -> Self {
        self.0.extend(n.to_ne_bytes());
        self
    }

    fn u64(mut self, n: u64) -> Self {
        self.0.extend(n.to_ne_bytes());
        self
    }

    fn about(self, node: u64, a: About) -> Self {
        let (secs, nanos) = (a.modified_ms / 1000, (a.modified_ms % 1000) as u32 * 1_000_000);
        // SAFETY: these always work.
        let (user, group) = unsafe { (libc::getuid(), libc::getgid()) };
        let mode = if a.folder { libc::S_IFDIR | 0o555 } else { libc::S_IFREG | 0o444 };
        self.u64(node)
            .u64(a.size)
            .u64(a.size.div_ceil(512))
            .u64(secs)
            .u64(secs)
            .u64(secs)
            .u32(nanos)
            .u32(nanos)
            .u32(nanos)
            .u32(mode)
            .u32(1)
            .u32(user)
            .u32(group)
            .u32(0)
            .u32(4096)
            .u32(0)
    }
}

/// The answer to `Look`. It need not ask again for so many seconds.
pub fn found(node: u64, a: About, secs: u64) -> Vec<u8> {
    Out::default().u64(node).u64(0).u64(secs).u64(secs).u32(0).u32(0).about(node, a).0
}

/// There is nothing of that name.
pub fn not_found(secs: u64) -> Vec<u8> {
    found(0, About { folder: false, size: 0, modified_ms: 0 }, secs)
}

/// The answer to `About`.
pub fn about(node: u64, a: About, secs: u64) -> Vec<u8> {
    Out::default().u64(secs).u32(0).u32(0).about(node, a).0
}

/// The answer to `Open` and `OpenFolder`. What was read stays in memory for others who open it, unless
/// it is not what is really in there.
pub fn opened(file: u64, real: bool) -> Vec<u8> {
    Out::default().u64(file).u32(if real { KEEP } else { DIRECT }).u32(0).0
}

/// The answer to `Space`: nobody knows.
pub fn space() -> Vec<u8> {
    let nothing = (0..5).fold(Out::default(), |o, _| o.u64(0));
    (0..7).fold(nothing.u32(4096).u32(255).u32(4096), |o, _| o.u32(0)).0
}

/// The answer to `List`: as many of them as there is room for, from this one on.
pub fn list<'a>(names: impl Iterator<Item = (&'a str, bool)>, from: u64, much: u32) -> Vec<u8> {
    let mut out = Out(Vec::with_capacity(much as usize));
    for (i, (name, folder)) in names.enumerate().skip(from as usize) {
        let long = (24 + name.len()).next_multiple_of(8);
        if out.0.len() + long > much as usize {
            break;
        }
        // The kernel gets to know its number once it looks for it.
        out = out.u64(u32::MAX.into()).u64(i as u64 + 1).u32(name.len() as u32).u32(if folder { 4 } else { 8 });
        let end = out.0.len() - 24 + long;
        out.0.extend(name.as_bytes());
        out.0.resize(end, 0);
    }
    out.0
}

/// Where the questions come from, and the answers go.
pub struct Channel {
    dev: File,
    wakes: File,
}

impl Channel {
    fn new(dev: File) -> Result<Self> {
        // SAFETY: a new descriptor, which is ours.
        let wakes = unsafe {
            let fd = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
            if fd < 0 {
                return Err(io::Error::last_os_error().into());
            }
            File::from_raw_fd(fd)
        };
        Ok(Self { dev, wakes })
    }

    /// Waits for the next question. None if there will be no more, because the folder was taken
    /// away or somebody called `stop`.
    pub fn next(&self, room: &mut Vec<u8>) -> Option<Asked> {
        room.resize(ROOM, 0);
        loop {
            let mut p = [&self.dev, &self.wakes].map(|f| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            // SAFETY: two of them.
            unsafe { libc::poll(p.as_mut_ptr(), 2, -1) };
            if p[1].revents != 0 {
                return None;
            }
            if p[0].revents == 0 {
                continue;
            }
            let n = match (&self.dev).read(room) {
                Ok(n) => n,
                // Whoever asked has given up before it was read.
                Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::EINTR | libc::EAGAIN)) => continue,
                Err(e) => {
                    if e.raw_os_error() != Some(libc::ENODEV) {
                        tracing::warn!("no more questions from the kernel: {e}");
                    }
                    return None;
                }
            };
            let Some((does, asked)) = understood(&room[..n]) else {
                tracing::warn!("a question from the kernel that makes no sense, of {n} bytes");
                continue;
            };
            match does {
                26 => self.begin(asked.id, &room[40..n]),
                38 => return None,
                _ => return Some(asked),
            }
        }
    }

    /// The kernel says what it can do, and hears what it may do.
    fn begin(&self, id: u64, b: &[u8]) {
        let mut n = Numbers(b);
        let (Some(major), Some(minor), Some(ahead), Some(can)) = (n.u32(), n.u32(), n.u32(), n.u32()) else {
            return self.answer(id, Err(libc::EPROTO));
        };
        if major != VERSION.0 || minor < OLDEST {
            tracing::warn!("this kernel is too old for that: {major}.{minor}");
            return self.answer(id, Err(libc::EPROTO));
        }
        let o = Out::default().u32(VERSION.0).u32(VERSION.1.min(minor)).u32(ahead).u32(can & CAN);
        // So many questions about what is read in advance at a time, nothing to be written, and
        // times to the nanosecond.
        let o = o.u16(32).u16(24).u32(4096).u32(1).u16(PAGES).u16(0);
        self.answer(id, Ok(&(0..8).fold(o, |o, _| o.u32(0)).0));
    }

    /// The error is one of `errno.h`.
    pub fn answer(&self, id: u64, what: Result<&[u8], i32>) {
        let (error, data) = match what {
            Ok(d) => (0, d),
            Err(e) => (-e, &[][..]),
        };
        let head = Out::default().u32(16 + data.len() as u32).u32(error as u32).u64(id).0;
        // It is one message, and goes over at once or not at all. Nobody may want it any more.
        if let Err(e) = (&self.dev).write_vectored(&[IoSlice::new(&head), IoSlice::new(data)])
            && !matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ENODEV))
        {
            tracing::warn!("the kernel does not take an answer of {} bytes: {e}", data.len());
        }
    }

    pub fn stop(&self) {
        let _ = (&self.wakes).write(&1u64.to_ne_bytes());
    }
}

/// Stays as long as the folder does.
pub struct Helper {
    name: &'static str,
    guard: Option<Child>,
}

/// Waits until this program is over, however that comes about, and takes the folder away then. One
/// that is left behind is an error to everybody who looks there. `fusermount3` would do that, too,
/// but only for folders that the administrator can look into, and these are nobody else's business.
fn guard(helper: &str, at: &Path) -> io::Result<Child> {
    let mut sh = Command::new("sh");
    sh.args(["-c", r#"trap "" INT TERM HUP; read -r x; exec "$0" -u -q -z -- "$1""#, helper]).arg(at).current_dir("/");
    sh.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Puts the folder at `at`, which has to be empty.
pub fn mount(at: &Path) -> Result<(Channel, Helper)> {
    let mut why = String::new();
    for name in ["fusermount3", "fusermount"] {
        let (talk, its) = UnixStream::pair()?;
        let options = "ro,nosuid,nodev,noexec,noatime,default_permissions,fsname=Wunoo,subtype=wunoo";
        let child = Command::new(name)
            .args(["-o", options, "--"])
            .arg(at)
            .env("_FUSE_COMMFD", "0")
            .stdin(OwnedFd::from(its))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                why = "for this, install the package “fuse3” on this computer".into();
                continue;
            }
            Err(e) => {
                why = format!("{name}: {e}");
                continue;
            }
        };
        let dev = receive(&talk);
        let mut said = String::new();
        let _ = child.stderr.take().map(|mut s| s.read_to_string(&mut said));
        let _ = child.wait();
        match dev {
            Ok(dev) => {
                let guard = guard(name, at).inspect_err(|e| tracing::warn!("nobody guards {}: {e}", at.display())).ok();
                return Ok((Channel::new(dev)?, Helper { name, guard }));
            }
            Err(e) => why = if said.trim().is_empty() { format!("{name}: {e}") } else { said.trim().into() },
        }
    }
    bail!("{why}")
}

/// The helper sends an open file, along with a single byte.
fn receive(from: &UnixStream) -> Result<File> {
    let mut byte = 0u8;
    let mut iov = libc::iovec { iov_base: (&raw mut byte).cast(), iov_len: 1 };
    // Aligned as it has to be, and more than enough.
    let mut room = [0u64; 8];
    // SAFETY: all it points to lives until the end, and it is only read if it is there.
    unsafe {
        let mut m: libc::msghdr = std::mem::zeroed();
        (m.msg_iov, m.msg_iovlen) = (&raw mut iov, 1);
        (m.msg_control, m.msg_controllen) = (room.as_mut_ptr().cast(), size_of_val(&room));
        let n = loop {
            let n = libc::recvmsg(from.as_raw_fd(), &raw mut m, libc::MSG_CMSG_CLOEXEC);
            if n >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                break n;
            }
        };
        if n < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let c = libc::CMSG_FIRSTHDR(&raw const m);
        if n == 0 || c.is_null() || (*c).cmsg_level != libc::SOL_SOCKET || (*c).cmsg_type != libc::SCM_RIGHTS {
            bail!("it did not work");
        }
        Ok(File::from_raw_fd(libc::CMSG_DATA(c).cast::<i32>().read_unaligned()))
    }
}

/// Takes it away, even if somebody still has something open in it.
pub fn unmount(helper: &str, at: &Path) -> Result<()> {
    let out = Command::new(helper).args(["-u", "-z", "--"]).arg(at).stdin(Stdio::null()).output().context("cannot be started")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

impl Helper {
    /// Takes the folder at `at` away, if it is still there.
    pub fn end(self, at: &Path) {
        // First of all, or it could take away what comes to the same place later.
        if let Some(mut g) = self.guard {
            let _ = g.kill();
            let _ = g.wait();
        }
        if let Err(e) = unmount(self.name, at) {
            tracing::debug!("{} was no longer there: {e:#}", at.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the kernel writes it.
    fn question(does: u32, node: u64, rest: &[u8]) -> Vec<u8> {
        let o = Out::default().u32(40 + rest.len() as u32).u32(does).u64(7).u64(node).u32(1000).u32(1000).u32(42).u32(0);
        [&o.0, rest].concat()
    }

    #[test]
    #[ignore = "puts a folder of its own into the one for temporary files"]
    fn it_is_gone_once_this_program_is() {
        let at = std::env::temp_dir().join(format!("wunoo guard {}", std::process::id()));
        std::fs::create_dir(&at).unwrap();
        let (channel, helper) = mount(&at).unwrap();
        // Nobody can take away a folder with something mounted on it.
        assert_eq!(std::fs::remove_dir(&at).unwrap_err().raw_os_error(), Some(libc::EBUSY));
        // All that is left of a program which was ended in the middle of something.
        drop((helper, channel));
        let gone = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::remove_dir(&at).is_ok()
        });
        assert!(gone);
    }

    #[test]
    fn questions_are_understood() {
        let what = |does, rest: &[u8]| understood(&question(does, 5, rest)).map(|(_, a)| a.what);
        assert_eq!(what(1, b"a b\0"), Some(What::Look("a b".into())));
        assert_eq!(what(1, b"no end"), None);
        assert_eq!(what(2, &3u64.to_ne_bytes()), Some(What::Forget(vec![(5, 3)])));
        let read = Out::default().u64(9).u64(4096).u32(8192).u32(0).u64(0).u32(0).u32(0).0;
        assert_eq!(what(15, &read), Some(What::Read { file: 9, from: 4096, much: 8192 }));
        assert_eq!(what(28, &read), Some(What::List { file: 9, from: 4096, much: 8192 }));
        let two = Out::default().u32(2).u32(0).u64(8).u64(1).u64(9).u64(2).0;
        assert_eq!(what(42, &two), Some(What::Forget(vec![(8, 1), (9, 2)])));
        assert_eq!(what(9, b"new\0"), Some(What::Other));
        let (_, a) = understood(&question(3, 5, &[0; 16])).unwrap();
        assert_eq!(a, Asked { id: 7, node: 5, pid: 42, what: What::About });
        // Cut off, or longer than it says.
        assert!(understood(&question(3, 5, &[])[..39]).is_none());
        assert!(understood(&[question(3, 5, &[]), vec![0]].concat()).is_none());
    }

    #[test]
    fn answers_have_the_size_that_the_kernel_expects() {
        let a = About { folder: false, size: 1000, modified_ms: 1_700_000_000_123 };
        assert_eq!((found(3, a, 1).len(), about(3, a, 1).len(), opened(1, true).len(), space().len()), (128, 104, 16, 80));
        let b = about(3, a, 1);
        let number = |at: usize| u64::from_ne_bytes(b[at..at + 8].try_into().unwrap());
        assert_eq!((number(0), number(16), number(24), number(32), number(48)), (1, 3, 1000, 2, 1_700_000_000));
    }

    #[test]
    fn a_long_list_goes_over_in_parts() {
        let names: Vec<String> = (0..100).map(|i| "x".repeat(i % 20 + 1)).collect();
        let (mut from, mut seen) = (0, vec![]);
        loop {
            let part = list(names.iter().map(|n| (n.as_str(), n.len() % 2 == 0)), from, 512);
            if part.is_empty() {
                break;
            }
            assert!(part.len() <= 512 && part.len() % 8 == 0);
            let mut rest = &part[..];
            while !rest.is_empty() {
                let mut n = Numbers(rest);
                let (_, next, long, kind) = (n.u64().unwrap(), n.u64().unwrap(), n.u32().unwrap() as usize, n.u32().unwrap());
                let name = std::str::from_utf8(&n.0[..long]).unwrap().to_string();
                assert_eq!(kind, if long % 2 == 0 { 4 } else { 8 });
                seen.push(name);
                from = next;
                rest = &rest[(24 + long).next_multiple_of(8)..];
            }
        }
        assert_eq!(seen, names);
    }
}
