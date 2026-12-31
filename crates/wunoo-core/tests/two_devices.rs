//! Real nodes talking over real sockets on loopback.

use std::{
    fs,
    net::{SocketAddr, UdpSocket},
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, mpsc},
    time::{Duration, Instant, UNIX_EPOCH},
};

use tempfile::TempDir;
use wunoo_core::{
    DeviceKind, Entry, Event, EventSink, FileSource, Keeper, Msg, Node, NodeConfig, Notification, PeerStatus, Picture, Player,
    PointerShape, TransferState, TransferUpdate, Unread, Viewer, Watched, Why, copied_place, transfer::sources_from_paths,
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

// Long, as a busy machine is slow. What hangs does so for ever.
const WAIT: Duration = Duration::from_secs(90);

/// `RUST_LOG=wunoo_core=debug` shows what went on.
fn logs() {
    let filter = tracing_subscriber::EnvFilter::from_default_env();
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_test_writer().try_init();
}

impl Dev {
    fn new(name: &str) -> Self {
        logs();
        Self::at(name, Arc::new(tempfile::tempdir().unwrap()), 0)
    }

    fn at(name: &str, dir: Arc<TempDir>, port: u16) -> Self {
        Self::like(name, dir, port, |_| {})
    }

    fn like(name: &str, dir: Arc<TempDir>, port: u16, change: impl FnOnce(&mut NodeConfig)) -> Self {
        let (tx, events) = mpsc::channel();
        let p = |s: &str| dir.path().join(s).display().to_string();
        // An ephemeral port by default, so that tests can run in parallel.
        let port = if port == 0 {
            UdpSocket::bind("[::]:0").unwrap().local_addr().unwrap().port()
        } else {
            port
        };
        let mut cfg = NodeConfig {
            data_dir: p("data"),
            download_dir: p("downloads"),
            name: name.into(),
            kind: DeviceKind::Desktop,
            os: "test".into(),
            port,
            discovery: false,
            on_battery: false,
            camera: name == "phone",
            microphone: name == "phone",
            along: true,
        };
        change(&mut cfg);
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
    // Says why not, if that is so.
    b.wait("connection", |e| match e {
        Event::Connected { .. } => Some(()),
        Event::PairFinished { ok: false, reason, .. } => panic!("they do not pair: {reason}"),
        _ => None,
    });
    a.wait_connected();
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
fn what_the_system_has_found_on_the_network_can_be_paired() {
    let (a, b) = (Dev::new("a"), Dev::new("b"));
    let near = |d: &Dev| d.node.peers().iter().filter(|p| p.status == PeerStatus::Nearby).map(|p| (p.name.clone(), p.kind)).collect::<Vec<_>>();
    // Itself, what is no device, and one that is nowhere.
    a.node.found(a.node.id(), "a".into(), "phone".into(), vec![a.addr()]);
    a.node.found("nonsense".into(), "c".into(), "phone".into(), vec![b.addr()]);
    a.node.found(b.node.id(), "b".into(), "phone".into(), vec!["nowhere".into()]);
    assert!(near(&a).is_empty());
    a.node.found(b.node.id(), "b".into(), "tablet".into(), vec!["nowhere".into(), b.addr()]);
    assert_eq!(near(&a), [("b".to_string(), DeviceKind::Tablet)]);
    a.node.lost(String::new());
    assert_eq!(near(&a).len(), 1);
    a.node.lost(b.node.id()[..20].to_string());
    assert!(near(&a).is_empty());
    a.node.found(b.node.id(), "b".into(), "tablet".into(), vec![b.addr()]);
    a.node.pair(b.node.id());
    for d in [&a, &b] {
        let peer = d.wait("code", |e| if let Event::PairCode { peer, .. } = e { Some(peer) } else { None });
        d.node.pair_confirm(peer, true);
    }
    assert!(finished(&a).0 && finished(&b).0);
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

/// The names a device has in its group, once there are as many as expected.
fn group(d: &Dev, n: usize, online: bool) -> Vec<String> {
    let end = Instant::now() + WAIT;
    loop {
        let all = d.node.peers();
        let ok = all.len() == n && (!online || all.iter().all(|p| p.status == PeerStatus::Connected));
        if ok || Instant::now() > end {
            let mut names: Vec<_> = all.into_iter().map(|p| p.name).collect();
            names.sort();
            assert!(ok, "{} has {names:?}, not {n} connected", d.name);
            return names;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_new_device_joins_all_the_others() {
    let (a, b) = paired();
    let c = Dev::new("tablet");
    // Paired with one of them only.
    c.node.pair_with_link(b.link()).unwrap();
    assert_eq!(group(&a, 2, true), ["phone", "tablet"]);
    assert_eq!(group(&b, 2, true), ["laptop", "tablet"]);
    assert_eq!(group(&c, 2, true), ["laptop", "phone"]);
    assert!(a.node.send(c.node.id(), Msg::Clipboard { text: "hi".into() }));
    c.wait("a message from the one it never met", |e| match e {
        Event::Message { peer, msg: Msg::Clipboard { .. } } if peer == a.node.id() => Some(()),
        _ => None,
    });

    // Removed on one, gone from all, and not brought back by anyone.
    a.node.unpair(c.node.id());
    assert_eq!(group(&a, 1, true), ["phone"]);
    assert_eq!(group(&b, 1, true), ["laptop"]);
    group(&c, 0, true);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((a.node.peers().len(), b.node.peers().len(), c.node.peers().len()), (1, 1, 0));

    // Pairing again is welcome everywhere.
    c.node.pair_with_link(a.link()).unwrap();
    assert_eq!(group(&b, 2, true), ["laptop", "tablet"]);
    assert_eq!(group(&c, 2, true), ["laptop", "phone"]);
}

#[test]
fn devices_paired_before_there_were_groups_find_each_other() {
    // Two pairs with one device in common, as older versions stored them.
    let (hub, b) = paired();
    let c = Dev::new("tablet");
    let names = [("laptop", &hub), ("phone", &b), ("tablet", &c)];
    let homes = names.map(|(n, d)| (n, d.dir.clone(), d.node.port(), d.node.id()));
    names.iter().for_each(|(_, d)| d.node.shutdown());
    // Frees their ports.
    drop((hub, b, c));
    let known = |ids: &[usize]| {
        let all = ids.iter().map(|i| {
            let (name, _, port, id) = &homes[*i];
            format!(r#""{id}": {{"name": "{name}", "kind": "desktop", "os": "", "addrs": ["127.0.0.1:{port}"]}}"#)
        });
        format!("{{{}}}", all.collect::<Vec<_>>().join(","))
    };
    for (i, knows) in [(0, known(&[1, 2])), (1, known(&[0])), (2, known(&[0]))] {
        let dir = homes[i].1.path().join("data");
        let file = fs::read_dir(&dir).unwrap().flatten().map(|f| f.path()).find(|f| f.ends_with("peers.json"));
        fs::write(file.unwrap_or(dir.join("peers.json")), knows).unwrap();
    }
    let again: Vec<_> = homes.iter().map(|(n, dir, port, _)| Dev::at(n, dir.clone(), *port)).collect();
    assert_eq!(group(&again[1], 2, true), ["laptop", "tablet"]);
    assert_eq!(group(&again[2], 2, true), ["laptop", "phone"]);
}

#[test]
fn a_device_that_was_away_hears_who_joined_and_left() {
    let (a, mut b) = paired();
    let c = Dev::new("tablet");
    c.node.pair_with_link(b.link()).unwrap();
    group(&a, 2, true);
    let (dir, port) = (b.dir.clone(), b.node.port());
    b.node.shutdown();
    a.node.unpair(c.node.id());
    let d = Dev::new("desktop");
    d.node.pair_with_link(a.link()).unwrap();
    group(&d, 2, false);
    b = Dev::at("phone", dir, port);
    assert_eq!(group(&b, 2, true), ["desktop", "laptop"]);
    assert_eq!(group(&d, 2, true), ["laptop", "phone"]);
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

/// Phones leave it to computers to keep a link warm. Between two of them, one has to.
#[test]
fn two_phones_do_not_lose_each_other_while_nothing_happens() {
    let phone = |name| {
        let dir = Arc::new(tempfile::tempdir().unwrap());
        Dev::like(name, dir, 0, |c| (c.kind, c.on_battery) = (DeviceKind::Phone, true))
    };
    let (a, b) = (phone("mine"), phone("the old one"));
    b.node.pair_with_link(a.link()).unwrap();
    a.wait_connected();
    b.wait_connected();
    // Now they know what the other one is.
    b.node.network_changed();
    a.wait_connected();
    b.wait_connected();
    for d in [&a, &b] {
        d.events.try_iter().for_each(drop);
    }
    std::thread::sleep(Duration::from_secs(28));
    for d in [&a, &b] {
        assert!(!d.events.try_iter().any(|e| matches!(e, Event::Disconnected { .. })), "{} lost the other one", d.name);
    }
}

/// Two devices that come back at the same moment call each other. Only one connection
/// stays, but what was said on the other one must not be lost.
#[test]
fn nothing_is_lost_when_both_call_at_once() {
    let (mut a, mut b) = paired();
    for round in 0..25 {
        let (pa, da, pb, db) = (a.node.port(), a.dir.clone(), b.node.port(), b.dir.clone());
        a.node.shutdown();
        b.node.shutdown();
        drop((a, b));
        (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| Dev::at("laptop", da, pa));
            let b = s.spawn(|| Dev::at("phone", db, pb));
            (a.join().unwrap(), b.join().unwrap())
        });
        let (ia, ib) = (a.node.id(), b.node.id());
        std::thread::scope(|s| {
            for (me, to) in [(&mut a, ib), (&mut b, ia)] {
                s.spawn(move || {
                    me.wait_connected();
                    assert!(me.node.send(to, Msg::Clipboard { text: format!("{round}") }));
                });
            }
        });
        for d in [&a, &b] {
            d.wait(&format!("message {round}"), |e| match e {
                Event::Message { msg: Msg::Clipboard { text }, .. } if text == format!("{round}") => Some(()),
                _ => None,
            });
        }
    }
}

/// Removing a device while it is connecting must not end with it being paired again.
#[test]
fn a_device_removed_while_it_connects_stays_removed() {
    for round in 0..12u64 {
        let (a, b) = paired();
        let (id, port, dir) = (b.node.id(), b.node.port(), b.dir.clone());
        b.node.shutdown();
        drop(b);
        a.wait("disconnect", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
        let b = Dev::at("phone", dir, port);
        std::thread::sleep(Duration::from_millis(round * 3));
        a.node.unpair(id);
        let end = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < end {
            assert!(a.node.peers().is_empty(), "it came back in round {round}");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(b);
    }
}

#[test]
fn one_that_was_forgotten_while_it_was_away_pairs_again_at_once() {
    for by_link in [true, false] {
        let (a, b) = paired();
        let (id, dir) = (a.node.id(), a.dir.clone());
        a.node.shutdown();
        drop(a);
        b.wait("it to be gone", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
        b.node.unpair(id);
        // It still believes that they are paired.
        let a = Dev::at("laptop", dir, 0);
        if by_link {
            a.node.pair_with_link(b.link()).unwrap();
        } else {
            b.node.pair_address(a.addr()).unwrap();
            for d in [&a, &b] {
                let peer = d.wait("a code", |e| match e { Event::PairCode { peer, .. } => Some(peer), _ => None });
                d.node.pair_confirm(peer, true);
            }
        }
        assert_eq!((finished(&a), finished(&b)), ((true, String::new()), (true, String::new())), "by link: {by_link}");
    }
}

/// One of them was told by a third device that they belong together, and the other one was not. It
/// may have been removed there, or have lost all it knew.
#[test]
fn one_that_was_introduced_to_somebody_who_does_not_know_it_can_be_paired_by_hand() {
    for by_link in [true, false] {
        let (a, b) = paired();
        let (dir, port) = (a.dir.clone(), a.node.port());
        a.node.shutdown();
        drop(a);
        b.wait("it to be gone", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
        let c = Dev::new("tablet");
        c.node.pair_with_link(b.link()).unwrap();
        assert_eq!(group(&c, 2, false), ["laptop", "phone"]);
        // From now on nobody can tell the first one who the new one is.
        b.node.shutdown();
        drop(b);
        let a = Dev::at("laptop", dir, port);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!((a.node.peers().len(), c.node.peers().len()), (1, 2), "nobody has forgotten anybody");
        if by_link {
            c.node.pair_with_link(a.link()).unwrap();
        } else {
            a.node.pair_address(c.addr()).unwrap();
            for d in [&a, &c] {
                let peer = d.wait("a code", |e| match e { Event::PairCode { peer, .. } => Some(peer), _ => None });
                d.node.pair_confirm(peer, true);
            }
        }
        assert_eq!((finished(&a), finished(&c)), ((true, String::new()), (true, String::new())), "by link: {by_link}");
        assert!(a.node.peers().iter().any(|p| p.name == "tablet" && p.status == PeerStatus::Connected));
    }
}

/// Stops a device as if its computer was switched off, and starts it again.
fn restarted(d: Dev) -> Dev {
    let (name, port, dir) = (d.name.clone(), d.node.port(), d.dir.clone());
    d.node.shutdown();
    drop(d);
    std::thread::sleep(Duration::from_millis(300));
    Dev::at(&name, dir, port)
}

fn halfway(d: &Dev, bytes: u64) {
    d.wait("some progress", |e| match e {
        Event::Transfer { update } if update.done_bytes > bytes => Some(()),
        _ => None,
    })
}

#[test]
fn a_transfer_goes_on_after_the_sender_restarts() {
    let (a, b) = paired();
    let f = a.dir.path().join("large.bin");
    let data: Vec<u8> = (0..300_000_000u32).map(|i| (i ^ (i >> 11)) as u8).collect();
    fs::write(&f, &data).unwrap();
    a.node.send_files(b.node.id(), sources_from_paths(&[f]).unwrap()).unwrap();
    halfway(&b, 20_000_000);
    let a = restarted(a);
    a.wait_transfer(TransferState::Waiting);
    let resumed = a.wait_transfer(TransferState::Active);
    assert!(resumed.done_bytes > 10_000_000, "restarted from {}", resumed.done_bytes);
    a.wait_transfer(TransferState::Done);
    let u = b.wait_transfer(TransferState::Done);
    assert!(fs::read(&u.saved[0]).unwrap() == data);
    // Nothing is left to send the next time.
    assert!(!a.dir.path().join("data/sending.json").exists());
}

#[test]
fn a_file_that_changed_meanwhile_starts_over() {
    let (a, b) = paired();
    let f = a.dir.path().join("large.bin");
    fs::write(&f, vec![1u8; 300_000_000]).unwrap();
    a.node.send_files(b.node.id(), sources_from_paths(std::slice::from_ref(&f)).unwrap()).unwrap();
    halfway(&b, 20_000_000);
    let (port, dir) = (a.node.port(), a.dir.clone());
    a.node.shutdown();
    drop(a);
    fs::write(&f, vec![2u8; 300_000_000]).unwrap();
    let a = Dev::at("laptop", dir, port);
    a.wait_transfer(TransferState::Done);
    let u = b.wait_transfer(TransferState::Done);
    assert!(fs::read(&u.saved[0]).unwrap().iter().all(|b| *b == 2));
}

#[test]
fn a_folder_arrives_once_even_if_the_receiver_restarts() {
    let (a, b) = paired();
    let d = a.dir.path().join("Trip");
    fs::create_dir(&d).unwrap();
    for i in 0..40 {
        fs::write(d.join(format!("{i:02}.bin")), vec![i as u8; 10_000_000]).unwrap();
    }
    a.node.send_files(b.node.id(), sources_from_paths(&[d]).unwrap()).unwrap();
    halfway(&b, 60_000_000);
    let b = restarted(b);
    // In order, so that most of what was sent is already usable.
    let there = fs::read_dir(b.dir.path().join("downloads/Trip")).unwrap().count();
    assert!(there >= 4, "only {there} files were finished");
    let resumed = b.wait_transfer(TransferState::Active);
    assert!(resumed.done_bytes > 40_000_000, "restarted from {}", resumed.done_bytes);
    let u = b.wait_transfer(TransferState::Done);
    a.wait_transfer(TransferState::Done);
    assert_eq!(u.saved.len(), 40);
    let got = b.dir.path().join("downloads");
    let top: Vec<_> = fs::read_dir(&got).unwrap().flatten().map(|e| e.file_name()).filter(|n| n != ".wunoo-partial").collect();
    assert_eq!(top, ["Trip"]);
    assert_eq!(fs::read_dir(got.join("Trip")).unwrap().count(), 40);
    for i in 0..40 {
        let f = fs::read(got.join(format!("Trip/{i:02}.bin"))).unwrap();
        assert!(f.len() == 10_000_000 && f.iter().all(|b| *b == i as u8), "{i} is wrong");
    }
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

/// A computer keeps whatever is taken on a phone from now on.
#[test]
fn new_photos_are_kept_once_and_in_a_folder_of_their_own() {
    let (computer, phone) = paired();
    let take = |name: &str, what: &str| {
        let p = phone.dir.path().join(name);
        fs::write(&p, what).unwrap();
        FileSource { name: format!("2026-12/{name}"), size: what.len() as u64, path: Some(p.display().to_string()), fd: None }
    };
    let send = |files: &[FileSource]| phone.node.send_photos(computer.node.id(), files.to_vec()).unwrap();
    let kept = computer.dir.path().join("Pictures/phone");
    let there = || {
        let mut all: Vec<_> = fs::read_dir(kept.join("2026-12")).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        all.sort();
        all
    };

    // Nobody wants them.
    let tree = take("IMG_1.jpg", "a tree");
    send(std::slice::from_ref(&tree));
    assert!(phone.wait_transfer(TransferState::Cancelled).photos);

    computer.node.keep_photos(phone.node.id(), Some(kept.clone()));
    send(std::slice::from_ref(&tree));
    let u = computer.wait_transfer(TransferState::Done);
    assert!(u.photos && u.saved.len() == 1);
    phone.wait_transfer(TransferState::Done);
    assert_eq!(fs::read(kept.join("2026-12/IMG_1.jpg")).unwrap(), b"a tree");

    // The phone has forgotten that it has sent that one.
    send(std::slice::from_ref(&tree));
    phone.wait_transfer(TransferState::Done);
    send(&[tree, take("IMG_2.jpg", "a house")]);
    computer.wait_transfer(TransferState::Done);
    phone.wait_transfer(TransferState::Done);
    assert_eq!(there(), ["IMG_1.jpg", "IMG_2.jpg"]);

    // Changed later, it is kept besides the first.
    send(&[take("IMG_1.jpg", "a tree without leaves")]);
    computer.wait_transfer(TransferState::Done);
    phone.wait_transfer(TransferState::Done);
    assert_eq!(there(), ["IMG_1 (1).jpg", "IMG_1.jpg", "IMG_2.jpg"]);
    assert!(!computer.dir.path().join("downloads/2026-12").exists());

    computer.node.keep_photos(phone.node.id(), None);
    send(&[take("IMG_3.jpg", "a road")]);
    phone.wait_transfer(TransferState::Cancelled);
    assert_eq!(there().len(), 3);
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

fn picture(key: bool, data: Vec<u8>) -> Picture {
    Picture { width: 1920, height: 300, key, hevc: !key, half: key, data }
}

/// Notes what it sees, as slowly as it is told.
struct Eyes(parking_lot::Mutex<mpsc::Sender<Option<(bool, Vec<u8>)>>>, Duration);
impl Viewer for Eyes {
    fn on_picture(&self, p: Picture, _: bool) -> bool {
        std::thread::sleep(self.1);
        assert_eq!((p.width, p.height, p.hevc, p.half), (1920, 300, !p.key, p.key));
        let _ = self.0.lock().send(Some((p.key, p.data)));
        // The second stands for one that cannot be made sense of.
        p.key
    }
    fn on_shape(&self, s: PointerShape) {
        assert_eq!((s.hot_x, s.hot_y), (3, 4));
        let _ = self.0.lock().send(Some((true, s.id.to_string().into_bytes().into_iter().chain(s.png).collect())));
    }
    fn on_pointer(&self, x: f32, y: f32, shape: u32) {
        let _ = self.0.lock().send(Some((false, format!("{x} {y} {shape}").into())));
    }
    fn on_quiet(&self, quiet: bool) {
        let _ = self.0.lock().send(Some((quiet, b"quiet".to_vec())));
    }
    fn on_end(&self) {
        let _ = self.0.lock().send(None);
    }
}

fn eyes(slow: u64) -> (Arc<Eyes>, mpsc::Receiver<Option<(bool, Vec<u8>)>>) {
    let (tx, rx) = mpsc::channel();
    (Arc::new(Eyes(parking_lot::Mutex::new(tx), Duration::from_millis(slow))), rx)
}

#[derive(Debug, PartialEq)]
enum Seen {
    KeyWanted,
    Away(bool),
    End,
}
struct Stage(parking_lot::Mutex<mpsc::Sender<Seen>>);
impl Watched for Stage {
    fn on_key_wanted(&self) {
        let _ = self.0.lock().send(Seen::KeyWanted);
    }
    fn on_away(&self, away: bool) {
        let _ = self.0.lock().send(Seen::Away(away));
    }
    fn on_end(&self) {
        let _ = self.0.lock().send(Seen::End);
    }
}

fn stage() -> (Arc<Stage>, mpsc::Receiver<Seen>) {
    let (tx, rx) = mpsc::channel();
    (Arc::new(Stage(parking_lot::Mutex::new(tx))), rx)
}

#[test]
fn a_screen_is_seen_live_until_either_side_ends_it() {
    let (a, b) = paired();
    let (eyes, seen) = eyes(20);
    b.node.watch_screen(a.node.id(), "s1".into(), eyes);
    let (stage, told) = stage();
    let show = a.node.show_screen(b.node.id(), "s1".into(), true, stage).unwrap();
    // Larger than any message may be.
    let big = vec![7; 3 << 20];
    assert!(show.send(picture(true, big.clone())));
    assert!(show.send(picture(false, vec![1, 2, 3])));
    assert!(!show.pause().is_zero(), "so much takes a while");
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), Some((true, big)));
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), Some((false, vec![1, 2, 3])));
    assert_eq!(told.recv_timeout(WAIT).unwrap(), Seen::KeyWanted);
    b.node.refresh_screen("s1".into());
    assert_eq!(told.recv_timeout(WAIT).unwrap(), Seen::KeyWanted);

    b.node.stop_watching("s1".into());
    assert_eq!(told.recv_timeout(WAIT).unwrap(), Seen::End);
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), None);
    assert!(!show.send(picture(true, vec![1])));
}

/// A way to the device at port `to` that can be blocked.
fn way(to: u16) -> (u16, Arc<AtomicBool>) {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (port, open) = (s.local_addr().unwrap().port(), Arc::new(AtomicBool::new(true)));
    let is_open = open.clone();
    std::thread::spawn(move || {
        let (mut buf, mut other) = (vec![0; 1 << 16], None);
        while let Ok((n, from)) = s.recv_from(&mut buf) {
            let there = if from.port() == to {
                other
            } else {
                other = Some(from);
                Some(([127, 0, 0, 1], to).into())
            };
            if let Some(there) = there.filter(|_| is_open.load(Relaxed)) {
                let _ = s.send_to(&buf[..n], there);
            }
        }
    });
    (port, open)
}

/// As the radio of a computer does that sleeps again and again to save power.
#[test]
fn a_link_that_falls_silent_again_and_again_is_noticed() {
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, open) = way(a.node.port());
    paired_over(port, &a, &b);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let silences = |ms| rt.block_on(b.node.silences(&a.node.id(), Duration::from_millis(ms))).unwrap();
    // It does not count what it slept through itself. The clock of Windows is coarse, and the Macs that
    // test this are busy, so there it notices fewer.
    let least = if cfg!(target_os = "linux") { 4 } else { 2 };
    let notices = || {
        let quiet = silences(1000);
        let open = open.clone();
        let blocks = std::thread::spawn(move || {
            for _ in 0..6 {
                std::thread::sleep(Duration::from_millis(150));
                open.store(false, Relaxed);
                std::thread::sleep(Duration::from_millis(100));
                open.store(true, Relaxed);
            }
        });
        let sleepy = silences(1700);
        blocks.join().unwrap();
        let made = sleepy.iter().filter(|s| (60..250).contains(&s.as_millis())).count();
        println!("{quiet:?} {sleepy:?}");
        // On a busy computer there may be some that nobody made.
        quiet.len() < 2 && made >= least && sleepy.len() <= 8
    };
    assert!((0..4).any(|_| notices()));
    assert!(rt.block_on(b.node.silences("nobody", WAIT)).is_none());
}

/// Pairs them over the way that begins at this port.
fn paired_over(port: u16, a: &Dev, b: &Dev) {
    let link = a.node.create_pair_link();
    let link: Vec<_> = link.split('&').filter(|p| !p.starts_with("a=")).collect();
    b.node.pair_with_link(format!("{}&a=127.0.0.1:{port}", link.join("&"))).unwrap();
    a.wait_connected();
    b.wait_connected();
}

/// A slow way to the device at port `to`, for so many bytes a second in each direction. Counts
/// what goes over it.
fn slow_way(to: u16, rate: u64) -> (u16, Arc<AtomicU64>) {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (port, gone) = (s.local_addr().unwrap().port(), Arc::new(AtomicU64::new(0)));
    let count = gone.clone();
    std::thread::spawn(move || {
        let queue = || {
            let (tx, rx) = mpsc::sync_channel::<(Vec<u8>, SocketAddr)>(24);
            let s = s.try_clone().unwrap();
            std::thread::spawn(move || {
                for (data, there) in rx {
                    std::thread::sleep(Duration::from_secs_f64(data.len() as f64 / rate as f64));
                    let _ = s.send_to(&data, there);
                }
            });
            tx
        };
        let (forth, back) = (queue(), queue());
        let (mut buf, mut other) = (vec![0; 1 << 16], None);
        while let Ok((n, from)) = s.recv_from(&mut buf) {
            count.fetch_add(n as u64, Relaxed);
            // What does not fit in any more is lost.
            if from.port() != to {
                other = Some(from);
                let _ = forth.try_send((buf[..n].to_vec(), ([127, 0, 0, 1], to).into()));
            } else if let Some(o) = other {
                let _ = back.try_send((buf[..n].to_vec(), o));
            }
        }
    });
    (port, gone)
}

fn cover(size: usize) -> Vec<u8> {
    (0..size as u64).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8 | 1).collect()
}

fn plays(playing: bool, art: &[u8]) -> Msg {
    Msg::Media { players: vec![Player { title: "Song".into(), playing, art: Some(art.to_vec()), ..Default::default() }] }
}

/// The next thing it hears about what plays: whether it does, and the cover.
fn hears(d: &Dev) -> (bool, Option<Vec<u8>>) {
    d.wait("what plays", |e| match e {
        Event::Message { msg: Msg::Media { mut players }, .. } => players.pop().map(|p| (p.playing, p.art)),
        _ => None,
    })
}

#[test]
fn news_does_not_wait_for_pictures() {
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, gone) = slow_way(a.node.port(), 40_000);
    paired_over(port, &a, &b);
    let art = cover(100_000);
    let since = Instant::now();
    a.node.send(b.node.id(), plays(true, &art));
    assert_eq!(hears(&b), (true, None));
    a.node.send(b.node.id(), plays(false, &art));
    assert_eq!(hears(&b), (false, None));
    let news = since.elapsed();
    // Not a word any more of what it was before.
    assert_eq!(hears(&b), (false, Some(art.clone())));
    // The cover alone takes two and a half seconds.
    let all = since.elapsed();
    // Those who test it for other systems are busy.
    let soon = Duration::from_millis(if cfg!(target_os = "linux") { 800 } else { 1600 });
    assert!(news < soon && all > Duration::from_millis(2500), "{news:?}, {all:?}");

    let before = gone.load(Relaxed);
    for i in 0..20 {
        a.node.send(b.node.id(), plays(i % 2 == 0, &art));
        assert_eq!(hears(&b), (i % 2 == 0, Some(art.clone())));
    }
    let much = gone.load(Relaxed) - before;
    assert!(much < 30_000, "{much} bytes for nothing new to see");
}

#[test]
fn a_face_that_comes_late_is_no_new_message() {
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, _) = slow_way(a.node.port(), 40_000);
    paired_over(port, &a, &b);
    let (face, other) = (cover(30_000), cover(60_000));
    let post = |key: &str, icon: &[u8]| {
        let n = Notification { key: key.into(), icon: Some(icon.to_vec()), ..Default::default() };
        b.node.send(a.node.id(), Msg::NotificationPosted { n });
    };
    let hears = || {
        a.wait("a message", |e| match e {
            Event::Message { msg: Msg::NotificationPosted { n }, .. } => Some((n.key, n.icon, n.silent)),
            _ => None,
        })
    };
    post("1", &face);
    post("2", &other);
    post("3", &other);
    for k in ["1", "2", "3"] {
        assert_eq!(hears(), (k.into(), None, false));
    }
    // Nobody wants to hear of this one any more.
    b.node.send(a.node.id(), Msg::NotificationRemoved { key: "3".into() });
    assert_eq!(hears(), ("1".into(), Some(face.clone()), true));
    assert_eq!(hears(), ("2".into(), Some(other), true));
    // Now that it is known, it comes with the message.
    post("4", &face);
    assert_eq!(hears(), ("4".into(), Some(face), false));
}

#[test]
fn a_copied_picture_comes_once_somebody_pastes_it() {
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, gone) = slow_way(a.node.port(), 4_000_000);
    paired_over(port, &a, &b);
    let hears = || {
        b.wait("something copied", |e| match e {
            Event::Message { msg: Msg::Copied { name, kind, size, wide, high, glimpse, .. }, .. } => {
                assert_eq!((kind.as_str(), wide, high, glimpse.len()), ("image/png", 1920, 1080, 900));
                Some((name, size))
            }
            _ => None,
        })
    };
    // Larger than any message may be.
    let (first, second) = (cover(3_000_000), cover(2_500_000));
    let before = gone.load(Relaxed);
    assert_eq!(a.node.copy("image/png".into(), 1920, 1080, first.clone(), vec![7; 900]), 1);
    let (name, size) = hears();
    assert_eq!(size, 3_000_000);
    // Until then it costs next to nothing.
    assert!(gone.load(Relaxed) - before < 10_000);
    let from = a.node.id();
    assert!(b.node.copied(from.clone(), name.clone(), 60_000).unwrap() == first);

    a.node.copy("image/png".into(), 1920, 1080, second.clone(), vec![7; 900]);
    let (other, _) = hears();
    // The first one is no longer to be had, and a tenth of a second is too short for the other.
    assert!(b.node.copied(from.clone(), name, 60_000).unwrap_err().to_string().contains("something else"));
    assert!(b.node.copied(from.clone(), other.clone(), 100).unwrap_err().to_string().contains("too long"));
    assert!(b.node.copied(from, other, 60_000).unwrap() == second);
    assert_eq!(a.node.copy("image/png".into(), 1, 1, vec![1; 17 << 20], vec![]), 0);
}

#[test]
fn copied_files_are_read_where_they_are_and_only_those() {
    let (a, b, c) = (Dev::new("laptop"), Dev::new("desktop"), Dev::new("stranger"));
    paired_over(a.node.port(), &a, &b);
    let dir = a.dir.path().join("work");
    fs::create_dir_all(dir.join(".git")).unwrap();
    let film = cover(700_000);
    for (name, is) in [("film.mp4", &film[..]), (".git/head", b"main"), ("secret", b"s")] {
        fs::write(dir.join(name), is).unwrap();
    }
    fs::write(a.dir.path().join("beside"), "b").unwrap();
    assert_eq!(a.node.copy_files(&[a.dir.path().join("none")]), None);
    let id = a.node.copy_files(&[dir.join("film.mp4"), dir.join(".git")]).unwrap();
    let heard = b.wait("copied files", |e| match e {
        Event::Message { msg: Msg::CopiedFiles { id, count, name, earlier: false }, .. } => Some((id, count, name)),
        _ => None,
    });
    assert_eq!(heard, (id.clone(), 2, "film.mp4".into()));

    // Nothing is shared there, but this can be read.
    let (on, wait) = (a.node.id(), b.node.runtime());
    let at = |rest: &str| format!("{}{rest}", copied_place(&id));
    let look = |place: &str| wait.block_on(b.node.look_there(&on, place, 0, WAIT)).map(|s| s.unwrap().entries);
    let names = |place: &str| -> Vec<String> { look(&at(place)).unwrap().into_iter().map(|e| e.name).collect() };
    assert_eq!((names(""), names("/.git")), (vec!["film.mp4".to_string(), ".git".into()], vec!["head".to_string()]));
    let read = |place: &str| wait.block_on(b.node.open_there(&on, &at(place)).read_within(0, 1_000_000, WAIT));
    assert!(read("/film.mp4").unwrap() == film);
    assert_eq!(read("/.git/head").unwrap(), b"main");
    for place in ["/secret", "/.git/../secret", "/film.mp4/..", "/beside", ""] {
        assert!(read(place).is_err(), "{place}");
    }
    assert_eq!(look(""), Err(Unread::Refused));
    // Nor can it be changed.
    assert_eq!(wait.block_on(b.node.remove_there(&on, &at("/film.mp4"), false, WAIT)), Err(Unread::Refused));
    assert!(wait.block_on(b.node.make_there(&on, &at("/.git/new"), false, WAIT)).is_err());
    assert!(dir.join("film.mp4").exists() && !dir.join(".git/new").exists());
    // Nobody else gets to know of it.
    assert!(!c.node.reaches(&on));
    // Or it is sent as files are, if that is what the other device wants.
    let sent = |place: &str| a.node.pick_copied(place).unwrap().map(|f| f.into_iter().map(|f| f.name).collect::<Vec<_>>());
    assert_eq!(sent(&at("")).unwrap(), ["film.mp4", ".git/head"]);
    assert_eq!(sent(&at("/.git")).unwrap(), [".git/head"]);
    assert!(sent(&at("/secret")).is_err() && a.node.pick_copied("film.mp4").is_none());

    // The next ones do not take the place of these for whoever still reads them.
    let next = a.node.copy_files(&[a.dir.path().join("beside")]).unwrap();
    assert!(next != id && read("/film.mp4").unwrap() == film);
    fs::remove_file(dir.join("film.mp4")).unwrap();
    assert!(matches!(read("/film.mp4"), Err(Unread::No(Why::Gone, _))));
}

/// Lets the others look through a folder with a film in it, and says what is in that.
fn shares(d: &Dev, size: usize) -> Vec<u8> {
    let dir = d.dir.path().join("shared");
    fs::create_dir_all(dir.join("Trip/day 1")).unwrap();
    let film = cover(size);
    fs::write(dir.join("Trip/film.mp4"), &film).unwrap();
    fs::write(dir.join("a.txt"), "a").unwrap();
    fs::write(d.dir.path().join("secret"), "s").unwrap();
    d.node.share(dir, Arc::new(Keeps::default()), false);
    film
}

/// Its pictures say of what they are, and how large. It has a bin, and notes what was changed.
#[derive(Default)]
struct Keeps {
    bin: Option<PathBuf>,
    changed: parking_lot::Mutex<Vec<String>>,
}

/// The name at the end of a path of this system.
fn last(file: &str) -> &str {
    Path::new(file).file_name().unwrap().to_str().unwrap()
}

impl Keeper for Keeps {
    fn preview(&self, file: String, side: u32) -> Option<Vec<u8>> {
        file.ends_with(".mp4").then(|| format!("{side} {}", last(&file)).into())
    }

    fn changed(&self, file: String) {
        self.changed.lock().push(last(&file).into());
    }

    fn bin(&self, file: String) -> Option<String> {
        let to = self.bin.as_ref()?.join(last(&file));
        fs::rename(&file, &to).ok()?;
        Some(to.to_str().unwrap().into())
    }

    fn take_back(&self, binned: String, to: String) -> bool {
        fs::rename(binned, to).is_ok()
    }
}

#[test]
fn folders_over_there_are_told_again_only_if_something_changed() {
    let (a, b) = paired();
    let on = b.node.id();
    let look = |place: &str, mark| a.node.runtime().block_on(a.node.look_there(&on, place, mark, WAIT));
    let names = |place: &str| look(place, 0).unwrap().unwrap().entries.into_iter().map(|e| e.name).collect::<Vec<_>>();
    let hears = |yes: bool| a.wait("whether it shares", |e| matches!(e, Event::Message { msg: Msg::Shares { files, .. }, .. } if files == yes).then_some(()));
    hears(false);
    assert_eq!(look("", 0), Err(Unread::Refused));
    shares(&b, 1000);
    hears(true);
    assert_eq!(names(""), ["Trip", "a.txt"]);
    assert_eq!(names("Trip"), ["day 1", "film.mp4"]);
    assert!(names("Trip/day 1").is_empty());
    for place in ["..", "../secret", "nothing", "a.txt"] {
        assert!(matches!(look(place, 0), Err(Unread::No(..))), "{place}");
    }

    let seen = look("", 0).unwrap().unwrap();
    assert_eq!(look("", seen.mark), Ok(None));
    fs::write(b.dir.path().join("shared/b.txt"), "bb").unwrap();
    let other = look("", seen.mark).unwrap().unwrap();
    assert!(other.entries.len() == 3 && other.mark != seen.mark);
    assert_eq!((other.entries[2].name.as_str(), other.entries[2].size), ("b.txt", 2));

    // As many as there are.
    for i in 0..2500 {
        fs::write(b.dir.path().join(format!("shared/Trip/day 1/{i:04}")), "").unwrap();
    }
    let many = names("Trip/day 1");
    assert!(many.len() == 2500 && many[2499] == "2499");
    let found = a.node.look_now(on.clone(), "".into(), "FILM".into(), 60_000).unwrap();
    assert_eq!(found.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Trip/film.mp4"]);

    let small = |place: &str, side| a.node.runtime().block_on(a.node.small_there(&on, place, side, WAIT));
    assert_eq!(small("Trip/film.mp4", 256), Ok("256 film.mp4".into()));
    assert_eq!(small("Trip/film.mp4", 9999), Ok("1024 film.mp4".into()));
    assert_eq!(small("a.txt", 256), Ok(vec![]));
    assert!(matches!(small("../secret", 256), Err(Unread::No(..))));
    assert_eq!(a.node.small_now(on.clone(), "Trip/film.mp4".into(), 64, 5000).unwrap(), b"64 film.mp4");

    b.node.share_nothing();
    hears(false);
    assert_eq!(look("", 0), Err(Unread::Refused));
    let film = a.node.open_there(&on, "Trip/film.mp4");
    assert_eq!(a.node.runtime().block_on(film.read(0, 10)), Err(Unread::Refused));
}

#[test]
fn a_file_over_there_is_read_as_if_it_were_here() {
    const STEP: usize = 128 * 1024;
    let (a, b) = paired();
    let film = shares(&b, 9_000_001);
    let f = Arc::new(a.node.open_there(&b.node.id(), "Trip/film.mp4"));
    let read = |from: usize, much: usize| a.node.runtime().block_on(f.read(from as u64, much)).unwrap();
    let there = |from: usize, much: usize| &film[from.min(film.len())..(from + much).min(film.len())];
    // From the beginning to the end, as when it is copied.
    let mut from = 0;
    loop {
        let some = read(from, STEP);
        assert!(some == there(from, STEP), "at {from}");
        from += some.len();
        if some.len() < STEP {
            break;
        }
        // It goes on meanwhile, over another connection.
        if from == 20 * STEP {
            b.node.network_changed();
        }
    }
    assert_eq!(from, film.len());
    assert!(read(from, 10).is_empty() && read(from + 1000, 10).is_empty());
    // Here and there, as when somebody looks for a scene.
    let mut at = 7usize;
    for i in 0..200 {
        at = at.wrapping_mul(6_364_136_223).wrapping_add(1_442_695_040) % film.len();
        let much = 1 + at % 300_000;
        assert!(read(at, much) == there(at, much), "{i}: {much} at {at}");
    }
    // Several at once and not in that order, as the kernel does.
    let g = Arc::new(a.node.open_there(&b.node.id(), "Trip/film.mp4"));
    a.node.runtime().block_on(async {
        let ask = |i: usize| {
            let g = g.clone();
            tokio::spawn(async move { (i, g.read((i * STEP) as u64, STEP).await.unwrap()) })
        };
        for start in (0..64).step_by(4) {
            for t in [ask(start + 1), ask(start), ask(start + 3), ask(start + 2)] {
                let (i, some) = t.await.unwrap();
                assert!(some == there(i * STEP, STEP), "part {i}");
            }
        }
    });
    let none = a.node.open_there(&b.node.id(), "Trip/other.mp4");
    assert!(matches!(a.node.runtime().block_on(none.read(0, 1)), Err(Unread::No(..))));
}

/// Windows asks for many parts of a file at once, large and small, and not one after the other.
#[test]
fn many_read_the_same_file_at_once() {
    let (a, b) = paired();
    shares(&b, 1000);
    let dir = b.dir.path().join("shared");
    b.node.share(dir.clone(), Arc::new(Keeps::default()), true);
    let film: Vec<u8> = (0..20_000_003u64).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8).collect();
    fs::write(dir.join("Trip/large.mp4"), &film).unwrap();
    let (on, wait) = (b.node.id(), a.node.runtime());
    let film = Arc::new(film);
    for round in 0..4 {
        let f = Arc::new(a.node.open_there(&on, "Trip/large.mp4"));
        // Others are busy meanwhile.
        let busy: Vec<_> = (0..200)
            .map(|i| {
                let (n, on) = (a.node.clone(), on.clone());
                wait.spawn(async move { n.make_there(&on, &format!("one {round} {i}"), false, WAIT).await.unwrap() })
            })
            .collect();
        let parts: Vec<_> = (0..80u64)
            .map(|i| {
                let (f, film) = (f.clone(), film.clone());
                wait.spawn(async move {
                    // Each a little out of its place, some of them small, some of them twice.
                    let i = i / 4 * 4 + [2, 0, 3, 1][(i % 4) as usize];
                    let (from, much) = if i % 5 == 0 { (i / 5 * 1_048_576 + 12_288, 4096) } else { (i / 4 * 1_048_576, 1_048_576) };
                    tokio::time::sleep(Duration::from_millis(i / 4 * 3)).await;
                    let (mut b, end) = (vec![], (from + much).min(film.len() as u64));
                    while from + (b.len() as u64) < end {
                        let more = f.read_within(from + b.len() as u64, (end - from) as usize - b.len(), WAIT).await.unwrap();
                        assert!(!more.is_empty(), "nothing at {from}");
                        b.extend(more);
                    }
                    let right = &film[from as usize..end as usize];
                    let wrong = b.iter().zip(right).position(|(a, b)| a != b);
                    assert_eq!(wrong, None, "of {much} from {from}");
                })
            })
            .collect();
        wait.block_on(async {
            for t in parts {
                t.await.unwrap();
            }
            for t in busy {
                t.await.unwrap();
            }
        });
    }
}

/// None of them takes the place of another that is still waiting, or all would ask again and again.
#[test]
fn many_places_of_a_file_are_read_at_once() {
    let (a, b) = paired();
    shares(&b, 1000);
    let film: Vec<u8> = (0..20_000_003u64).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8).collect();
    fs::write(b.dir.path().join("shared/Trip/large.mp4"), &film).unwrap();
    let (on, wait, film) = (b.node.id(), a.node.runtime(), Arc::new(film));
    let start = Instant::now();
    for _ in 0..5 {
        let f = Arc::new(a.node.open_there(&on, "Trip/large.mp4"));
        let all: Vec<_> = (0..24usize)
            .map(|i| {
                let (f, film) = (f.clone(), film.clone());
                wait.spawn(async move {
                    let from = i * 800_000;
                    let b = f.read(from as u64, 700_000).await.unwrap();
                    assert!(b == film[from..from + 700_000]);
                })
            })
            .collect();
        for t in all {
            wait.block_on(async { tokio::time::timeout(Duration::from_secs(20), t).await.expect("they are in each other's way").unwrap() });
        }
    }
    println!("all of it after {:?}", start.elapsed());
}

#[test]
fn a_device_copies_its_own_files() {
    let (a, b) = paired();
    shares(&b, 1000);
    let dir = b.dir.path().join("shared");
    let (on, n, wait) = (b.node.id(), &a.node, a.node.runtime());
    let copy = |from: &str, to: &str| wait.block_on(n.copy_there(&on, from, to, Some(1_600_000_000_000), WAIT));
    assert_eq!(copy("a.txt", "b.txt"), Err(Unread::Refused));
    b.node.share(dir.clone(), Arc::new(Keeps::default()), true);
    // More than is copied at a time.
    let film: Vec<u8> = (0..wunoo_core::COPIES as usize + 1000).map(|i| (i / 7 % 251) as u8).collect();
    fs::write(dir.join("Trip/film.mp4"), &film).unwrap();
    let there = |p: &str| fs::read(dir.join(p)).unwrap();
    let e = copy("Trip/film.mp4", "copy.mp4").unwrap().unwrap();
    assert_eq!((e.name.as_str(), e.size, e.modified_ms), ("copy.mp4", film.len() as u64, 1_600_000_000_000));
    assert!(there("copy.mp4") == film);
    // Never over something, and nothing is left of what did not work.
    assert_eq!(reason(copy("a.txt", "copy.mp4")), Some(Why::Exists));
    assert_eq!(reason(copy("none.txt", "none.mp4")), Some(Why::Gone));
    assert!(there("copy.mp4") == film && !dir.join("none.mp4").exists());
    // A part may go to another place in the same file, but not over itself.
    let part = |from, at| wait.block_on(n.copy_part_there(&on, "copy.mp4", from, "copy.mp4", at, 1000, WAIT));
    assert!(part(0, 999).is_err());
    assert_eq!(part(0, 5000).unwrap().0, 1000);
    assert!(there("copy.mp4")[5000..6000] == film[..1000]);
}

/// Why it did not work.
fn reason<T>(r: Result<T, Unread>) -> Option<Why> {
    match r {
        Err(Unread::No(w, _)) => Some(w),
        _ => None,
    }
}

#[test]
fn files_over_there_can_be_changed_if_somebody_allows_it() {
    let (a, b) = paired();
    shares(&b, 1000);
    let (on, n, wait) = (b.node.id(), &a.node, a.node.runtime());
    // How it is afterwards is told each time.
    let told = |r: Result<Option<Entry>, Unread>, p: &str| r.map(|e| assert_eq!(e.unwrap().name, p.rsplit('/').next().unwrap()));
    let make = |p: &str, folder| told(wait.block_on(n.make_there(&on, p, folder, WAIT)), p);
    let moves = |p: &str, to: &str, over| told(wait.block_on(n.move_there(&on, p, to, over, WAIT)), to);
    let remove = |p: &str, folder| wait.block_on(n.remove_there(&on, p, folder, WAIT));
    // Looking is not changing.
    assert_eq!((make("new", true), remove("a.txt", false)), (Err(Unread::Refused), Err(Unread::Refused)));
    let w = n.write_there(&on, "a.txt");
    let _ = wait.block_on(w.write(0, "b".into(), WAIT));
    assert_eq!(wait.block_on(w.settle(WAIT)), Err(Unread::Refused));

    let (dir, bin) = (b.dir.path().join("shared"), b.dir.path().join("bin"));
    fs::create_dir(&bin).unwrap();
    let keeps = Arc::new(Keeps { bin: Some(bin.clone()), ..Default::default() });
    b.node.share(dir.clone(), keeps.clone(), true);
    a.wait("that it may", |e| matches!(e, Event::Message { msg: Msg::Shares { files: true, changes: true }, .. }).then_some(()));
    assert_eq!((make("Trip/day 2", true), make("Trip/day 2/notes.txt", false)), (Ok(()), Ok(())));
    assert!(dir.join("Trip/day 2/notes.txt").is_file());
    assert_eq!((reason(make("Trip/day 2", true)), reason(make("Trip/film.mp4", false))), (Some(Why::Exists), Some(Why::Exists)));
    assert_eq!(*keeps.changed.lock(), ["day 2", "notes.txt"]);

    // Here and there in a file, in any order.
    let w = n.write_there(&on, "Trip/day 2/notes.txt");
    for (at, some) in [(6, "world"), (0, "Hello "), (11, "!!")] {
        wait.block_on(w.write(at, some.into(), WAIT)).unwrap();
    }
    let now = wait.block_on(w.settle(WAIT)).unwrap().unwrap();
    let notes = dir.join("Trip/day 2/notes.txt");
    let is = || fs::metadata(&notes).map(|m| (m.len(), m.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64)).unwrap();
    assert_eq!((fs::read_to_string(&notes).unwrap().as_str(), now), ("Hello world!!", is()));
    drop(w);
    let set = wait.block_on(n.set_there(&on, "Trip/day 2/notes.txt", Some(12), Some(1_700_000_000_123), WAIT)).unwrap().unwrap();
    assert_eq!((is(), set.size, set.modified_ms), ((12, 1_700_000_000_123), 12, 1_700_000_000_123));

    // Whoever knows a folder and what has become of it knows how it is marked now.
    let look = |mark| wait.block_on(n.look_there(&on, "Trip/day 2", mark, WAIT)).unwrap();
    let known = look(0).unwrap();
    assert_eq!((known.entries[0].clone(), wunoo_core::mark(&known.entries)), (set.clone(), known.mark));
    let more = wait.block_on(n.make_there(&on, "Trip/day 2/more", true, WAIT)).unwrap().unwrap();
    assert_eq!(look(wunoo_core::mark(&[set.clone(), more])), None);
    assert_eq!((remove("Trip/day 2/more", true), look(known.mark)), (Ok(()), None));

    // Nothing goes by mistake.
    assert_eq!(reason(moves("a.txt", "Trip/day 2/notes.txt", false)), Some(Why::Exists));
    assert_eq!(moves("a.txt", "Trip/day 2/notes.txt", true), Ok(()));
    assert_eq!((fs::read_to_string(&notes).unwrap().as_str(), dir.join("a.txt").exists()), ("a", false));
    assert_eq!(moves("Trip/day 2", "Second day", false), Ok(()));
    assert!(reason(moves("Trip", "Trip/day 1/Trip", false)).is_some());
    assert_eq!(reason(remove("Second day", true)), Some(Why::NotEmpty));
    assert_eq!(remove("Second day/notes.txt", false), Ok(()));
    assert_eq!(fs::read_to_string(bin.join("notes.txt")).unwrap(), "a");
    // What is hidden in a folder does not hold it back, but is not lost either.
    fs::write(dir.join("Second day/.nomedia"), "").unwrap();
    assert_eq!((remove("Second day", true), remove("Trip/day 1", true)), (Ok(()), Ok(())));
    assert!(bin.join("Second day/.nomedia").exists() && !bin.join("day 1").exists() && !dir.join("Trip/day 1").exists());
    assert_eq!(reason(remove("Second day", true)), Some(Why::Gone));

    // What was made a moment ago, or has nothing in it, is not kept.
    for (name, all) in [("passing.txt", "x"), ("empty.txt", "")] {
        assert_eq!(make(name, false), Ok(()));
        let w = n.write_there(&on, name);
        wait.block_on(w.write(0, all.into(), WAIT)).unwrap();
        wait.block_on(w.settle(WAIT)).unwrap();
        assert_eq!((remove(name, false), dir.join(name).exists(), bin.join(name).exists()), (Ok(()), false, false));
    }

    // The same for what was saved twice since. What took the place of something older is kept.
    let x = a.dir.path().join("x");
    fs::write(&x, "x").unwrap();
    let x = Arc::new(fs::File::open(x).unwrap());
    fs::write(dir.join("older.txt"), "o").unwrap();
    for (name, kept) in [("passing.txt", false), ("older.txt", true)] {
        for _ in 0..2 {
            wait.block_on(n.put_there(&on, name, x.clone(), None, true, WAIT)).unwrap();
        }
        assert_eq!((remove(name, false), dir.join(name).exists(), bin.join(name).exists()), (Ok(()), false, kept), "{name}");
    }

    // A whole folder goes into the bin, and comes back, once.
    let film = fs::read(dir.join("Trip/film.mp4")).unwrap();
    let id = wait.block_on(n.bin_there(&on, "Trip", WAIT)).unwrap();
    assert!(!dir.join("Trip").exists() && bin.join("Trip/film.mp4").exists());
    let back = |to: &str| told(wait.block_on(n.back_there(&on, &id, to, WAIT)), to);
    assert_eq!(reason(back("secret.txt/x")), Some(Why::Gone));
    fs::write(dir.join("other"), "o").unwrap();
    assert_eq!((reason(back("other")), back("Trip"), reason(back("Trip 2"))), (Some(Why::Exists), Ok(()), Some(Why::Gone)));
    assert!(fs::read(dir.join("Trip/film.mp4")).unwrap() == film);

    // Without a bin nothing goes that matters to anybody.
    b.node.share(dir.clone(), Arc::new(Keeps::default()), true);
    assert!(reason(remove("other", false)).is_some() && wait.block_on(n.bin_there(&on, "other", WAIT)).is_err() && dir.join("other").exists());

    // Neither outside nor out of sight.
    for p in ["../new", ".bashrc", "Trip/.new", "", "..", "/tmp/new"] {
        assert!(reason(make(p, false)).is_some() && reason(moves("Trip", p, true)).is_some() && reason(remove(p, true)).is_some(), "{p}");
    }
    assert_eq!(fs::read_to_string(b.dir.path().join("secret")).unwrap(), "s");
}

#[test]
fn a_file_is_whole_over_there_whatever_happens_on_its_way() {
    const STEP: usize = 128 * 1024;
    let (a, b) = paired();
    shares(&b, 10);
    let dir = b.dir.path().join("shared");
    b.node.share(dir.clone(), Arc::new(Keeps::default()), true);
    let (on, film) = (b.node.id(), cover(9_000_001));
    a.node.runtime().block_on(async {
        a.node.make_there(&on, "new.mp4", false, WAIT).await.unwrap();
        let w = a.node.write_there(&on, "new.mp4");
        for (i, some) in film.chunks(STEP).enumerate() {
            w.write((i * STEP) as u64, some.to_vec().into(), WAIT).await.unwrap();
            // It goes on over another connection.
            if i % 25 == 20 {
                b.node.network_changed();
            }
        }
        w.settle(WAIT).await.unwrap();
        assert!(fs::read(dir.join("new.mp4")).unwrap() == film);
        // One that is not there cannot be written, and that is said.
        let none = a.node.write_there(&on, "none.mp4");
        let _ = none.write(0, "x".into(), WAIT).await;
        assert!(none.settle(WAIT).await.is_err() && none.write(0, "x".into(), WAIT).await.is_err());
    });
    // All at once: nobody ever sees a part of it.
    let new = a.dir.path().join("new.mp4");
    fs::write(&new, &film[..5_000_000]).unwrap();
    let new = Arc::new(fs::File::open(new).unwrap());
    let put = |place: &str, over| a.node.runtime().block_on(a.node.put_there(&on, place, new.clone(), Some(1_700_000_000_000), over, WAIT));
    assert_eq!(reason(put("new.mp4", false)), Some(Why::Exists));
    assert!(fs::read(dir.join("new.mp4")).unwrap() == film);
    // What only its owner may read stays so, whichever way a program saves it.
    #[cfg(unix)]
    let open = |place: &str| std::os::unix::fs::PermissionsExt::mode(&fs::metadata(dir.join(place)).unwrap().permissions()) & 0o777;
    #[cfg(unix)]
    fs::set_permissions(dir.join("new.mp4"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    assert!(put("new.mp4", true).is_ok() && put("Trip/other.mp4", false).unwrap().is_some_and(|e| e.size == 5_000_000));
    assert!(put("aside.tmp", false).is_ok());
    #[cfg(unix)]
    assert_ne!(open("aside.tmp"), 0o600);
    a.node.runtime().block_on(a.node.move_there(&on, "aside.tmp", "new.mp4", true, WAIT)).unwrap();
    #[cfg(unix)]
    assert_eq!(open("new.mp4"), 0o600);
    assert!(fs::read(dir.join("new.mp4")).unwrap() == film[..5_000_000] && fs::read(dir.join("Trip/other.mp4")).unwrap() == film[..5_000_000]);
    assert_eq!(fs::metadata(dir.join("new.mp4")).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_millis(), 1_700_000_000_000);
    assert_eq!((reason(put("none/new", true)), reason(put("Trip", true))), (Some(Why::Gone), Some(Why::Exists)));
    assert!(fs::read_dir(&dir).unwrap().chain(fs::read_dir(dir.join("Trip")).unwrap()).all(|e| !e.unwrap().file_name().to_string_lossy().starts_with('.')));
    let (all, free) = a.node.runtime().block_on(a.node.space_there(&on, WAIT)).unwrap();
    // Zero says that nobody knows, as on Windows.
    assert!(if cfg!(unix) { all > free && free > 0 } else { all >= free });

    b.node.shutdown();
    let start = Instant::now();
    let w = a.node.write_there(&on, "new.mp4");
    a.node.runtime().block_on(async {
        let _ = w.write(0, "x".into(), Duration::from_millis(500)).await;
        assert_eq!(w.settle(Duration::from_millis(500)).await, Err(Unread::Away));
    });
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
fn what_is_to_be_done_is_done_once_however_often_the_link_breaks() {
    let (a, b) = paired();
    shares(&b, 10);
    let dir = b.dir.path().join("shared");
    b.node.share(dir.clone(), Arc::new(Keeps::default()), true);
    let on = b.node.id();
    let new = a.dir.path().join("new.txt");
    fs::write(&new, "new").unwrap();
    let new = Arc::new(fs::File::open(new).unwrap());
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(60));
                b.node.network_changed();
            }
        });
        a.node.runtime().block_on(async {
            for i in 0..60 {
                let p = |what: &str| format!("{what} {i}");
                a.node.make_there(&on, &p("folder"), true, WAIT).await.unwrap();
                a.node.move_there(&on, &p("folder"), &p("other"), false, WAIT).await.unwrap();
                a.node.put_there(&on, &p("file"), new.clone(), None, false, WAIT).await.unwrap();
                a.node.move_there(&on, &p("file"), &p("other"), false, WAIT).await.unwrap_err();
                a.node.move_there(&on, &p("file"), &format!("other {i}/file"), false, WAIT).await.unwrap();
            }
        });
        done.store(true, Relaxed);
    });
    for i in 0..60 {
        assert_eq!(fs::read_to_string(dir.join(format!("other {i}/file"))).unwrap(), "new");
    }
}

