//! Local socket used by the command line and the browser extension. It lives in the
//! user's private runtime directory, so only this user can reach it. On Windows it is a pipe,
//! which only takes something from the user who made it.
//!
//! One JSON value per line. `{"browser": true}` turns a connection into the
//! browser's two-way channel; anything else is one [`Request`] and one response.

use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
};

use crate::{app::Input, side::Side};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Show,
    Type,
    Status,
    Send { paths: Vec<PathBuf>, to: Option<String> },
    Open { url: String, to: Option<String> },
    Continue { player: Option<String>, to: Option<String> },
    Take { player: Option<String>, from: Option<String>, to: Option<String> },
    Pair { target: Option<String> },
    Confirm { yes: bool },
    Unpair { device: String },
    Reply { chat: String, text: String },
    Sms { number: String, text: String },
    Call { number: String },
    Answer,
    Hangup,
    Photo { name: Option<String> },
    Ls { path: Option<String>, on: Option<String> },
    Find { name: String, path: Option<String>, on: Option<String> },
    Get { path: String, on: Option<String> },
    Share { dir: Option<PathBuf>, #[serde(default)] changes: bool },
    Folders { device: Option<String>, off: bool },
    Keep { device: Option<String>, off: bool },
    Microphone { device: Option<String>, off: bool },
    Allow { name: Option<String>, command: Option<String>, no: bool },
    Volume { percent: u8, on: Option<String> },
    Everywhere { on: Option<String>, off: bool },
    Talk { back: bool },
    Mute,
    Contacts { query: String },
    Media { action: String, on: Option<String> },
    Copy { text: String, to: Option<String> },
    Ring { device: Option<String>, off: bool },
    Do { what: String, on: Option<String> },
    See { device: Option<String>, camera: bool },
    Beside { side: Option<Side>, device: Option<String> },
    Camera { off: bool },
    Display { stop: bool },
    Screen { to: Option<String>, call: bool, stop: bool },
    Monitor { device: Option<String> },
    Quit,
}

pub type Reply = oneshot::Sender<Result<Value, String>>;

/// Who comes in, and how to get there.
#[cfg(unix)]
mod way {
    use std::{io, os::unix::fs::PermissionsExt};

    use anyhow::{Context, Result};
    use tokio::net::{UnixListener, UnixStream};

    use crate::settings::socket_path;

    pub struct Door(UnixListener);

    impl Door {
        pub fn open() -> Result<Self> {
            let path = socket_path();
            let _ = std::fs::remove_file(&path);
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            let l = UnixListener::bind(&path).with_context(|| format!("cannot listen on {}", path.display()))?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            Ok(Self(l))
        }

        pub async fn next(&mut self) -> io::Result<UnixStream> {
            Ok(self.0.accept().await?.0)
        }
    }

    pub async fn connect() -> io::Result<UnixStream> {
        UnixStream::connect(socket_path()).await
    }
}

#[cfg(windows)]
mod way {
    use std::{io, time::Duration};

