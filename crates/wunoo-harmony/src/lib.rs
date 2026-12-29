//! What the app for HarmonyOS calls. Both sides speak JSON: the messages of the core have names for all
//! that is in them anyway, and so nothing has to be written twice when there is a new one. Pictures are
//! text in it, as in `data:` addresses.

use std::{io, sync::Arc};

use anyhow::{Context, Result};
use data_encoding::BASE64;
use serde::{Deserialize, Serialize};
use serde_json::{Serializer, Value, json, ser::Formatter};
use wunoo_core::{
    handoff::{is_safe_to_open, link_at_position},
    DeviceKind, Event, EventSink, FileSource, Msg, Node, NodeConfig, Peer, PeerStatus, TransferState, TransferUpdate,
    Handoff,
};

#[cfg(target_env = "ohos")]
mod napi;

/// Bytes as text, and not as a list of numbers, which would be four times as long.
struct Short;

impl Formatter for Short {
    fn write_byte_array<W: ?Sized + io::Write>(&mut self, to: &mut W, bytes: &[u8]) -> io::Result<()> {
        write!(to, "\"{}\"", BASE64.encode(bytes))
    }
}

fn written(it: &impl Serialize) -> Result<String> {
    let mut out = vec![];
    it.serialize(&mut Serializer::with_formatter(&mut out, Short))?;
    Ok(String::from_utf8(out)?)
}

fn peer(p: &Peer) -> Value {
    let status = match p.status {
        PeerStatus::Connected => "connected",
        PeerStatus::Offline => "offline",
        PeerStatus::Nearby => "nearby",
    };
    json!({
        "id": p.id, "name": p.name, "kind": p.kind, "os": p.os, "status": status, "battery": p.battery,
        "charging": p.charging, "camera": p.camera, "microphone": p.microphone, "bluetooth": p.bluetooth,
    })
}

fn transfer(t: &TransferUpdate) -> Value {
    let state = match t.state {
        TransferState::Waiting => "waiting",
        TransferState::Active => "active",
        TransferState::Paused => "paused",
        TransferState::Done => "done",
        TransferState::Cancelled => "cancelled",
        TransferState::Failed => "failed",
    };
    json!({
        "e": "transfer", "id": t.id, "peer": t.peer, "outgoing": t.direction == wunoo_core::Direction::Outgoing, "state": state,
        "title": t.title, "count": t.file_count, "total": t.total_bytes, "done": t.done_bytes, "saved": t.saved, "error": t.error,
    })
}

/// `e` says what it is.
fn told(e: &Event) -> Result<String> {
    #[derive(Serialize)]
    struct Said<'a> {
        e: &'static str,
        peer: &'a str,
        msg: &'a Msg,
    }
    written(&match e {
        // Pictures are in here only, so it does not go through a `Value`, which knows no bytes.
        Event::Message { peer, msg } => return written(&Said { e: "message", peer, msg }),
        Event::Peers { peers } => json!({ "e": "peers", "peers": peers.iter().map(peer).collect::<Vec<_>>() }),
        Event::Connected { peer } => json!({ "e": "connected", "peer": peer }),
        Event::Disconnected { peer } => json!({ "e": "disconnected", "peer": peer }),
        Event::PairCode { peer, name, code } => json!({ "e": "pair_code", "peer": peer, "name": name, "code": code }),
        Event::PairFinished { peer, name, ok, reason } => json!({ "e": "pair_finished", "peer": peer, "name": name, "ok": ok, "reason": reason }),
        Event::Joined { peer, name, through } => json!({ "e": "joined", "peer": peer, "name": name, "through": through }),
        Event::Transfer { update } => transfer(update),
    })
}

struct Sink<F>(F);

impl<F: Fn(String) + Send + Sync> EventSink for Sink<F> {
    fn on_event(&self, event: Event) {
        if let Ok(s) = told(&event) {
            (self.0)(s);
        }
    }
}

#[derive(Deserialize)]
struct Config {
    data_dir: String,
    download_dir: String,
    name: String,
    kind: DeviceKind,
    os: String,
    #[serde(default)]
    port: u16,
}

/// Starts the core. `on` hears of all that happens, from threads of the core.
pub fn start(config: &str, on: impl Fn(String) + Send + Sync + 'static) -> Result<Arc<Node>> {
    let c: Config = serde_json::from_str(config).context("this is no configuration")?;
    let cfg = NodeConfig {
        data_dir: c.data_dir, download_dir: c.download_dir, name: c.name, kind: c.kind, os: c.os, port: c.port,
        discovery: true, on_battery: true, camera: false, microphone: false,
    };
    Ok(Node::start(cfg, Arc::new(Sink(on)))?)
}

#[derive(Deserialize)]
struct File {
    name: String,
    size: u64,
    /// Either is given: HarmonyOS lends what somebody has picked as an open file.
    path: Option<String>,
    fd: Option<i32>,
}

/// All that can be asked of it, by the name in `do`.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
enum Ask {
    Id,
    Link,
    CloseLink,
    /// A link, or an address on this network.
    PairWith { text: String },
    Pair { peer: String },
    Confirm { peer: String, matches: bool },
    Unpair { peer: String },
    Send { peer: String, msg: Msg },
    SendFiles { peer: String, files: Vec<File> },
    Cancel { id: String },
    SetName { name: String },
    /// What opens it at the right place, or `null` if nobody should open it.
    Open { item: Handoff },
    /// Another network, or the app is in front again.
    Awake,
}

/// Does it, and answers in JSON: `null` where there is nothing to say.
pub fn ask(node: &Node, what: &str) -> Result<String> {
    let answer = match serde_json::from_str(what).context("nobody understands this")? {
        Ask::Id => json!(node.id()),
        Ask::Link => json!(node.create_pair_link()),
        Ask::CloseLink => json!(node.close_pair_link()),
        Ask::PairWith { text } if text.trim().starts_with("wunoo:") => json!(node.pair_with_link(text.trim().to_owned())?),
        Ask::PairWith { text } => json!(node.pair_address(text.trim().to_owned())?),
        Ask::Pair { peer } => json!(node.pair(peer)),
        Ask::Confirm { peer, matches } => json!(node.pair_confirm(peer, matches)),
        Ask::Unpair { peer } => json!(node.unpair(peer)),
        Ask::Send { peer, msg } => json!(node.send(peer, msg)),
        Ask::SendFiles { peer, files } => {
            let files = files.into_iter().map(|f| FileSource { name: f.name, size: f.size, path: f.path, fd: f.fd }).collect();
            json!(node.send_files(peer, files)?)
        }
        Ask::Cancel { id } => json!(node.cancel_transfer(id)),
        Ask::SetName { name } => json!(node.set_name(name)),
        Ask::Open { item } => json!(is_safe_to_open(&item.url).then(|| link_at_position(&item))),
        Ask::Awake => {
            node.network_changed();
            json!(node.reconnect())
        }
    };
    Ok(answer.to_string())
}