#[test]
fn whoever_writes_does_not_run_ahead() {
    const RATE: u64 = 2_000_000;
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, _) = slow_way(a.node.port(), RATE);
    paired_over(port, &a, &b);
    shares(&b, 10);
    let dir = b.dir.path().join("shared");
    b.node.share(dir.clone(), Arc::new(Keeps::default()), true);
    let (on, film) = (b.node.id(), cover(6_000_000));
    std::thread::sleep(Duration::from_millis(300));
    a.node.runtime().block_on(async {
        a.node.make_there(&on, "new.mp4", false, WAIT).await.unwrap();
        let w = a.node.write_there(&on, "new.mp4");
        for (i, some) in film.chunks(65_536).enumerate() {
            w.write(i as u64 * 65_536, some.to_vec().into(), WAIT).await.unwrap();
        }
        let left = Instant::now();
        w.settle(WAIT).await.unwrap();
        assert!(left.elapsed() < Duration::from_millis(1500), "{:?}", left.elapsed());
    });
    assert!(fs::read(dir.join("new.mp4")).unwrap() == film);
}

#[test]
fn a_slow_link_is_no_reason_to_give_up() {
    const PATIENCE: Duration = Duration::from_millis(700);
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, gone) = slow_way(a.node.port(), 60_000);
    paired_over(port, &a, &b);
    let film = shares(&b, 200_000);
    for i in 0..5000 {
        fs::write(b.dir.path().join(format!("shared/Trip/day 1/IMG_20261227_{i:06}.jpg")), "").unwrap();
    }
    let (on, wait) = (b.node.id(), a.node.runtime());
    std::thread::sleep(Duration::from_secs(1));
    // Much longer than anybody waits for a device that does not answer.
    let start = Instant::now();
    let f = a.node.open_there(&on, "Trip/film.mp4");
    assert!(wait.block_on(f.read_within(0, 200_000, PATIENCE)).unwrap() == film);
    assert!(start.elapsed() > 3 * PATIENCE, "{:?}", start.elapsed());
    // Names that are much alike cost little.
    let before = gone.load(Relaxed);
    assert_eq!(wait.block_on(a.node.look_there(&on, "Trip/day 1", 0, PATIENCE)).unwrap().unwrap().entries.len(), 5000);
    let list = gone.load(Relaxed) - before;
    assert!(list < 100_000, "{list} bytes");

    // But nobody waits for one that is not there.
    b.node.shutdown();
    std::thread::sleep(Duration::from_millis(500));
    let start = Instant::now();
    assert_eq!(wait.block_on(f.read_within(0, 10, PATIENCE)).unwrap(), film[..10]);
    let other = a.node.open_there(&on, "a.txt");
    assert_eq!(wait.block_on(other.read_within(0, 10, PATIENCE)), Err(Unread::Away));
    for _ in 0..5 {
        assert_eq!(wait.block_on(a.node.look_there(&on, "", 0, PATIENCE)), Err(Unread::Away));
    }
    assert!(start.elapsed() < 3 * PATIENCE, "{:?}", start.elapsed());
}

