//! The camera of a phone for the programs of this computer. A phone is asked when one of them
//! looks, and has its camera back soon after none does.

use wunoo_core::say;

use super::*;
use crate::system::{screen::Eyes, webcam::{self, Card, Webcam}};

/// Programs look away for a moment when they want it a little different.
const LINGER: Duration = Duration::from_secs(4);
/// The question on the phone waits for a minute.
const PATIENCE: Duration = Duration::from_secs(70);
/// How soon a phone is asked again when its pictures end by themselves. By then it is known
/// whether it is gone.
const SOON: Duration = Duration::from_secs(1);
/// Once more does not help if they ended so soon.
const SHORT: Duration = Duration::from_secs(10);

pub enum News {
    /// This program looks, or none any more.
    Wanted(Option<String>),
    /// None has for a while, since the turn with this number.
    Left(u64),
    /// The first picture of the phone is there.
    Begun(String),
    /// No more of them come.
    Gone(String),
    /// Nothing comes from there for now, or something does again.
    Still(String, bool),
    /// The phone should have answered by now.
    Due(String),
    Again,
    /// The camera was set up, or taken `off` this computer, or something was in the way.
    Set { off: bool, error: Option<String>, reply: Option<Reply> },
}

#[derive(Default)]
pub(super) struct Camera {
    /// What programs see as a camera, if it was set up.
    device: Option<Webcam>,
    /// Somebody is asked for a password.
    busy: bool,
    /// The program that looks.
    wanted: Option<String>,
    /// Counts how often that has changed.
    turn: u64,
    live: Option<Live>,
    /// The phone it is about. No other one is asked while the same program looks.
    phone: Option<String>,
    /// The phone was asked in vain, or has ended it. It is not asked again by itself.
    over: bool,
    card: Option<Card>,
}

struct Live {
    id: String,
    peer: String,
    /// When there was something to see.
    begun: Option<Instant>,
    /// Its link is gone, and may come back.
    still: bool,
}

impl Camera {
    fn say(&mut self, card: Card) {
        if self.card.replace(card) != Some(card) && let Some(d) = &self.device {
            d.say(card);
        }
    }

    /// The phone whose pictures come.
    pub(super) fn with(&self) -> Option<&str> {
        self.live.as_ref().filter(|l| l.begun.is_some()).map(|l| l.peer.as_str())
    }

    /// Whether programs can choose it, and whether that is about to change.
    pub(super) fn set_up(&self) -> (bool, bool) {
        (self.device.is_some(), self.busy)
    }
}

impl App {
    pub(super) fn open_webcam(&mut self) {
        let tx = self.tx.clone();
        match Webcam::open(move |who| drop(tx.send(Input::Camera(News::Wanted(who))))) {
            Ok(d) => self.camera.device = d,
            Err(e) => tracing::warn!("programs cannot see the camera of a phone: {e:#}"),
        }
    }

