//! Real nodes talking over real sockets on loopback.

use std::{
    fs,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use tempfile::TempDir;
use wunoo_core::{
    DeviceKind, Event, EventSink, Msg, Node, NodeConfig, PeerStatus, TransferState,
    TransferUpdate, transfer::sources_from_paths,
};

struct Sink(parking_lot::Mutex<mpsc::Sender<Event>>);
impl EventSink for Sink {
    fn on_event(&self, e: Event) {
        let _ = self.0.lock().send(e);
    }
}

struct Dev {
    node: Arc<Node>,
    events: mpsc::Receiver<Event>,
    dir: Arc<TempDir>,
    name: String,
}

const WAIT: Duration = Duration::from_secs(20);

impl Dev {
    fn new(name: &str) -> Self {
        Self::at(name, Arc::new(tempfile::tempdir().unwrap()), 0)
    }

    fn at(name: &str, dir: Arc<TempDir>, port: u16) -> Self {
        let (tx, events) = mpsc::channel();
        let p = |s: &str| dir.path().join(s).display().to_string();
        // An ephemeral port by default, so that tests can run in parallel.
        let port = if port == 0 {
            std::net::UdpSocket::bind("[::]:0").unwrap().local_addr().unwrap().port()
        } else {
            port
        };
        let cfg = NodeConfig {
            data_dir: p("data"),
            download_dir: p("downloads"),
            name: name.into(),
            kind: DeviceKind::Desktop,
            os: "test".into(),
            port,
            discovery: false,
            on_battery: false,
        };
        let node = Node::start(cfg, Arc::new(Sink(parking_lot::Mutex::new(tx)))).unwrap();
        Self { node, events, dir, name: name.into() }
    }

    fn wait<T>(&self, what: &str, mut f: impl FnMut(Event) -> Option<T>) -> T {
        let end = Instant::now() + WAIT;
        while let Ok(e) = self.events.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if let Some(t) = f(e) {
                return t;
            }
        }
        panic!("{}: timed out waiting for {what}", self.name);
    }

    fn wait_connected(&self) {
        self.wait("connection", |e| matches!(e, Event::Connected { .. }).then_some(()))
    }

    fn wait_transfer(&self, want: TransferState) -> TransferUpdate {
        self.wait(&format!("transfer to be {want:?}"), |e| match e {
            Event::Transfer { update } if update.state == want => Some(update),
            Event::Transfer { update } if update.state == TransferState::Failed => {
                panic!("transfer failed: {:?}", update.error)
            }
            _ => None,
        })
    }

    fn addr(&self) -> String {
        format!("127.0.0.1:{}", self.node.port())
    }

    fn link(&self) -> String {
        format!("{}&a={}", self.node.create_pair_link(), self.addr())
    }
}

fn paired() -> (Dev, Dev) {
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    b.node.pair_with_link(a.link()).unwrap();
    a.wait_connected();
    b.wait_connected();
    (a, b)
}

fn finished(d: &Dev) -> (bool, String) {
    d.wait("pairing to finish", |e| match e {
        Event::PairFinished { ok, reason, .. } => Some((ok, reason)),
        _ => None,
    })
}

#[test]
fn scanning_a_link_pairs_both_ways() {
    let (a, b) = paired();
    assert_eq!(a.node.peers()[0].name, "phone");
    assert_eq!(b.node.peers()[0].name, "laptop");
    assert_eq!(b.node.peers()[0].status, PeerStatus::Connected);
    assert!(a.node.send(b.node.id(), Msg::Clipboard { text: "olá".into() }));
    let text = b.wait("clipboard", |e| match e {
        Event::Message { msg: Msg::Clipboard { text }, .. } => Some(text),
        _ => None,
    });
    assert_eq!(text, "olá");
}

#[test]
fn a_link_works_once() {
    let (a, b, c) = (Dev::new("a"), Dev::new("b"), Dev::new("c"));
    let link = a.link();
    b.node.pair_with_link(link.clone()).unwrap();
    assert!(finished(&b).0);
    c.node.pair_with_link(link).unwrap();
    let (ok, reason) = finished(&c);
    assert!(!ok, "{reason}");
    assert_eq!(a.node.peers().len(), 1);
}

#[test]
fn a_link_refuses_an_impostor() {
    let (a, impostor, b) = (Dev::new("a"), Dev::new("impostor"), Dev::new("b"));
    // The real device's link, but the address leads to somebody else.
    let link = a.node.create_pair_link();
    let (head, tail) = link.split_once("&a=").unwrap();
    let name = &tail[tail.find("&n=").unwrap()..];
    let redirected = format!("{head}&a={}{name}", impostor.addr());
    b.node.pair_with_link(redirected).unwrap();
    assert!(!finished(&b).0);
    assert!(b.node.peers().is_empty());
}

#[test]
fn comparing_codes_pairs_only_if_both_agree() {
    let code = |d: &Dev| {
        d.wait("code", |e| match e {
            Event::PairCode { peer, code, .. } => Some((peer, code)),
            _ => None,
        })
    };
    let (a, b) = (Dev::new("a"), Dev::new("b"));
    a.node.pair_address(b.addr()).unwrap();
    let ((pa, ca), (pb, cb)) = (code(&a), code(&b));
    assert_eq!(ca, cb);
    a.node.pair_confirm(pa, true);
    std::thread::sleep(Duration::from_millis(200));
    assert!(a.node.peers().iter().all(|p| p.status != PeerStatus::Connected));
    b.node.pair_confirm(pb, true);
    assert!(finished(&a).0 && finished(&b).0);

    let (a, b) = (Dev::new("a"), Dev::new("b"));
    a.node.pair_address(b.addr()).unwrap();
    let ((pa, _), (pb, _)) = (code(&a), code(&b));
    a.node.pair_confirm(pa, true);
    b.node.pair_confirm(pb, false);
    assert!(!finished(&a).0);
    assert!(a.node.peers().is_empty() && b.node.peers().is_empty());
}