#[test]
fn whoever_reads_little_gets_little() {
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, gone) = slow_way(a.node.port(), 4_000_000);
    paired_over(port, &a, &b);
    let film = shares(&b, 30_000_000);
    std::thread::sleep(Duration::from_millis(300));
    let f = a.node.open_now(b.node.id(), "Trip/film.mp4".into());
    let before = gone.load(Relaxed);
    assert!(f.read_now(0, 16_384, 60_000).unwrap() == film[..16_384]);
    std::thread::sleep(Duration::from_millis(200));
    let little = gone.load(Relaxed) - before;
    assert!(little < 40_000, "{little} bytes for the beginning");
    // The longer it goes on, the more of it comes in advance.
    for i in 1..200 {
        assert!(f.read_now(i * 16_384, 16_384, 60_000).unwrap() == film[i as usize * 16_384..][..16_384]);
    }
    std::thread::sleep(Duration::from_millis(100));
    let ahead = gone.load(Relaxed) - before;
    assert!(ahead > 200 * 16_384 + 300_000, "only {ahead} bytes");
    // And nothing more once it was closed.
    drop(f);
    std::thread::sleep(Duration::from_millis(400));
    let then = gone.load(Relaxed);
    std::thread::sleep(Duration::from_millis(500));
    let more = gone.load(Relaxed) - then;
    assert!(more < 20_000, "{more} bytes that nobody wants");
}