    pub(super) fn on_camera(&mut self, n: News) {
        match n {
            News::Wanted(Some(app)) => {
                (self.camera.wanted, self.camera.turn) = (Some(app), self.camera.turn + 1);
                if self.camera.live.is_none() {
                    (self.camera.phone, self.camera.over) = (None, false);
                    self.ask_camera();
                }
            }
            News::Wanted(None) => {
                (self.camera.wanted, self.camera.turn) = (None, self.camera.turn + 1);
                self.camera_later(LINGER, News::Left(self.camera.turn));
            }
            News::Left(turn) => {
                if turn == self.camera.turn {
                    self.end_camera();
                    // The next one must not see what the last one saw.
                    self.camera.say(Card::Asks);
                }
            }
            News::Begun(id) => {
                let Some(l) = self.camera.live.as_mut().filter(|l| l.id == id) else { return };
                l.begun = Some(Instant::now());
                self.camera.card = None;
                // They have moved on to the program.
                let peer = l.peer.clone();
                self.close_camera_window(&peer);
            }
            News::Still(id, still) => {
                let Some(l) = self.camera.live.as_mut().filter(|l| l.id == id && l.begun.is_some()) else { return };
                l.still = still;
                if still {
                    self.camera.say(Card::Lost);
                } else {
                    // The next picture is there soon.
                    self.camera.card = None;
                }
            }
            News::Gone(id) => {
                let Some(l) = self.camera.live.take_if(|l| l.id == id) else { return };
                let online = self.online().any(|p| p.id == l.peer);
                if online && l.begun.is_none_or(|b| b.elapsed() < SHORT) {
                    self.node.send(l.peer, Msg::ScreenEnd { id, reason: String::new() });
                    self.camera.over = true;
                    self.camera.say(Card::Over);
                } else {
                    self.camera.say(Card::Lost);
                    self.camera_later(SOON, News::Again);
                }
            }
            News::Due(id) => {
                if let Some(l) = self.camera.live.as_ref().filter(|l| l.id == id && l.begun.is_none()) {
                    let text = say!("{} did not answer", self.name_of(&l.peer));
                    self.toast(text);
                    self.camera_off();
                }
            }
            News::Again => self.ask_camera(),
            News::Set { off, error, reply } => {
                self.camera.busy = false;
                self.open_webcam();
                let r = match error {
                    Some(e) => Err(e),
                    None if off && self.camera.device.is_some() => Err(say!("A program still uses that camera. It is gone when this computer starts again")),
                    None if off => Ok(say!("Programs on this computer no longer find the camera of your phone")),
                    None if self.camera.device.is_some() => Ok(say!("Choose \"Wunoo camera\" in any program, such as for a call in the browser")),
                    None => Err(say!("The camera was set up, but does not work. Restart Wunoo")),
                };
                match &r {
                    // The window that this began in need not be the one with the toasts.
                    Ok(t) if !off => self.popup(Popup { tag: "camera".into(), title: say!("Your phone can be a camera now"), body: t.to_string(), ..Default::default() }),
                    Ok(t) => self.toast(t.clone()),
                    Err(e) => self.toast(e.clone()),
                }
                if let Some(reply) = reply {
                    let _ = reply.send(r.map(Value::from));
                }
            }
        }
    }

