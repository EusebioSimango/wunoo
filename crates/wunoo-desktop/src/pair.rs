//! Two devices that know each other, for tests.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Duration,
};

use parking_lot::Mutex;
use wunoo_core::{DeviceKind, Event, EventSink, Keeper, Node, NodeConfig};

struct Sink(Mutex<mpsc::Sender<Event>>);
impl EventSink for Sink {
    fn on_event(&self, e: Event) {
        let _ = self.0.lock().send(e);
    }
}

/// Has a folder for its bin.
pub struct Keeps(pub PathBuf);
impl Keeper for Keeps {
    fn preview(&self, file: String, side: u32) -> Option<Vec<u8>> {
        file.ends_with(".mp4").then(|| format!("{side} dots").into())
    }

    fn changed(&self, _: String) {}

    fn bin(&self, file: String) -> Option<String> {
        let to = self.0.join(Path::new(&file).file_name()?);
        fs::rename(file, &to).ok()?;
        Some(to.to_str()?.into())
    }

    fn take_back(&self, binned: String, to: String) -> bool {
        fs::rename(binned, to).is_ok()
    }
}

pub fn device(dir: &Path, name: &str) -> (Arc<Node>, mpsc::Receiver<Event>) {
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
        microphone: false,
        along: false,
    };
    (Node::start(cfg, Arc::new(Sink(Mutex::new(tx)))).unwrap(), rx)
}

/// A laptop and a phone that know each other, and the phone shares the folder `shared`.
pub fn two(t: &Path, changes: bool) -> (Arc<Node>, Arc<Node>) {
    let ((a, heard), (b, _b)) = (device(t, "laptop"), device(t, "phone"));
    fs::create_dir(t.join("bin")).unwrap();
    b.share(t.join("shared"), Arc::new(Keeps(t.join("bin"))), changes);
    b.pair_with_link(format!("{}&a=127.0.0.1:{}", a.create_pair_link(), a.port())).unwrap();
    while !matches!(heard.recv_timeout(Duration::from_secs(20)).unwrap(), Event::Connected { .. }) {}
    (a, b)
}

/// A file with short tones, a tenth of a second twice a second.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn tones(seconds: u32) -> Vec<u8> {
    let n = seconds * 48_000;
    let mut b = b"RIFF".to_vec();
    b.extend((36 + n * 4).to_le_bytes());
    b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    b.extend(48_000u32.to_le_bytes());
    b.extend(192_000u32.to_le_bytes());
    b.extend(b"\x04\0\x10\0data");
    b.extend((n * 4).to_le_bytes());
    for i in 0..n {
        let v = if i % 24_000 < 4800 { ((f64::from(i) * 1000.0 * std::f64::consts::TAU / 48_000.0).cos() * 9830.0) as i16 } else { 0 };
        b.extend([v, v].iter().flat_map(|v| v.to_le_bytes()));
    }
    b
}