/// How fast a film gets here: `cargo test --release -- --ignored --nocapture reading_on`.
#[test]
#[ignore]
fn reading_on() {
    let (a, b) = paired();
    let film = shares(&b, 400_000_000);
    let f = a.node.open_there(&b.node.id(), "Trip/film.mp4");
    let (start, mut from) = (Instant::now(), 0);
    a.node.runtime().block_on(async {
        while from < film.len() {
            from += f.read(from as u64, 128 * 1024).await.unwrap().len();
        }
    });
    println!("{:.0} MB/s", film.len() as f64 / 1e6 / start.elapsed().as_secs_f64());
}

#[test]
fn pictures_come_again_for_one_that_was_restarted() {
    let (a, b) = paired();
    let art = cover(50_000);
    let sees = |d: &Dev| while hears(d).1.is_none_or(|p| p != art) {};
    a.node.send(b.node.id(), plays(true, &art));
    sees(&b);
    let b = restarted(b);
    a.wait_connected();
    b.wait_connected();
    a.node.send(b.node.id(), plays(true, &art));
    sees(&b);
    // One that was restarted itself does not know them either, until it says them again.
    let a = restarted(a);
    a.wait_connected();
    b.wait_connected();
    a.node.send(b.node.id(), plays(false, &art));
    assert_eq!(hears(&b), (false, Some(art.clone())));
}

