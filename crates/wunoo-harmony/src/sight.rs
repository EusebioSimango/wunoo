//! Seeing the screen of another device, or through its camera. The app says where on the display it wants
//! the pictures, and they go there without ever passing through JavaScript.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use serde::Deserialize;
use serde_json::{Value, json};
use wunoo_core::{MouseButton, Msg, Node, screen::{Hand, Picture, PointerShape, Viewer}};

use crate::{Tell, media::{self, Decoder, Speaker}, written};

type Kind = (u16, u16, bool);

struct Now {
    /// Where to show it, by the number that HarmonyOS has for that.
    surface: Option<u64>,
    decoder: Option<(Kind, Decoder)>,
    /// As far as the app was told.
    size: (u16, u16),
}

struct Eyes {
    id: String,
    tell: Tell,
    now: Mutex<Now>,
}

impl Eyes {
    fn say(&self, what: &Value) {
        let mut all = json!({ "e": "sight", "id": self.id });
        if let (Value::Object(all), Value::Object(what)) = (&mut all, what) {
            all.extend(what.clone());
        }
        (self.tell)(all.to_string());
    }

    fn now(&self) -> std::sync::MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Viewer for Eyes {
    fn on_picture(&self, p: Picture, last: bool) -> bool {
        let mut now = self.now();
        let kind = (p.width, p.height, p.hevc);
        if p.key && now.size != (p.width, p.height) {
            now.size = (p.width, p.height);
            self.say(&json!({ "width": p.width, "height": p.height }));
        }
        // Nobody looks. There will be a new beginning when somebody does.
        let Some(surface) = now.surface else { return true };
        if p.key && now.decoder.as_ref().is_some_and(|(k, _)| *k != kind) {
            now.decoder = None;
        }
        if now.decoder.is_none() {
            if !p.key {
                return false;
            }
            match Decoder::open(surface, kind) {
                Ok(d) => now.decoder = Some((kind, d)),
                Err(e) => {
                    self.say(&json!({ "problem": format!("{e:#}") }));
                    // Asking for more would not help.
                    return true;
                }
            }
        }
        if now.decoder.as_ref().is_some_and(|(_, d)| d.put(&p.data, p.key, last)) {
            return true;
        }
        // What was lost would be missed by all that follows.
        now.decoder = None;
        false
    }

    fn on_shape(&self, s: PointerShape) {
        #[derive(serde::Serialize)]
        struct Shape<'a> {
            e: &'static str,
            id: &'a str,
            shape: u32,
            hot: (u16, u16),
            /// Its width and height.
            size: (u32, u32),
            png: serde_bytes::ByteBuf,
        }
        // Each PNG begins with that.
        let side = |at: usize| s.png.get(at..at + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        let all = Shape { e: "sight", id: &self.id, shape: s.id, hot: (s.hot_x, s.hot_y), size: (side(16), side(20)), png: serde_bytes::ByteBuf::from(s.png) };
        if let Ok(all) = written(&all) {
            (self.tell)(all);
        }
    }

    fn on_pointer(&self, x: f32, y: f32, shape: u32) {
        self.say(&json!({ "pointer": [x, y], "shape": shape }));
    }

    fn on_quiet(&self, quiet: bool) {
        self.say(&json!({ "quiet": quiet }));
    }

    fn on_end(&self) {
        self.now().decoder = None;
        self.say(&json!({ "over": true }));
    }
}

struct Sight {
    peer: String,
    eyes: Arc<Eyes>,
    hand: Option<Arc<Hand>>,
    speaker: Option<Speaker>,
}

/// What fingers, a mouse and keys do there, in the words of [`Hand`].
#[derive(Deserialize)]
#[serde(tag = "a", rename_all = "snake_case")]
pub enum Act {
    Hold { with: u8 },
    Go { x: f32, y: f32 },
    Touch { x: f32, y: f32, button: MouseButton, down: bool },
    Fling { x: f32, y: f32, vx: f32, vy: f32 },
    Both { x: f32, y: f32, x2: f32, y2: f32 },
    BothUp,
    LetGo,
    Pull { x: f32, y: f32, dx: f32, dy: f32 },
    Turn { x: f32, y: f32, dx: f32, dy: f32 },
    Write { text: String },
    Press { key: u32, with: u8 },
}

/// All that is looked at from here.
#[derive(Default)]
pub struct Sights(Mutex<HashMap<String, Sight>>);

impl Sights {
    fn all(&self) -> std::sync::MutexGuard<'_, HashMap<String, Sight>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `size`: how many dots the display has. False if that device is not there.
    pub fn watch(&self, node: &Node, tell: &Tell, peer: String, id: String, camera: bool, size: (u32, u32)) -> bool {
        let eyes = Arc::new(Eyes { id: id.clone(), tell: tell.clone(), now: Mutex::new(Now { surface: None, decoder: None, size: (0, 0) }) });
        node.watch_screen(peer.clone(), id.clone(), eyes.clone());
        self.all().insert(id.clone(), Sight { peer: peer.clone(), eyes, hand: None, speaker: None });
        let hevc = media::knows_hevc();
        let ask = if camera {
            Msg::CameraAsk { id: id.clone(), hevc, halves: false, app: String::new() }
        } else {
            Msg::ScreenAsk { id: id.clone(), hevc, pointer: true, halves: false, width: size.0.max(size.1), height: size.0.min(size.1) }
        };
        let asked = node.send(peer, ask);
        if !asked {
            self.close(node, &id);
        }
        asked
    }

