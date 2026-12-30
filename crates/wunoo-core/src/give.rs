//! Gives the app itself to somebody beside. Their phone has no Wunoo yet, so all it needs is its browser: it
//! reads a code from this screen, and gets the app from this device over the same Wi-Fi or its hotspot. That
//! takes no internet, no store and no account, and costs nobody any mobile data.
//!
//! This is there only while somebody wants to give it, and only for those who know the word in the link. The
//! browser cannot tell who it talks to, though, as with any link that is not encrypted: whoever controls the
//! network could put something else in the place of the app. So this is for a network one trusts.

use std::{
    io::SeekFrom,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering::SeqCst},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::AbortHandle,
    time::timeout,
};

use crate::{
    net,
    node::{Node, WunooError},
    words,
};

/// No question of a browser is longer.
const LONGEST: usize = 16 * 1024;
/// For a whole question, and for each piece of the answer to go.
const PATIENCE: Duration = Duration::from_secs(30);
/// Until the last of the app has arrived.
const LAST: Duration = Duration::from_secs(120);
/// More than that at the same time are no people.
const MANY: usize = 24;
const PIECE: usize = 64 * 1024;

/// Text in the language of whoever reads it, not of this device.
macro_rules! also {
    ($text:literal, $words:expr $(, $with:expr)*) => {{
        let _ = || ::std::format!($text $(, $with)*);
        words::fill_from($words, $text, &[$(&$with as &dyn ::std::fmt::Display),*])
    }};
}

/// How far it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Taken {
    /// So often the page was opened.
    pub opened: u32,
    /// So many have it whole.
    pub done: u32,
    /// So much of it is there, of whoever got a piece last.
    pub bytes: u64,
    pub total: u64,
}

#[derive(Default)]
struct Counts {
    opened: AtomicU32,
    done: AtomicU32,
    bytes: AtomicU64,
}

struct Shop {
    app: PathBuf,
    total: u64,
    /// Whoever gives it.
    name: String,
    word: String,
    counts: Counts,
}

/// The app can be had for as long as this is there.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct Giving {
    shop: Arc<Shop>,
    port: u16,
    task: AbortHandle,
}

impl Drop for Giving {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Giving {
    /// What the other one has to open, the most likely one first. They change with the network.
    pub fn links(&self) -> Vec<String> {
        let mut all: Vec<Ipv4Addr> = net::local_addrs().into_iter().filter_map(|ip| if let IpAddr::V4(ip) = ip { Some(ip) } else { None }).collect();
        // Nobody beside gets to the others, such as that of a mobile network.
        all.retain(Ipv4Addr::is_private);
        // Hotspots and most homes.
        all.sort_by_key(|ip| ip.octets()[0] != 192);
        all.iter().map(|ip| format!("http://{ip}:{}/{}", self.port, self.shop.word)).collect()
    }

    pub fn taken(&self) -> Taken {
        let c = &self.shop.counts;
        Taken { opened: c.opened.load(SeqCst), done: c.done.load(SeqCst), bytes: c.bytes.load(SeqCst), total: self.shop.total }
    }

    /// Nobody gets it any more.
    pub fn stop(&self) {
        self.task.abort();
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Node {
    /// Gives the app for Android that is at `path` to whoever opens one of the links.
    pub fn give_app(&self, path: String) -> Result<Arc<Giving>, WunooError> {
        Ok(self.give(path.into())?)
    }
}

impl Node {
    fn give(&self, app: PathBuf) -> Result<Arc<Giving>> {
        let total = std::fs::metadata(&app).with_context(|| format!("{} is not there", app.display()))?.len();
        // Short enough to be typed where no camera reads it.
        let word = data_encoding::BASE32_NOPAD.encode(&crate::pairing::random_bytes::<5>()).to_lowercase();
        let shop = Arc::new(Shop { app, total, name: self.called(), word, counts: Counts::default() });
        let bind = |port| std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port));
        let door = bind(net::DEFAULT_PORT).or_else(|_| bind(0))?;
        door.set_nonblocking(true)?;
        let door = {
            let _here = self.runtime().enter();
            TcpListener::from_std(door)?
        };
        let (port, s) = (door.local_addr()?.port(), shop.clone());
        let task = self.runtime().spawn(async move {
            // They end with this.
            let mut all = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    c = door.accept(), if all.len() < MANY => match c {
                        Ok((c, from)) => {
                            let s = s.clone();
                            all.spawn(async move {
                                if let Err(e) = s.serve(c, from).await {
                                    tracing::debug!("whoever wanted the app is gone: {e:#}");
                                }
                            });
                        }
                        Err(e) => {
                            tracing::debug!("somebody could not ask for the app: {e}");
                            tokio::time::sleep(Duration::from_millis(200)).await;
                        }
                    },
                    Some(_) = all.join_next() => {}
                }
            }
        });
        Ok(Arc::new(Giving { shop, port, task: task.abort_handle() }))
    }
}