#[test]
fn whoever_looks_is_told_when_nothing_is_heard_any_more() {
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, open) = way(a.node.port());
    paired_over(port, &a, &b);
    let (eyes, seen) = eyes(0);
    b.node.watch_screen(a.node.id(), "s1".into(), eyes);
    let show = a.node.show_screen(b.node.id(), "s1".into(), true, stage().0).unwrap();
    show.send(picture(true, vec![1]));
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), Some((true, vec![1])));
    // Nothing new to see is no reason to worry.
    assert!(seen.recv_timeout(Duration::from_secs(3)).is_err());
    open.store(false, Relaxed);
    let since = Instant::now();
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), Some((true, b"quiet".to_vec())));
    assert!(since.elapsed() > Duration::from_millis(1500), "{:?}", since.elapsed());
    open.store(true, Relaxed);
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), Some((false, b"quiet".to_vec())));
    show.send(picture(true, vec![2]));
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), Some((true, vec![2])));
}

/// What got lost is sent again as soon as there is a link again, and not after twice that time.
#[test]
fn a_picture_waits_no_longer_than_the_link_does() {
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, open) = way(a.node.port());
    paired_over(port, &a, &b);
    let (eyes, seen) = eyes(0);
    b.node.watch_screen(a.node.id(), "s1".into(), eyes);
    let show = a.node.show_screen(b.node.id(), "s1".into(), true, stage().0).unwrap();
    // After two seconds it is told that nothing is heard, and a busy computer sleeps longer than it is asked to.
    let quiet = |s: &Option<(bool, Vec<u8>)>| s.as_ref().is_some_and(|s| s.1 == b"quiet");
    let next = || loop {
        let s = seen.recv_timeout(WAIT).unwrap();
        if !quiet(&s) {
            break s;
        }
    };
    // Small ones, and then one that is more than may be on its way at once.
    for (n, size) in [(1, 300), (2, 300), (3, 300), (4, 400_000)] {
        show.send(picture(true, vec![n; 300]));
        assert_eq!(next(), Some((true, vec![n; 300])));
        std::thread::sleep(Duration::from_millis(300));
        open.store(false, Relaxed);
        show.send(picture(true, vec![n; size]));
        std::thread::sleep(Duration::from_millis(1900));
        assert!(seen.try_iter().all(|s| quiet(&s)));
        open.store(true, Relaxed);
        let since = Instant::now();
        assert_eq!(next(), Some((true, vec![n; size])));
        println!("{size} bytes: {:?} after the link was back", since.elapsed());
        assert!(since.elapsed() < Duration::from_millis(600), "{:?}", since.elapsed());
    }
}