#[test]
fn strangers_cannot_send_messages() {
    let (a, b) = (Dev::new("a"), Dev::new("b"));
    a.node.pair_address(b.addr()).unwrap();
    b.wait("code", |e| matches!(e, Event::PairCode { .. }).then_some(()));
    assert!(!a.node.send(b.node.id(), Msg::Ring { on: true }));
    assert!(b.node.peers().is_empty());
}

#[test]
fn unpairing_is_mutual() {
    let (a, b) = paired();
    a.node.unpair(b.node.id());
    b.wait("disconnect", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
    assert!(a.node.peers().is_empty());
    assert!(b.node.peers().is_empty());
}

#[test]
fn files_and_folders_arrive_intact() {
    let (a, b) = paired();
    let src = a.dir.path().join("trip");
    fs::create_dir_all(src.join("day 1")).unwrap();
    let big: Vec<u8> = (0..20_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    fs::write(src.join("video.mp4"), &big).unwrap();
    fs::write(src.join("day 1/note.txt"), "hello").unwrap();
    fs::write(src.join("empty"), "").unwrap();
    let files = sources_from_paths(&[src]).unwrap();
    assert_eq!(files.len(), 3);

    for expected in ["trip", "trip (1)"] {
        a.node.send_files(b.node.id(), files.clone()).unwrap();
        let u = b.wait_transfer(TransferState::Done);
        assert_eq!((u.title.as_str(), u.file_count, u.saved.len()), ("trip", 3, 3));
        a.wait_transfer(TransferState::Done);
        let got = b.dir.path().join("downloads").join(expected);
        assert!(fs::read(got.join("video.mp4")).unwrap() == big);
        assert_eq!(fs::read(got.join("day 1/note.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(got.join("empty")).unwrap(), b"");
    }
}

#[test]
fn an_interrupted_transfer_resumes_where_it_stopped() {
    let (a, b) = paired();
    let f = a.dir.path().join("large.bin");
    let data: Vec<u8> = (0..300_000_000u32).map(|i| (i ^ (i >> 11)) as u8).collect();
    fs::write(&f, &data).unwrap();
    a.node.send_files(b.node.id(), sources_from_paths(&[f]).unwrap()).unwrap();

    b.wait("some progress", |e| match e {
        Event::Transfer { update } if update.done_bytes > 20_000_000 => Some(()),
        _ => None,
    });
    b.node.network_changed();
    b.wait_transfer(TransferState::Paused);
    let resumed = b.wait_transfer(TransferState::Active);
    assert!(resumed.done_bytes > 10_000_000, "restarted from {}", resumed.done_bytes);
    let u = b.wait_transfer(TransferState::Done);
    a.wait_transfer(TransferState::Done);
    assert!(fs::read(&u.saved[0]).unwrap() == data);
}

#[test]
fn files_sent_to_an_offline_device_wait_for_it() {
    let (a, b) = paired();
    let (id, port, dir) = (b.node.id(), b.node.port(), b.dir.clone());
    b.node.shutdown();
    drop(b);
    a.wait("disconnect", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
    let f = a.dir.path().join("later.txt");
    fs::write(&f, "patience").unwrap();
    a.node.send_files(id.clone(), sources_from_paths(&[f]).unwrap()).unwrap();
    a.wait_transfer(TransferState::Waiting);

    let b = Dev::at("phone", dir, port);
    assert_eq!(b.node.id(), id);
    let u = b.wait_transfer(TransferState::Done);
    assert_eq!(fs::read(&u.saved[0]).unwrap(), b"patience");
}

#[test]
fn cancelling_stops_both_sides_and_leaves_nothing_behind() {
    let (a, b) = paired();
    let f = a.dir.path().join("large.bin");
    fs::write(&f, vec![7u8; 400_000_000]).unwrap();
    let id = a.node.send_files(b.node.id(), sources_from_paths(&[f]).unwrap()).unwrap();
    b.wait_transfer(TransferState::Active);
    b.node.cancel_transfer(id);
    a.wait_transfer(TransferState::Cancelled);
    b.wait_transfer(TransferState::Cancelled);
    std::thread::sleep(Duration::from_millis(300));
    let left = fs::read_dir(b.dir.path().join("downloads/.wunoo-partial")).unwrap().count();
    assert_eq!(left, 0);
}

/// `cargo test --release -- --ignored throughput --nocapture`
#[test]
#[ignore]
fn throughput() {
    tracing_subscriber::fmt().with_env_filter("wunoo_core=debug").init();
    let (a, b) = paired();
    let f = a.dir.path().join("big");
    fs::write(&f, vec![1u8; 1 << 30]).unwrap();
    let t = Instant::now();
    a.node.send_files(b.node.id(), sources_from_paths(&[f]).unwrap()).unwrap();
    b.wait_transfer(TransferState::Done);
    println!("1 GiB in {:?}", t.elapsed());
}
