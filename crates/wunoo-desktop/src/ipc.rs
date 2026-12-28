//! Local socket used by the command line and the browser extension. It lives in the
//! user's private runtime directory, so only this user can reach it.
//!
//! One JSON value per line. `{"browser": true}` turns a connection into the
//! browser's two-way channel; anything else is one [`Request`] and one response.

use std::{os::unix::fs::PermissionsExt, path::PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{mpsc, oneshot},
};

use crate::{app::Input, system::reach::Side, settings::socket_path};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Show,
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
    Quit,
}

pub type Reply = oneshot::Sender<Result<Value, String>>;

/// Fails if another instance is running.
pub async fn serve(tx: mpsc::UnboundedSender<Input>) -> Result<()> {
    let path = socket_path();
    if UnixStream::connect(&path).await.is_ok() {
        bail!("Wunoo is already running");
    }
    let _ = std::fs::remove_file(&path);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let listener = UnixListener::bind(&path).with_context(|| format!("cannot listen on {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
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

async fn client(s: UnixStream, tx: mpsc::UnboundedSender<Input>) -> Result<()> {
    let (r, mut w) = s.into_split();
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
    Ok(())
}

pub async fn request(q: &Request) -> Result<Value> {
    let mut s = UnixStream::connect(socket_path()).await.context("Wunoo is not running")?;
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
    let mut s = UnixStream::connect(socket_path()).await.context("Wunoo is not running")?;
    s.write_all(b"{\"browser\":true}\n").await?;
    let (r, mut w) = s.into_split();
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