#[test]
fn a_screen_goes_on_when_its_link_broke() {
    let (a, b) = paired();
    let (eyes, seen) = eyes(0);
    b.node.watch_screen(a.node.id(), "s1".into(), eyes);
    let (stage, told) = stage();
    let show = a.node.show_screen(b.node.id(), "s1".into(), true, stage).unwrap();
    let next = |what: &str| seen.recv_timeout(WAIT).unwrap_or_else(|_| panic!("{what}")).unwrap_or_else(|| panic!("it ended before {what}"));
    show.shape(PointerShape { id: 9, hot_x: 3, hot_y: 4, png: b"arrow".to_vec() });
    assert_eq!(next("the shape"), (true, b"9arrow".to_vec()));
    show.point(0.5, 0.25, 9);
    assert_eq!(next("the pointer"), (false, b"0.5 0.25 9".to_vec()));
    show.send(picture(true, vec![1]));
    assert_eq!(next("the picture"), (true, vec![1]));

    for (n, d) in [(2, &a), (3, &b)] {
        d.node.network_changed();
        let end = Instant::now() + WAIT;
        while told.recv_timeout(end - Instant::now()).unwrap() != Seen::KeyWanted {}
        // This one builds on one that nobody has seen there.
        assert!(show.send(picture(false, vec![0])));
        assert!(show.send(picture(true, vec![n])));
        let (mut all, mut last) = (vec![], Instant::now());
        let new = [(true, b"9arrow".to_vec()), (false, b"0.5 0.25 9".to_vec()), (false, b"quiet".to_vec())];
        // Both of them dial, so it may go on on one link and then on the other. As long as it does,
        // whoever shows it is asked for a picture each time.
        while !new.iter().all(|s| all.contains(s)) || last.elapsed() < Duration::from_millis(700) {
            assert!(last.elapsed() < WAIT, "{all:?}");
            if told.try_iter().any(|t| t == Seen::KeyWanted) {
                assert!(show.send(picture(true, vec![n])));
                last = Instant::now();
            }
            if let Ok(s) = seen.recv_timeout(Duration::from_millis(20)) {
                all.push(s.expect("it goes on"));
                last = Instant::now();
            }
        }
        // What is old is no longer marked as such once there is something new.
        assert_eq!(all[0], (true, b"quiet".to_vec()));
        let quiet = all.iter().position(|s| *s == (false, b"quiet".to_vec())).unwrap();
        assert!(all.iter().position(|s| *s == (true, vec![n])).unwrap() < quiet, "{all:?}");
        assert!(!all.iter().any(|s| s.1 == [0]), "{all:?}");
    }
    assert!(show.wait(true).is_some());

    // Whoever looks has seen enough while there was no link.
    b.node.network_changed();
    b.node.stop_watching("s1".into());
    assert_eq!(seen.iter().take_while(|s| s.is_some()).filter(|s| s.as_ref().unwrap().1 != b"quiet").count(), 0);
    let end = Instant::now() + WAIT;
    while told.recv_timeout(end - Instant::now()).unwrap() != Seen::End {}
    assert!(!show.send(picture(true, vec![1])));
}

#[test]
fn a_screen_does_not_go_on_unless_both_want_that() {
    let shown = |stays| {
        let (a, b) = paired();
        let (eyes, seen) = eyes(0);
        b.node.watch_screen(a.node.id(), "s1".into(), eyes);
        let (stage, told) = stage();
        let show = a.node.show_screen(b.node.id(), "s1".into(), stays, stage).unwrap();
        show.send(picture(true, vec![1]));
        assert!(seen.recv_timeout(WAIT).unwrap().is_some());
        (a, b, show, seen, told)
    };
    let last = |told: mpsc::Receiver<Seen>| {
        let end = Instant::now() + WAIT;
        while told.recv_timeout(end - Instant::now()).unwrap() != Seen::End {}
    };
    // It was not agreed to.
    let (_a, b, _show, seen, told) = shown(false);
    b.node.network_changed();
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), None);
    assert_eq!(told.recv_timeout(WAIT).unwrap(), Seen::End);

    // It was stopped there while there was no link.
    let (_a, b, show, seen, told) = shown(true);
    b.node.network_changed();
    show.stop();
    last(told);
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), Some((true, b"quiet".to_vec())));
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), None);

    // They are no longer paired.
    let (a, b, _show, seen, told) = shown(true);
    b.node.unpair(a.node.id());
    last(told);
    while seen.recv_timeout(WAIT).unwrap().is_some() {}
}

#[test]
fn the_others_know_of_a_camera_while_it_is_there() {
    let (laptop, phone) = paired();
    assert!(laptop.node.peers()[0].camera);
    assert!(!phone.node.peers()[0].camera);
    let ask = Msg::CameraAsk { id: "c1".into(), hevc: true, halves: true, app: "Firefox".into() };
    assert!(laptop.node.send(phone.node.id(), ask.clone()));
    phone.wait("the question", |e| matches!(e, Event::Message { msg, .. } if msg == ask).then_some(()));
    phone.node.shutdown();
    laptop.wait("the phone to go", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
    assert!(!laptop.node.peers()[0].camera);
}

#[test]
fn how_a_device_is_doing_outlives_a_change_of_network() {
    let (laptop, phone) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, open) = way(laptop.node.port());
    paired_over(port, &laptop, &phone);
    let to = laptop.node.id();
    phone.node.send(to.clone(), Msg::Battery { percent: 120, charging: true });
    phone.node.send(to.clone(), Msg::Signal { bars: 9, kind: "a name that is far too long".into() });
    let sees = |what: &str, want: &dyn Fn(&wunoo_core::Peer) -> bool| {
        laptop.wait(what, |e| matches!(e, Event::Peers { peers } if peers.iter().any(want)).then_some(()))
    };
    let whole = |p: &wunoo_core::Peer| {
        p.signal.as_ref().is_some_and(|s| s.bars == 4 && s.kind == "a name that ")
            && (p.battery, p.charging) == (Some(100), true)
    };
    sees("its battery and signal", &whole);
    // The phone goes to another network. The laptop hears nothing of it until the phone calls from
    // there, and still knows then how it was doing.
    open.store(false, Relaxed);
    phone.node.network_changed();
    phone.node.pair_with_link(laptop.link()).unwrap();
    laptop.wait("the phone to call again", |e| match e {
        Event::Disconnected { .. } => panic!("it was gone in between"),
        e => matches!(e, Event::Connected { .. }).then_some(()),
    });
    assert!(whole(&laptop.node.peers()[0]));
    // Without a card, or as an airplane: nothing to show. Before the phone knows of its new
    // connection as well, it would still say so on the old one.
    phone.wait_connected();
    phone.node.send(to, Msg::Signal { bars: 0, kind: String::new() });
    sees("no signal", &|p| p.signal.is_none() && p.battery == Some(100));
}