/// What of a question of a browser counts here.
#[derive(Debug, Default, PartialEq)]
struct Asked {
    /// Only what would come, not the thing itself.
    head: bool,
    path: String,
    language: String,
    agent: String,
    /// Only from here on, as something was lost on the way, and up to there.
    range: Option<(u64, Option<u64>)>,
}

fn read(question: &str) -> Option<Asked> {
    let mut lines = question.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let head = match first.next()? {
        "GET" => false,
        "HEAD" => true,
        _ => return None,
    };
    let mut a = Asked { head, path: first.next()?.split('?').next()?.into(), ..Default::default() };
    for (key, value) in lines.filter_map(|l| l.split_once(':')) {
        let value = value.trim();
        match key.to_ascii_lowercase().as_str() {
            "accept-language" => a.language = value.into(),
            "user-agent" => a.agent = value.into(),
            "range" => a.range = value.strip_prefix("bytes=").and_then(|r| r.split_once('-')).and_then(|(from, to)| {
                let to = if to.is_empty() { None } else { Some(to.parse().ok()?) };
                Some((from.parse().ok()?, to))
            }),
            _ => {}
        }
    }
    Some(a)
}

impl Shop {
    async fn serve(&self, mut c: TcpStream, from: SocketAddr) -> Result<()> {
        let mut q = Vec::new();
        timeout(PATIENCE, async {
            while !q.windows(4).any(|w| w == b"\r\n\r\n") {
                if q.len() > LONGEST || c.read_buf(&mut q).await? == 0 {
                    bail!("that is no question");
                }
            }
            Ok(())
        })
        .await??;
        let Some(a) = std::str::from_utf8(&q).ok().and_then(read) else { return say_no(&mut c, "400 Bad Request").await };
        let Some(rest) = a.path.strip_prefix('/').and_then(|p| p.strip_prefix(self.word.as_str())) else {
            tracing::debug!("{} asks for something else", from.ip());
            return say_no(&mut c, "404 Not Found").await;
        };
        match rest {
            "" | "/" => {
                if !a.head {
                    self.counts.opened.fetch_add(1, SeqCst);
                }
                let page = self.page(&a);
                let top = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
                     Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src data:\r\n{ALWAYS}\r\n",
                    page.len()
                );
                send(&mut c, top.as_bytes()).await?;
                if !a.head {
                    send(&mut c, page.as_bytes()).await?;
                }
            }
            "/wunoo.apk" => return self.hand_over(&mut c, &a).await,
            _ => return say_no(&mut c, "404 Not Found").await,
        }
        Ok(c.shutdown().await?)
    }

    async fn hand_over(&self, c: &mut TcpStream, a: &Asked) -> Result<()> {
        let (from, to) = match a.range {
            Some((from, to)) => (from, to.map_or(self.total, |t| t.saturating_add(1).min(self.total))),
            None => (0, self.total),
        };
        if from >= to {
            return say_no(c, "416 Range Not Satisfiable").await;
        }
        let mut f = File::open(&self.app).await?;
        f.seek(SeekFrom::Start(from)).await?;
        let state = if a.range.is_some() { format!("206 Partial Content\r\nContent-Range: bytes {from}-{}/{}", to - 1, self.total) } else { "200 OK".into() };
        // A browser that goes on later wants to know that it is still the same.
        let top = format!(
            "HTTP/1.1 {state}\r\nContent-Type: application/vnd.android.package-archive\r\nContent-Length: {}\r\n\
             Content-Disposition: attachment; filename=\"Wunoo.apk\"\r\nAccept-Ranges: bytes\r\nETag: \"{}-{}\"\r\n{ALWAYS}\r\n",
            to - from, self.word, self.total,
        );
        send(c, top.as_bytes()).await?;
        if a.head {
            return Ok(c.shutdown().await?);
        }
        let (mut at, mut b) = (from, vec![0; PIECE]);
        while at < to {
            let n = f.read(&mut b[..PIECE.min((to - at) as usize)]).await?;
            if n == 0 {
                bail!("the app has become shorter");
            }
            send(c, &b[..n]).await?;
            at += n as u64;
            // The last of it is still on its way.
            self.counts.bytes.store(at.min(self.total - 1), SeqCst);
        }
        // What was sent waits in between, on a slow network for long. The other side hangs up once it has it all.
        c.shutdown().await?;
        while timeout(LAST, c.read(&mut b)).await?? > 0 {}
        if to == self.total {
            self.counts.bytes.store(to, SeqCst);
            self.counts.done.fetch_add(1, SeqCst);
        }
        Ok(())
    }

    fn page(&self, a: &Asked) -> String {
        // The first one is what they like best.
        let language = words::nearest(a.language.split([',', ';']).next().unwrap_or_default().trim());
        let w = &words::words(language);
        let safe = |t: String| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
        let from = safe(also!("From {}", w, self.name));
        let what = safe(also!("Your phones and computers as one: files, messages, calls, music and screens go wherever you are. Free, and without an account.", w));
        let mut rest = String::new();
        // An iPad says that it is a Mac.
        if ["iPhone", "iPad", "Macintosh", "Windows NT", "X11", "OpenHarmony"].iter().any(|k| a.agent.contains(k)) {
            rest += &format!("<p>{}</p>", safe(also!("What is here is the app for Android. This device needs another one.", w)));
            rest += "<p><a href=\"https://github.com/Tnsor-Labs/wunoo\">github.com/Tnsor-Labs/wunoo</a></p>";
        } else {
            let size = format!("{:.0} MB", (self.total as f64 / 1e6).max(1.0));
            rest += &format!("<a class=get href=\"/{}/wunoo.apk\">{}<small>{}</small></a>", self.word, safe(also!("Get Wunoo", w)), size);
            rest += &format!("<p class=low>{} {}</p><ol>", safe(also!("It comes from the device beside you and uses no mobile data.", w)), safe(also!("For phones and tablets with Android 11 or newer.", w)));
            for step in [
                also!("Open the file when it is here.", w),
                also!("If your phone asks, let this browser install apps.", w),
                also!("Open Wunoo, and pair it with your other devices.", w),
            ] {
                rest += &format!("<li>{}</li>", safe(step));
            }
            rest += &format!("</ol><p class=low>{}</p>", safe(also!("Your phone may warn you, as this does not come from a store. Go on only if you know who gives it to you.", w)));
        }
        include_str!("give.html").replace("{language}", language).replace("{logo}", include_str!("../../../assets/wunoo.svg")).replace("{from}", &from).replace("{what}", &what).replace("{rest}", &rest)
    }
}

