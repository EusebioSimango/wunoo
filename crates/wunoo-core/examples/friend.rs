//! A device without a face, to try an app with: it pairs, and does in turn what it is told.
//!
//!     friend DIR [WHAT...]    prints a link to pair with, waits until somebody has, and then does each of
//!                             file, music, ring, quiet, link, text, look, wait. Others on the network
//!                             only see it with FRIEND_IS_SEEN=1
use std::{
    path::Path,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use wunoo_core::{DeviceKind, Event, EventSink, Handoff, Msg, Node, NodeConfig, Player, TransferState, transfer::sources_from_paths};

struct Sink(Mutex<mpsc::Sender<Event>>);
impl EventSink for Sink {
    fn on_event(&self, e: Event) {
        let _ = self.0.lock().unwrap().send(e);
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("where to keep what it has");
    let (tx, events) = mpsc::channel();
    let node = Node::start(
        NodeConfig {
            data_dir: format!("{dir}/data"), download_dir: format!("{dir}/gets"), name: "Friend".into(), kind: DeviceKind::Laptop,
            os: "test".into(), port: 0, discovery: std::env::var_os("FRIEND_IS_SEEN").is_some(), on_battery: false, camera: false, microphone: false, along: false,
        },
        Arc::new(Sink(Mutex::new(tx))),
    )
    .unwrap();
    println!("{}&a=127.0.0.1:{}", node.create_pair_link(), node.port());
    let wait = |what: &str, f: &mut dyn FnMut(&Event) -> bool| {
        let end = Instant::now() + Duration::from_secs(180);
        while let Ok(e) = events.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if f(&e) {
                return println!("ok: {what}");
            }
        }
        eprintln!("not in time: {what}");
        std::process::exit(1);
    };
    let mut peer = String::new();
    wait("connected", &mut |e| if let Event::Connected { peer: p } = e { peer.clone_from(p); true } else { false });
    let who = node.peers().into_iter().find(|p| p.id == peer).unwrap();
    println!("it is {:?}, a {:?} with {:?}", who.name, who.kind, who.os);
    let say = |m: Msg| node.send(peer.clone(), m);
    for what in args {
        match what.as_str() {
            "file" => {
                let file = Path::new(&dir).join("a file, with ä and 👍.bin");
                std::fs::write(&file, (0..20_000_000u32).map(|i| (i ^ (i >> 9)) as u8).collect::<Vec<_>>()).unwrap();
                node.send_files(peer.clone(), sources_from_paths(&[file]).unwrap()).unwrap();
                wait("the file is there", &mut |e| matches!(e, Event::Transfer { update } if update.state == TransferState::Done));
            }
            "music" => {
                let p = Player {
                    id: "1".into(), app: "Player".into(), title: "Slow tide".into(), artist: "Marta".into(), playing: true, position_ms: Some(83_000),
                    duration_ms: Some(254_000), can_seek: true, can_next: true, can_previous: true, ..Default::default()
                };
                assert!(say(Msg::Media { players: vec![p] }) && say(Msg::Volume { percent: 40 }));
            }
            "ring" | "quiet" => assert!(say(Msg::Ring { on: what == "ring" })),
            "text" => assert!(say(Msg::Clipboard { text: "copied by a friend".into() })),
            "link" => {
                let item = Handoff { id: "1".into(), url: "https://example.org/".into(), title: "An example".into(), waits: true, ..Default::default() };
                assert!(say(Msg::Handoff { item }));
            }
            // Nobody may, unless it was allowed there.
            "look" => {
                assert!(say(Msg::FolderAsk { path: String::new(), find: String::new() }));
                wait("no look into its files", &mut |e| matches!(e, Event::Message { msg: Msg::Folder { allowed: false, .. }, .. }));
            }
            _ => std::thread::sleep(Duration::from_secs(5)),
        }
        println!("done: {what}");
    }
    node.shutdown();
}