    fn camera_later(&self, after: Duration, n: News) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(Input::Camera(n));
        });
    }

    /// Asks a phone for its camera, if a program wants one and there is a phone to ask.
    pub(super) fn ask_camera(&mut self) {
        let c = &self.camera;
        let Some(device) = c.device.as_ref().filter(|_| c.wanted.is_some() && c.live.is_none() && !c.over) else { return };
        let can = |p: &&Peer| is_online(p) && p.camera;
        let peer = match &c.phone {
            Some(id) => self.peers.iter().filter(can).find(|p| p.id == *id),
            None => self.phone().filter(can).or_else(|| self.peers.iter().find(can)),
        };
        let Some(peer) = peer.map(|p| p.id.clone()) else {
            return self.camera.say(if c.phone.is_some() { Card::Lost } else { Card::Away });
        };
        let id = handoff::new_id();
        let tell = |n: fn(String) -> News| {
            let (tx, id) = (self.tx.clone(), id.clone());
            move || drop(tx.send(Input::Camera(n(id.clone()))))
        };
        let still = {
            let (tx, id) = (self.tx.clone(), id.clone());
            move |on| drop(tx.send(Input::Camera(News::Still(id.clone(), on))))
        };
        self.node.watch_screen(peer.clone(), id.clone(), device.feed(tell(News::Begun), tell(News::Gone), still));
        self.camera.say(Card::Asks);
        if !self.node.send(peer.clone(), self.asking_for_camera(&id)) {
            self.node.stop_watching(id);
            return self.camera.say(Card::Away);
        }
        self.camera.phone = Some(peer.clone());
        self.camera.live = Some(Live { id: id.clone(), peer, begun: None, still: false });
        self.camera_later(PATIENCE, News::Due(id));
    }

    fn asking_for_camera(&self, id: &str) -> Msg {
        Msg::CameraAsk { id: id.into(), hevc: Eyes::know_hevc(), halves: true, app: self.camera_app() }
    }

    /// That phone is back, see [`App::ask_again`].
    pub(super) fn ask_camera_again(&self, peer: &str) {
        if let Some(l) = self.camera.live.as_ref().filter(|l| l.peer == peer && l.begun.is_none()) {
            self.node.send(peer.into(), self.asking_for_camera(&l.id));
        }
    }

    /// The phone has its camera back.
    fn end_camera(&mut self) {
        if let Some(l) = self.camera.live.take() {
            self.node.stop_watching(l.id.clone());
            self.node.send(l.peer, Msg::ScreenEnd { id: l.id, reason: String::new() });
        }
    }

    /// The user here has had enough, though the program has not.
    pub(super) fn camera_off(&mut self) {
        self.end_camera();
        self.camera.over = true;
        self.camera.say(Card::Over);
    }

    pub(super) fn camera_on(&mut self) {
        self.camera.over = false;
        self.ask_camera();
    }

    /// Refused or ended on the phone. False if it is not about this.
    pub(super) fn camera_ended(&mut self, peer: &str, id: &str, reason: &str) -> bool {
        let Some(l) = self.camera.live.take_if(|l| l.id == id && l.peer == peer) else { return false };
        self.node.stop_watching(l.id);
        self.camera.over = true;
        self.camera.say(Card::Over);
        if !reason.is_empty() {
            self.toast(reason);
        }
        true
    }

    /// The program that sees through the camera of this phone, or is about to.
    pub(super) fn camera_user(&self, peer: &str) -> Option<String> {
        self.camera.live.as_ref().filter(|l| l.peer == peer).map(|_| self.camera_app())
    }

    fn camera_app(&self) -> String {
        self.camera.wanted.clone().filter(|a| !a.is_empty()).unwrap_or(say!("A program"))
    }

    pub(super) fn camera_use(&self) -> Option<Lent> {
        let c = &self.camera;
        (c.wanted.is_some() || c.live.is_some()).then(|| Lent {
            app: self.camera_app(),
            device: c.phone.as_deref().map(|p| self.name_of(p)).unwrap_or_default(),
            state: match &c.live {
                Some(l) if l.still => "lost",
                Some(l) if l.begun.is_some() => "on",
                Some(_) => "asks",
                None if c.over => "over",
                None => "away",
            }
            .into(),
        })
    }

    pub(super) fn set_up_camera(&mut self, off: bool, reply: Option<Reply>) {
        if self.camera.busy {
            let text = say!("Your computer asks you something first. Its window may be behind another one");
            self.toast(text.clone());
            if let Some(r) = reply {
                let _ = r.send(Err(text));
            }
            return;
        }
        if !off && self.camera.device.is_some() && webcam::find().is_some() {
            // It may have been refused on the phone, and be wanted now after all.
            self.camera_on();
            if let Some(r) = reply {
                let _ = r.send(Ok(say!("It is set up already. Choose \"Wunoo camera\" in any program, such as for a call in the browser").into()));
            }
            return;
        }
        self.camera.busy = true;
        if !off && self.camera.device.is_none() && webcam::find().is_some() {
            // Somebody has set it up since Wunoo began.
            return self.on_camera(News::Set { off, error: None, reply });
        }
        // It cannot be changed while anybody has it, not even Wunoo.
        self.end_camera();
        (self.camera.device, self.camera.wanted, self.camera.card) = (None, None, None);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = if off { webcam::take_away().await } else { webcam::set_up().await };
            let _ = tx.send(Input::Camera(News::Set { off, error: r.err().map(|e| format!("{e:#}")), reply }));
        });
    }
}