const ALWAYS: &str = "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n";

async fn send(c: &mut TcpStream, b: &[u8]) -> Result<()> {
    Ok(timeout(PATIENCE, c.write_all(b)).await??)
}

async fn say_no(c: &mut TcpStream, why: &str) -> Result<()> {
    send(c, format!("HTTP/1.1 {why}\r\nContent-Length: 0\r\n{ALWAYS}\r\n").as_bytes()).await?;
    Ok(c.shutdown().await?)
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpStream,
    };

    use super::*;
    use crate::node::{Event, EventSink, NodeConfig};

    struct Deaf;
    impl EventSink for Deaf {
        fn on_event(&self, _: Event) {}
    }

    fn ask(port: u16, path: &str, more: &str) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        // In two pieces, as that can be.
        write!(c, "GET {path} HTTP/1.1\r\nHost: x\r\n").unwrap();
        std::thread::sleep(Duration::from_millis(30));
        write!(c, "{more}\r\n").unwrap();
        let mut b = vec![];
        c.read_to_end(&mut b).unwrap();
        let end = b.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        (String::from_utf8(b[..end].to_vec()).unwrap(), b[end..].to_vec())
    }

    #[test]
    fn a_browser_gets_the_app_from_here() {
        let dir = std::env::temp_dir().join(format!("wunoo-give-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let app: Vec<u8> = (0..300_001u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        std::fs::write(dir.join("a.apk"), &app).unwrap();
        let node = Node::start(
            NodeConfig {
                kind: crate::proto::DeviceKind::Phone, os: "test".into(), on_battery: false, camera: false, microphone: false, along: false,
                data_dir: dir.join("data").display().to_string(), download_dir: dir.display().to_string(), name: "Ana's <phone>".into(),
                port: 0, discovery: false,
            },
            Arc::new(Deaf),
        )
        .unwrap();
        assert!(node.give_app(dir.join("none").display().to_string()).is_err());
        let g = node.give_app(dir.join("a.apk").display().to_string()).unwrap();
        let (port, word) = (g.port, format!("/{}", g.shop.word));

        let (top, page) = ask(port, &word, "Accept-Language: pt-MZ,pt;q=0.9,en;q=0.8\r\nUser-Agent: Mozilla/5.0 (Linux; Android 14)\r\n");
        let page = String::from_utf8(page).unwrap();
        assert!(top.starts_with("HTTP/1.1 200 ") && top.contains(&format!("Content-Length: {}\r\n", page.len())));
        assert!(page.contains("lang=\"pt\"") && page.contains("Ana's &lt;phone&gt;") && page.contains(&format!("href=\"{word}/wunoo.apk\"")));
        assert!(!page.contains("{rest}") && !page.contains("Get Wunoo"), "{page}");
        let (_, page) = ask(port, &word, "User-Agent: Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)\r\n");
        assert!(!String::from_utf8(page).unwrap().contains("wunoo.apk"));

        let (top, all) = ask(port, &format!("{word}/wunoo.apk"), "");
        assert!(top.contains("vnd.android.package-archive") && all == app);
        // The second half, as the network was gone for a moment.
        let (top, half) = ask(port, &format!("{word}/wunoo.apk"), "Range: bytes=150000-\r\n");
        assert!(top.starts_with("HTTP/1.1 206 ") && top.contains("Content-Range: bytes 150000-300000/300001") && half == app[150_000..]);
        let (_, some) = ask(port, &format!("{word}/wunoo.apk"), "Range: bytes=10-19\r\n");
        assert_eq!(some, app[10..20]);
        assert!(ask(port, &format!("{word}/wunoo.apk"), "Range: bytes=300001-\r\n").0.contains(" 416 "));

        for other in ["/", "/wunoo.apk", &format!("{word}/../a.apk"), &format!("{word}x"), "/favicon.ico"] {
            assert!(ask(port, other, "").0.contains(" 404 "), "{other}");
        }
        // It is told only once the other side has hung up.
        for _ in 0..100 {
            if g.taken().done == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(g.taken(), Taken { opened: 2, done: 2, bytes: 20, total: 300_001 });
        g.stop();
        std::thread::sleep(Duration::from_millis(200));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_questions_of_browsers_are_read() {
        assert_eq!(read("POST / HTTP/1.1\r\n\r\n"), None);
        assert_eq!(read(""), None);
        let a = read("HEAD /a?b=c HTTP/1.1\r\nRANGE:bytes=5-9\r\nuser-agent: x\r\n\r\n").unwrap();
        assert_eq!(a, Asked { head: true, path: "/a".into(), agent: "x".into(), range: Some((5, Some(9))), ..Default::default() });
        // What is not understood is left out, and all of it comes.
        assert_eq!(read("GET / HTTP/1.1\r\nRange: bytes=-5\r\n\r\n").unwrap().range, None);
    }
}