#[test]
fn a_pointer_does_not_wait_for_pictures() {
    let (a, b) = paired();
    let (eyes, seen) = eyes(0);
    b.node.watch_screen(a.node.id(), "s1".into(), eyes);
    let show = a.node.show_screen(b.node.id(), "s1".into(), true, stage().0).unwrap();
    let next = || seen.recv_timeout(WAIT).unwrap().unwrap();
    show.shape(PointerShape { id: 9, hot_x: 3, hot_y: 4, png: b"arrow".to_vec() });
    assert_eq!(next(), (true, b"9arrow".to_vec()));
    // More than gets there at once.
    show.send(picture(true, vec![7; 6 << 20]));
    show.point(0.5, 0.25, 9);
    assert_eq!(next(), (false, b"0.5 0.25 9".to_vec()));
    assert_eq!(next().1.len(), 6 << 20);
    show.point(0.0, 0.0, 0);
    assert_eq!(next(), (false, b"0 0 0".to_vec()));
}

/// Says a tone on both sides for two seconds, a little at a time.
fn tone(voice: Arc<wunoo_core::Voice>, hz: f64) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let begin = Instant::now();
        let v = |i: usize| (10_000.0 * (i as f64 * hz * std::f64::consts::TAU / 48_000.0).sin()) as i16;
        for i in 0..200 {
            std::thread::sleep((begin + Duration::from_millis(i as u64 * 10)).saturating_duration_since(Instant::now()));
            assert!(voice.say((i * 480..(i + 1) * 480).flat_map(|i| [v(i); 2]).flat_map(i16::to_le_bytes).collect()));
        }
    })
}

/// How high the tone is that is heard there within the next seconds.
fn heard(ear: Arc<wunoo_core::Ear>) -> std::thread::JoinHandle<f64> {
    std::thread::spawn(move || {
        let (begin, mut all) = (Instant::now(), vec![]);
        while all.len() < 48_000 * 5 / 2 {
            std::thread::sleep((begin + Duration::from_millis(all.len() as u64 / 48)).saturating_duration_since(Instant::now()));
            all.extend(ear.next().chunks_exact(4).map(|b| i16::from_le_bytes([b[0], b[1]])));
        }
        let first = all.iter().position(|s| s.abs() > 1000).expect("something is heard");
        let last = all.iter().rposition(|s| s.abs() > 1000).unwrap();
        assert!((48 * 1800..48 * 2300).contains(&(last - first)), "for {} ms", (last - first) / 48);
        let tone = &all[first + 4800..last - 4800];
        let turns = tone.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
        turns as f64 / 2.0 / (tone.len() as f64 / 48_000.0)
    })
}

#[test]
fn a_microphone_is_heard_beside_what_is_played() {
    let (a, b) = paired();
    // One is seen and heard, and the other one has nothing to be seen.
    b.node.watch_screen(a.node.id(), "s1".into(), eyes(0).0);
    let (eyes, seen) = eyes(0);
    b.node.watch_screen(a.node.id(), "m1".into(), eyes);
    let screen = a.node.show_screen(b.node.id(), "s1".into(), true, stage().0).unwrap();
    let mic = a.node.show_screen(b.node.id(), "m1".into(), true, stage().0).unwrap();
    let (plays, hears) = (heard(b.node.hear(a.node.id())), heard(b.node.listen(a.node.id())));
    let says = [tone(screen.voice(), 440.0), tone(mic.microphone(), 1000.0)];
    says.into_iter().for_each(|s| s.join().unwrap());
    let (plays, hears) = (plays.join().unwrap(), hears.join().unwrap());
    // The computers that test it for other systems are busy, so there a part of it may be missing.
    let off = if cfg!(target_os = "linux") { 0.03 } else { 0.15 };
    assert!((plays / 440.0 - 1.0).abs() < off && (hears / 1000.0 - 1.0).abs() < off, "{plays} {hears}");
    drop(mic);
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), None);
}

/// If nothing but sound goes over a link, that has to notice that it works again.
#[test]
fn what_is_heard_goes_on_as_soon_as_the_link_does() {
    let (a, b) = (Dev::new("laptop"), Dev::new("phone"));
    let (port, open) = way(a.node.port());
    paired_over(port, &a, &b);
    b.node.watch_screen(a.node.id(), "m1".into(), eyes(0).0);
    let mic = a.node.show_screen(b.node.id(), "m1".into(), true, stage().0).unwrap();
    let ear = b.node.listen(a.node.id());
    let says = std::thread::spawn({
        let voice = mic.microphone();
        move || (0..6).for_each(|_| tone(voice.clone(), 1000.0).join().unwrap())
    });
    // From then on, how long it was silent each time.
    let (begin, mut parts, mut silent, mut gone) = (Instant::now(), 0, Duration::ZERO, vec![]);
    let mut listen = |until: Duration| {
        while begin.elapsed() < until {
            std::thread::sleep((begin + Duration::from_millis(parts * 20)).saturating_duration_since(Instant::now()));
            let loud = ear.next().chunks_exact(2).any(|b| i16::from_le_bytes([b[0], b[1]]).abs() > 3000);
            parts += 1;
            if !loud {
                silent += Duration::from_millis(20);
            } else if silent > Duration::from_millis(500) {
                gone.push(std::mem::take(&mut silent));
            } else {
                silent = Duration::ZERO;
            }
        }
    };
    listen(Duration::from_secs(2));
    for from in [2, 7] {
        open.store(false, Relaxed);
        listen(Duration::from_millis(from * 1000 + 3300));
        open.store(true, Relaxed);
        listen(Duration::from_secs(from + 5));
    }
    println!("silent for {gone:?}");
    assert!(gone.len() == 2 && gone.iter().all(|g| (3000..3900).contains(&g.as_millis())), "{gone:?}");
    drop(mic);
    let _ = says.join();
}

/// A loudspeaker with a clock of its own, on which each sample is heard `takes` after it was
/// handed over. When short tones began there, since `begin`, in milliseconds.
fn loudspeaker(ear: Arc<wunoo_core::Ear>, begin: Instant, takes: Duration, ppm: f64) -> std::thread::JoinHandle<Vec<f64>> {
    std::thread::spawn(move || {
        let (mut heard, mut starts, mut quiet) = (0u64, vec![], 0u64);
        let (mut dry, mut worst) = (0, Duration::ZERO);
        let first = Instant::now() + takes;
        let hz = 48_000.0 * (1.0 + ppm / 1e6);
        while begin.elapsed() < Duration::from_secs(8) {
            let at = first + Duration::from_secs_f64(heard as f64 / hz);
            let left = at.saturating_duration_since(Instant::now());
            if left > takes {
                std::thread::sleep(left - takes);
                continue;
            }
            let late = Instant::now().saturating_duration_since(at);
            if !late.is_zero() {
                (dry, worst) = (dry + 1, worst.max(late));
            }
            for s in ear.next_in(left.as_micros() as u32).chunks_exact(4) {
                if i16::from_le_bytes([s[0], s[1]]).unsigned_abs() > 3000 {
                    if quiet > 4800 {
                        starts.push(((first - begin).as_secs_f64() + heard as f64 / hz) * 1000.0);
                    }
                    quiet = 0;
                } else {
                    quiet += 1;
                }
                heard += 1;
            }
        }
        println!("{}; takes {takes:?}, ran dry {dry} times, by {worst:?} at most", ear.about());
        starts
    })
}

#[test]
fn several_devices_play_the_same_thing_at_the_same_moment() {
    // It takes a computer that gives each loudspeaker its turn in time, and all other tests run beside this one.
    assert!((0..3).any(|_| they_play_together()), "never at the same moment");
}

fn they_play_together() -> bool {
    let (a, b) = paired();
    let c = Dev::new("tablet");
    c.node.pair_with_link(a.link()).unwrap();
    c.wait_connected();
    a.wait_connected();
    let (begin, choir) = (Instant::now(), a.node.choir());
    // The Mac at GitHub wakes a thread up to 60 ms too late, many times in a second. A loudspeaker that holds
    // less runs dry then, and what it says about time is wrong. Programs that play are woken in another way.
    let more = if cfg!(target_os = "linux") { 0 } else { 60 };
    let own = loudspeaker(choir.own(), begin, Duration::from_millis(40 + more), 0.0);
    let others = [(&b, 25 + more, 90.0), (&c, 180, -90.0)].map(|(d, takes, ppm)| {
        d.node.watch_screen(a.node.id(), "p1".into(), eyes(0).0);
        let ear = d.node.play_along(a.node.id());
        choir.join(d.node.id(), a.node.show_screen(d.node.id(), "p1".into(), true, stage().0).unwrap());
        loudspeaker(ear, begin, Duration::from_millis(takes), ppm)
    });
    // A tone of a tenth of a second twice a second, on a computer that is a little uneven itself.
    let v = |i: usize| if i % 24_000 < 4800 { (10_000.0 * (i as f64 * 1000.0 * std::f64::consts::TAU / 48_000.0).cos()) as i16 } else { 0 };
    for i in 0..750 {
        std::thread::sleep((begin + Duration::from_millis(i as u64 * 10 + i as u64 % 3 * 2)).saturating_duration_since(Instant::now()));
        assert!(choir.say((i * 480..(i + 1) * 480).flat_map(|i| [v(i); 2]).flat_map(i16::to_le_bytes).collect()));
    }
    let own = own.join().unwrap();
    println!("{} ms later; {own:.1?}", choir.later());
    // The computers that test it for other systems are busy.
    let close = if cfg!(target_os = "linux") { 5.0 } else { 20.0 };
    let good = others.into_iter().filter_map(|o| {
        let o = o.join().unwrap();
        println!("{o:.1?}");
        let off: Vec<f64> = o.iter().filter_map(|t| own.iter().map(|w| t - w).min_by(|x, y| x.abs().total_cmp(&y.abs()))).collect();
        println!("{off:.1?}");
        (off.iter().filter(|d| d.abs() < close).count() >= 9).then_some(())
    });
    good.count() == 2
}

#[test]
fn what_is_heard_on_one_is_heard_where_its_screen_is_seen() {
    // The Mac at GitHub wakes a thread up to a fifth of a second too late, and no sound waits so long.
    let tries = if cfg!(target_os = "linux") { 1 } else { 3 };
    let heard = (1..=tries).any(|n| a_tone_is_heard().inspect_err(|e| println!("try {n}: {e}")).is_ok());
    assert!(heard, "it is not as it was said");
}