    /// Plays what that device does, at the same moment as all others that do. There is nothing to see.
    pub fn along(&self, node: &Node, tell: &Tell, peer: String, id: String) -> bool {
        let eyes = Arc::new(Eyes { id: id.clone(), tell: tell.clone(), now: Mutex::new(Now { surface: None, decoder: None, size: (0, 0) }) });
        node.watch_screen(peer.clone(), id.clone(), eyes.clone());
        let speaker = Speaker::open(node.play_along(peer.clone())).ok();
        let plays = speaker.is_some();
        self.all().insert(id.clone(), Sight { peer: peer.clone(), eyes, hand: None, speaker });
        let ready = plays && node.send(peer, Msg::PlaysAlong { id: id.clone() });
        if !ready {
            self.close(node, &id);
        }
        ready
    }

    /// Where to show it, or nowhere for now. After that nothing is drawn on the old one any more.
    pub fn surface(&self, node: &Node, id: &str, surface: Option<u64>) {
        let Some(eyes) = self.all().get(id).map(|s| s.eyes.clone()) else { return };
        {
            let mut now = eyes.now();
            if now.surface == surface {
                return;
            }
            now.decoder = None;
            now.surface = surface;
        }
        if surface.is_some() {
            node.refresh_screen(id.to_owned());
        }
    }

    /// Whether that device lets itself be used.
    pub fn hands(&self, node: &Node, id: &str, on: bool) {
        if let Some(s) = self.all().get_mut(id) {
            if !on {
                s.hand = None;
            } else if s.hand.is_none() {
                s.hand = Some(node.use_screen(s.peer.clone(), id.to_owned()));
            }
        }
    }

    pub fn act(&self, id: &str, what: Act) {
        let Some(hand) = self.all().get(id).and_then(|s| s.hand.clone()) else { return };
        match what {
            Act::Hold { with } => hand.hold(with),
            Act::Go { x, y } => hand.go(x, y),
            Act::Touch { x, y, button, down } => hand.touch(x, y, button, down),
            Act::Fling { x, y, vx, vy } => hand.fling(x, y, vx, vy),
            Act::Both { x, y, x2, y2 } => hand.both(x, y, x2, y2),
            Act::BothUp => hand.both_up(),
            Act::LetGo => hand.let_go(),
            Act::Pull { x, y, dx, dy } => hand.pull(x, y, dx, dy),
            Act::Turn { x, y, dx, dy } => hand.turn(x, y, dx, dy),
            Act::Write { text } => hand.write(text),
            Act::Press { key, with } => hand.press(key, with),
        }
    }

    /// Whether what is heard there is played here.
    pub fn hear(&self, node: &Node, id: &str, on: bool) -> anyhow::Result<()> {
        let mut all = self.all();
        let Some(s) = all.get_mut(id) else { return Ok(()) };
        if !on {
            s.speaker = None;
        } else if s.speaker.is_none() {
            s.speaker = Some(Speaker::open(node.hear(s.peer.clone()))?);
        }
        Ok(())
    }

    pub fn close(&self, node: &Node, id: &str) {
        let Some(s) = self.all().remove(id) else { return };
        if let Some(h) = &s.hand {
            h.let_go();
        }
        node.stop_watching(id.to_owned());
        node.send(s.peer.clone(), Msg::ScreenEnd { id: id.to_owned(), reason: String::new() });
        s.eyes.now().decoder = None;
    }

    pub fn close_all(&self, node: &Node) {
        let ids: Vec<String> = self.all().keys().cloned().collect();
        ids.iter().for_each(|id| self.close(node, id));
    }
}
