//! The app for HarmonyOS on one side, as far as it can be had without HarmonyOS, and any other device.

use std::{
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tempfile::TempDir;
use wunoo_core::Node;

struct Device {
    node: std::sync::Arc<Node>,
    hears: Receiver<Value>,
    home: TempDir,
}

impl Device {
    fn new(name: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let (tx, hears) = channel();
        let at = |f: &str| home.path().join(f).to_str().unwrap().to_owned();
        let config = json!({ "data_dir": at("data"), "download_dir": at("gets"), "name": name, "kind": "phone", "os": "HarmonyOS" });
        let node = wunoo_harmony::start(&config.to_string(), move |s| drop(tx.send(serde_json::from_str(&s).unwrap()))).unwrap();
        Self { node, hears, home }
    }

    fn ask(&self, what: Value) -> Value {
        serde_json::from_str(&wunoo_harmony::ask(&self.node, &what.to_string()).unwrap()).unwrap()
    }

    fn hear(&self, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let v = self.hears.recv_timeout(left).unwrap_or_else(|_| panic!("never heard: {what}"));
            if is(&v) {
                return v;
            }
        }
    }
}

#[test]
fn it_pairs_talks_and_sends() {
    let (a, b) = (Device::new("Huawei"), Device::new("Laptop"));
    let link = b.ask(json!({ "do": "link" }));
    a.ask(json!({ "do": "pair_with", "text": link }));
    let (at, bt) = (a.ask(json!({ "do": "id" })), b.ask(json!({ "do": "id" })));
    a.hear("b is there", |v| v["e"] == "connected" && v["peer"] == bt);
    b.hear("a is there", |v| v["e"] == "connected" && v["peer"] == at);
    let peers = a.hear("who is there", |v| v["e"] == "peers" && v["peers"][0]["status"] == "connected");
    assert_eq!((&peers["peers"][0]["name"], &peers["peers"][0]["kind"]), (&json!("Laptop"), &json!("phone")));

    // A picture is one text, and what the app says comes back the same.
    let news = wunoo_core::Msg::NotificationPosted {
        n: wunoo_core::Notification { key: "k".into(), title: "Rui".into(), icon: Some(vec![1, 2, 255]), ..Default::default() },
    };
    assert!(b.node.send(at.as_str().unwrap().to_owned(), news));
    let got = a.hear("the message", |v| v["e"] == "message" && v["msg"]["t"] == "notification_posted");
    assert_eq!((&got["msg"]["n"]["title"], &got["msg"]["n"]["icon"]), (&json!("Rui"), &json!("AQL/")));
    assert_eq!(a.ask(json!({ "do": "send", "peer": bt, "msg": { "t": "ring", "on": true } })), json!(true));
    b.hear("that it is to ring", |v| v["msg"]["t"] == "ring" && v["msg"]["on"] == true);

    let file = a.home.path().join("letter.txt");
    std::fs::write(&file, "dear all").unwrap();
    a.ask(json!({ "do": "send_files", "peer": bt, "files": [{ "name": "letter.txt", "size": 8, "path": file }] }));
    let done = b.hear("the file", |v| v["e"] == "transfer" && v["state"] == "done");
    assert_eq!(std::fs::read_to_string(done["saved"][0].as_str().unwrap()).unwrap(), "dear all");
}

#[test]
fn what_makes_no_sense_is_an_error_and_nothing_else() {
    let a = Device::new("Huawei");
    for bad in ["", "{}", r#"{"do":"fly"}"#, r#"{"do":"send","peer":"x"}"#] {
        assert!(wunoo_harmony::ask(&a.node, bad).is_err(), "{bad:?}");
    }
    assert_eq!(a.ask(json!({ "do": "send", "peer": "nobody", "msg": { "t": "ring", "on": true } })), json!(false));
}

/// The app writes them by hand, and nobody there would notice a wrong name.
#[test]
fn all_that_the_app_says_is_understood() {
    let samples = [
        json!({ "t": "battery", "percent": 80, "charging": true }),
        json!({ "t": "media", "players": [] }),
        json!({ "t": "media_command", "player": "p", "action": "play_pause" }),
        json!({ "t": "media_command", "player": "p", "action": "next" }),
        json!({ "t": "media_command", "player": "p", "action": "previous" }),
        json!({ "t": "handoff_request", "player": "p" }),
        json!({ "t": "handoff_result", "id": "1", "ok": false, "detail": "" }),
        json!({ "t": "ring", "on": true }),
        json!({ "t": "clipboard", "text": "a" }),
        json!({ "t": "problem", "text": "a" }),
        json!({ "t": "screen_end", "id": "1", "reason": "a" }),
        json!({ "t": "news_ask", "on": true }),
        json!({ "t": "notification_act", "key": "k", "action": "1", "text": "a" }),
        json!({ "t": "notification_dismiss", "key": "k" }),
        json!({ "t": "call_answer" }),
        json!({ "t": "call_end" }),
        json!({ "t": "call_silence" }),
        json!({ "t": "folder_ask", "path": "a/b", "find": "" }),
        json!({ "t": "folder", "path": "", "find": "", "allowed": false }),
        json!({ "t": "file_want", "path": "a/b.txt" }),
        json!({ "t": "preview_ask", "path": "a/b.jpg" }),
        json!({ "t": "photos", "allowed": false }),
    ];
    for s in &samples {
        // What it does not know becomes something that says nothing.
        let known: wunoo_core::Msg = serde_json::from_value(s.clone()).unwrap_or_else(|e| panic!("{s}: {e}"));
        assert_eq!(serde_json::to_value(&known).unwrap()["t"], s["t"], "{s}");
    }
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/harmony/entry/src/main/ets");
    let mut said = 0;
    for f in ["parts/Wunoo.ets", "parts/News.ets", "pages/Index.ets"] {
        let text = std::fs::read_to_string(folder.join(f)).unwrap();
        for m in text.split("{ t: '").skip(1).chain(text.split("\n      t: '").skip(1)) {
            let name = m.split('\'').next().unwrap();
            assert!(samples.iter().any(|s| s["t"] == name), "{f} says {name:?}, which is not tried here");
            said += 1;
        }
    }
    assert!(said > 12, "{said}");
}