fn a_tone_is_heard() -> Result<(), String> {
    let (a, b) = paired();
    b.node.watch_screen(a.node.id(), "s1".into(), eyes(0).0);
    let show = a.node.show_screen(b.node.id(), "s1".into(), true, stage().0).unwrap();
    let (ear, voice) = (b.node.hear(a.node.id()), show.voice());
    let at = |begin: Instant, ms: usize| std::thread::sleep((begin + Duration::from_millis(ms as u64)).saturating_duration_since(Instant::now()));

    // A tone of 440 Hz for two seconds, as a microphone brings it: a little at a time.
    let says = std::thread::spawn(move || {
        let begin = Instant::now();
        let v = |i: usize| (10_000.0 * (i as f64 * 440.0 * std::f64::consts::TAU / 48_000.0).sin()) as i16;
        for i in 0..200 {
            at(begin, i * 10);
            assert!(voice.say((i * 480..(i + 1) * 480).flat_map(|i| [v(i), 0]).flat_map(i16::to_le_bytes).collect()));
        }
        voice
    });
    // Pictures do not hold it up.
    show.send(picture(true, vec![7; 6 << 20]));
    let (begin, mut heard) = (Instant::now(), vec![]);
    while heard.len() < 48_000 * 5 / 2 {
        at(begin, heard.len() / 48);
        heard.extend(ear.next().chunks_exact(4).map(|b| (i16::from_le_bytes([b[0], b[1]]), i16::from_le_bytes([b[2], b[3]]))));
    }
    let voice = says.join().unwrap();
    println!("{}", ear.about());

    drop(show);
    assert!(!voice.say(vec![0; 3840]), "nobody hears it any more");

    let first = heard.iter().position(|s| s.0.abs() > 1000).expect("something is heard");
    let last = heard.iter().rposition(|s| s.0.abs() > 1000).unwrap();
    let is = |good: bool, what: String| if good { Ok(()) } else { Err(what) };
    is(first < 48 * 400, format!("after {} ms", first / 48))?;
    is((48 * 1800..48 * 2300).contains(&(last - first)), format!("for {} ms", (last - first) / 48))?;
    // Up twice, and down twice, 440 times a second, on the left side only.
    let tone = &heard[first + 4800..last - 4800];
    let turns = tone.windows(2).filter(|w| (w[0].0 < 0) != (w[1].0 < 0)).count();
    let each = turns as f64 / (tone.len() as f64 / 48_000.0);
    is((850.0..910.0).contains(&each), format!("{each} turns a second"))?;
    is(tone.iter().all(|s| s.1.abs() < 1500), "it does not stay on its side".into())
}

#[test]
fn whoever_shows_can_stop_and_going_away_ends_it() {
    let (a, b) = paired();
    let (eyes1, seen) = eyes(0);
    b.node.watch_screen(a.node.id(), "s1".into(), eyes1);
    let show = a.node.show_screen(b.node.id(), "s1".into(), true, stage().0).unwrap();
    show.send(picture(true, vec![1]));
    assert!(seen.recv_timeout(WAIT).unwrap().is_some());
    show.stop();
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), None);

    // One that has begun, and one that was only asked for.
    let (eyes2, seen2) = eyes(0);
    let (eyes3, seen3) = eyes(0);
    b.node.watch_screen(a.node.id(), "s2".into(), eyes2);
    b.node.watch_screen(a.node.id(), "s3".into(), eyes3);
    let show = a.node.show_screen(b.node.id(), "s2".into(), true, stage().0).unwrap();
    show.send(picture(true, vec![1]));
    assert!(seen2.recv_timeout(WAIT).unwrap().is_some());
    a.node.shutdown();
    assert_eq!(seen2.recv_timeout(WAIT).unwrap(), None);
    assert_eq!(seen3.recv_timeout(WAIT).unwrap(), None);
    assert!(seen2.try_recv().is_err() && seen3.try_recv().is_err());
}

#[test]
fn pictures_nobody_asked_for_are_refused() {
    let (a, b) = paired();
    let c = Dev::new("other");
    c.node.pair_with_link(b.link()).unwrap();
    c.wait_connected();
    let (eyes, seen) = eyes(0);
    // It waits for those of c, not for those of a.
    b.node.watch_screen(c.node.id(), "s1".into(), eyes);
    for id in ["s1", "unknown"] {
        let (stage, told) = stage();
        let show = a.node.show_screen(b.node.id(), id.into(), true, stage).unwrap();
        show.send(picture(true, vec![1]));
        assert_eq!(told.recv_timeout(WAIT).unwrap(), Seen::End);
    }
    assert!(seen.try_recv().is_err());
    assert!(a.node.show_screen("nobody".into(), "s1".into(), true, stage().0).is_none());
}

/// How fast programs write there, a little or much at a time:
/// `cargo test --release -- --ignored --nocapture writing_on`.
#[test]
#[ignore]
fn writing_on() {
    logs();
    let (a, b) = paired();
    shares(&b, 10);
    b.node.share(b.dir.path().join("shared"), Arc::new(Keeps::default()), true);
    let on = b.node.id();
    a.node.runtime().block_on(async {
        for size in [4, 16, 64, 128, 256, 1024] {
            let name = size.to_string();
            a.node.make_there(&on, &name, false, WAIT).await.unwrap();
            let (w, some, start) = (a.node.write_there(&on, &name), vec![1; size * 1024], Instant::now());
            for i in 0..32 * 1024 / size {
                w.write((i * size * 1024) as u64, some.clone().into(), WAIT).await.unwrap();
            }
            w.settle(WAIT).await.unwrap();
            println!("{size} kB at a time: {:.0} MB/s", 32.0 / start.elapsed().as_secs_f64());
        }
    });
}

// Without a network

/// Two that know each other, but nothing leads from one to the other any more.
fn apart() -> (Dev, Dev) {
    let (a, b) = paired();
    let again = |d: Dev| {
        d.node.shutdown();
        let (name, dir, port) = (d.name.clone(), d.dir.clone(), d.node.port());
        drop(d);
        let file = dir.path().join("data/peers.json");
        let mut known: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        for p in known.as_object_mut().unwrap().values_mut() {
            p["addrs"] = serde_json::json!([]);
        }
        fs::write(&file, known.to_string()).unwrap();
        Dev::at(&name, dir, port)
    };
    (again(a), again(b))
}

/// Carries bytes between two devices as Bluetooth does, `pace` per second in each direction, until
/// it is told to stop.
fn air(a: &Dev, b: &Dev, pace: usize) -> (tokio::task::AbortHandle, [mpsc::Receiver<()>; 2]) {
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, duplex, split};
    async fn flow(mut from: impl AsyncRead + Unpin, mut to: impl AsyncWrite + Unpin, pace: usize) {
        let mut b = [0; 990];
        while let Ok(n @ 1..) = from.read(&mut b).await {
            tokio::time::sleep(Duration::from_secs_f64(n as f64 / pace as f64)).await;
            if to.write_all(&b[..n]).await.is_err() {
                break;
            }
        }
    }
    let ((x, near), (y, far)) = (duplex(8192), duplex(8192));
    let rt = a.node.runtime();
    let carry = rt.spawn(async move {
        let ((nr, nw), (fr, fw)) = (split(near), split(far));
        tokio::select! { _ = flow(nr, fw, pace) => {} _ = flow(fr, nw, pace) => {} }
    });
    let ends = [(a, x, Some(b.node.id())), (b, y, None)].map(|(d, by, to)| {
        let ((tx, rx), node) = (mpsc::channel(), d.node.clone());
        rt.spawn(async move {
            let r = node.through(by, to).await;
            tracing::debug!("it has ended: {r:?}");
            let _ = tx.send(());
        });
        rx
    });
    (carry.abort_handle(), ends)
}

fn by_bluetooth(d: &Dev) -> Option<bool> {
    d.node.peers().first().filter(|p| p.status == PeerStatus::Connected).map(|p| p.bluetooth)
}

/// A computer gets a webcam, and it is taken away again while the other one is out of reach.
#[test]
fn a_camera_may_come_and_go() {
    let (a, b) = paired();
    let has = |d: &Dev, of: &Dev| d.node.peers().iter().any(|p| p.id == of.node.id() && p.camera);
    assert!(!has(&b, &a) && has(&a, &b));
    a.node.set_camera(true);
    until("the camera to be there", || has(&b, &a));
    a.node.set_camera(false);
    until("the camera to be gone", || !has(&b, &a));
    b.node.set_camera(false);
    let c = Dev::new("tablet");
    c.node.pair_with_link(b.link()).unwrap();
    until("the third one", || c.node.peers().iter().any(|p| p.id == b.node.id() && p.status == PeerStatus::Connected));
    assert!(!has(&c, &b));
}

fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn where_there_is_no_network_something_slower_will_do() {
    let (a, b) = apart();
    let (stop, _ends) = air(&a, &b, 150_000);
    a.wait_connected();
    b.wait_connected();
    assert_eq!((by_bluetooth(&a), by_bluetooth(&b)), (Some(true), Some(true)));
    assert_eq!(a.node.way_to(&b.node.id()), None);

    // A file takes its time, but nobody has to wait for that.
    let f = a.dir.path().join("photo.jpg");
    let data: Vec<u8> = (0..600_000u32).map(|i| (i ^ (i >> 7)) as u8).collect();
    fs::write(&f, &data).unwrap();
    a.node.send_files(b.node.id(), sources_from_paths(&[f]).unwrap()).unwrap();
    let mut asked = None;
    let (mut took, mut saved) = (None, None);
    b.wait("the file, and what was said meanwhile", |e| {
        match e {
            Event::Transfer { update: u } if u.state == TransferState::Done => saved = u.saved.first().cloned(),
            Event::Transfer { update: u } if u.done_bytes > 100_000 && asked.is_none() => {
                asked = Some(Instant::now());
                assert!(a.node.send(b.node.id(), Msg::Clipboard { text: "olá".into() }));
            }
            Event::Message { msg: Msg::Clipboard { .. }, .. } => took = asked.map(|t: Instant| t.elapsed()),
            _ => {}
        }
        (saved.is_some() && took.is_some()).then_some(())
    });
    assert!(fs::read(saved.unwrap()).unwrap() == data);
    assert!(took.unwrap() < Duration::from_millis(1500), "it took {took:?}");

    // Another network does not matter to it.
    a.node.network_changed();
    a.node.addresses_changed();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!((by_bluetooth(&a), by_bluetooth(&b)), (Some(true), Some(true)));

    // They walk away from each other.
    let t = Instant::now();
    stop.abort();
    for d in [&a, &b] {
        d.wait("its end", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
    }
    assert!(t.elapsed() < Duration::from_secs(5), "that was only noticed after {:?}", t.elapsed());
}

#[test]
fn a_network_takes_over_from_something_slower() {
    let (a, b) = apart();
    let (_stop, ends) = air(&a, &b, 150_000);
    a.wait_connected();
    b.wait_connected();
    let (eyes, seen) = eyes(0);
    b.node.watch_screen(a.node.id(), "s1".into(), eyes);
    let (stage, told) = stage();
    let show = a.node.show_screen(b.node.id(), "s1".into(), true, stage).unwrap();
    show.send(picture(true, vec![1]));
    assert_eq!(seen.recv_timeout(WAIT).unwrap(), Some((true, vec![1])));
    // Now there is a way, and this is where it leads.
    assert!(a.node.send(b.node.id(), Msg::Here { addrs: vec![a.addr()] }));
    until("the network", || (by_bluetooth(&a), by_bluetooth(&b)) == (Some(false), Some(false)));
    // What is seen there goes on, and nobody is told that anybody was away.
    assert_eq!(told.recv_timeout(WAIT).unwrap(), Seen::KeyWanted);
    show.send(picture(true, vec![2]));
    loop {
        let next = seen.recv_timeout(WAIT).unwrap();
        if next == Some((true, vec![2])) {
            break;
        }
        // It has no pointer, so there is none to be told of again.
        assert_ne!(next, Some((false, b"0 0 0".to_vec())));
    }
    // The other one is of no more use.
    for e in ends {
        e.recv_timeout(Duration::from_secs(20)).unwrap();
    }
    assert_eq!((by_bluetooth(&a), by_bluetooth(&b)), (Some(false), Some(false)));

    // It comes too late, and nobody needs it.
    while a.events.try_recv().is_ok() {}
    let (_stop, ends) = air(&a, &b, 150_000);
    for e in ends {
        e.recv_timeout(Duration::from_secs(30)).unwrap();
    }
    assert!(!a.events.try_iter().any(|e| matches!(e, Event::Connected { .. } | Event::Disconnected { .. })));
    assert_eq!((by_bluetooth(&a), by_bluetooth(&b)), (Some(false), Some(false)));
}

#[test]
fn a_new_address_does_not_end_what_goes_through_the_others() {
    let (a, b) = paired();
    a.node.addresses_changed();
    b.node.addresses_changed();
    std::thread::sleep(Duration::from_millis(700));
    for d in [&a, &b] {
        assert!(!d.events.try_iter().any(|e| matches!(e, Event::Disconnected { .. })));
        assert_eq!(by_bluetooth(d), Some(false));
    }
}