    use anyhow::{Context, Result};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};

    use crate::settings::socket_path;

    /// All ends of the pipe have somebody by now.
    const BUSY: i32 = 231;

    /// The end for whoever comes next.
    pub struct Door(NamedPipeServer);

    impl Door {
        pub fn open() -> Result<Self> {
            // Nobody else may have made it before, to hear what is meant for this one.
            Ok(Self(ServerOptions::new().first_pipe_instance(true).create(socket_path()).context("cannot listen")?))
        }

        pub async fn next(&mut self) -> io::Result<NamedPipeServer> {
            let came = self.0.connect().await;
            // Also if somebody has left before that: this end is used up.
            let s = std::mem::replace(&mut self.0, ServerOptions::new().create(socket_path())?);
            came.map(|()| s)
        }
    }

    pub async fn connect() -> io::Result<NamedPipeClient> {
        crate::system::driver::let_others_to_the_front();
        for _ in 0..50 {
            match ClientOptions::new().open(socket_path()) {
                Err(e) if e.raw_os_error() == Some(BUSY) => tokio::time::sleep(Duration::from_millis(20)).await,
                r => return r,
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}

/// Fails if another instance is running.
pub async fn serve(tx: mpsc::UnboundedSender<Input>) -> Result<()> {
    if way::connect().await.is_ok() {
        bail!("Wunoo is already running");
    }
    let mut door = way::Door::open()?;
    tokio::spawn(async move {
        loop {
            let s = match door.next().await {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("somebody could not come in: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                if let Err(e) = client(s, tx).await {
                    tracing::debug!("local client: {e:#}");
                }
            });
        }
    });
    Ok(())
}

async fn client(s: impl AsyncRead + AsyncWrite + Send + 'static, tx: mpsc::UnboundedSender<Input>) -> Result<()> {
    let (r, mut w) = tokio::io::split(s);
    let mut lines = BufReader::new(r).lines();
    let Some(first) = lines.next_line().await? else { return Ok(()) };
    let first: Value = serde_json::from_str(&first)?;

    if first["browser"] == true {
        let (out, mut out_rx) = mpsc::unbounded_channel::<Value>();
        let gone = out.clone();
        tx.send(Input::BrowserUp(out))?;
        let writer = tokio::spawn(async move {
            while let Some(v) = out_rx.recv().await {
                if w.write_all(format!("{v}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        while let Ok(Some(l)) = lines.next_line().await {
            match serde_json::from_str(&l) {
                Ok(m) => tx.send(Input::Browser(m))?,
                Err(e) => tracing::warn!("unexpected message from the browser: {e}"),
            }
        }
        writer.abort();
        tx.send(Input::BrowserDown(gone))?;
        return Ok(());
    }

    let (reply, answer) = oneshot::channel();
    let answer = match serde_json::from_value::<Request>(first) {
        Ok(q) => {
            tx.send(Input::Request(q, reply))?;
            answer.await.unwrap_or_else(|_| Err("Wunoo stopped".into()))
        }
        Err(e) => Err(e.to_string()),
    };
    let v = match answer {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "error": e }),
    };
    w.write_all(format!("{v}\n").as_bytes()).await?;
    // A pipe of Windows forgets what was not read yet once this end is gone.
    if cfg!(windows) {
        let _ = tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await;
    }
    Ok(())
}

pub async fn request(q: &Request) -> Result<Value> {
    let mut s = way::connect().await.context("Wunoo is not running")?;
    s.write_all(format!("{}\n", serde_json::to_string(q)?).as_bytes()).await?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).await?;
    // It may be gone before it can say so.
    if line.is_empty() && matches!(q, Request::Quit) {
        return Ok(Value::Null);
    }
    let mut v: Value = serde_json::from_str(&line).context("Wunoo stopped")?;
    match v["error"].as_str() {
        Some(e) => bail!("{e}"),
        None => Ok(v["ok"].take()),
    }
}

/// Runs as the browser's native messaging host: relays its length-prefixed JSON on
/// stdio to the socket, for as long as the browser keeps the pipe open.
pub async fn native_host() -> Result<()> {
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut s = way::connect().await.context("Wunoo is not running")?;
    s.write_all(b"{\"browser\":true}\n").await?;
    let (r, mut w) = tokio::io::split(s);
    let mut lines = BufReader::new(r).lines();
    let up = async {
        loop {
            let n = stdin.read_u32_le().await? as usize;
            if n > 4 << 20 {
                bail!("oversized message from the browser");
            }
            let mut b = vec![0; n];
            stdin.read_exact(&mut b).await?;
            // Re-encode: a raw newline inside the message would split it in two.
            let v: Value = serde_json::from_slice(&b)?;
            w.write_all(format!("{v}\n").as_bytes()).await?;
        }
    };
    let down = async {
        while let Some(l) = lines.next_line().await? {
            stdout.write_u32_le(l.len() as u32).await?;
            stdout.write_all(l.as_bytes()).await?;
            stdout.flush().await?;
        }
        anyhow::Ok(())
    };
    tokio::select! { r = up => r, r = down => r }
}
