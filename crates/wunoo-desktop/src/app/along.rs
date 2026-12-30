//! One sound on several devices at the same moment: from here to others, or from another one to here.
//!
//! Nobody is asked first. All of them belong to the same person, nothing is seen or recorded, and
//! each says what it plays along with, and stops with one click.

use wunoo_core::{Choir, say};

use super::{microphone::Blind, *};
use crate::system::{sound, together::Together};

/// The message that this computer plays along.
pub(super) const ALONG: &str = "along";

/// Another device answers at once, or not at all.
const PATIENCE: Duration = Duration::from_secs(12);

pub enum News {
    /// What this computer plays goes to the others from now on, or it cannot.
    Open(Result<Together>),
    /// It does not any more.
    Failed(String),
    /// A device should have answered by now.
    Due(String),
    /// Nobody is there any more, on one side or the other.
    Over(String),
    /// Nothing can be heard here.
    Deaf(String, String),
}

/// A device that plays along with this one.
struct Other {
    id: String,
    peer: String,
    joined: bool,
}

/// This one plays along with that one.
struct With {
    id: String,
    peer: String,
    _going: sound::Going,
}

#[derive(Default)]
pub(super) struct Along {
    others: Vec<Other>,
    choir: Option<Arc<Choir>>,
    /// Hands on what is played here.
    together: Option<Together>,
    opens: bool,
    with: Option<With>,
}

struct Heard(UnboundedSender<Input>, String);

impl wunoo_core::Watched for Heard {
    fn on_key_wanted(&self) {}
    fn on_away(&self, _: bool) {}
    fn on_end(&self) {
        let _ = self.0.send(Input::Along(News::Over(self.1.clone())));
    }
}

impl App {
    /// `on` that device, or on all that can.
    pub(super) fn play_along(&mut self, on: Option<String>, yes: bool) -> Result<()> {
        if !yes {
            match on {
                Some(peer) => self.leave_out(&peer),
                None => self.end_along(),
            }
            return Ok(());
        }
        let could: Vec<String> = self.peers.iter().filter(|p| is_online(p) && p.along && on.as_ref().is_none_or(|o| *o == p.id)).map(|p| p.id.clone()).collect();
        if could.is_empty() {
            bail!(match on {
                Some(peer) => say!("{} cannot play along right now", self.name_of(&peer)),
                None => say!("No other device can play along right now"),
            });
        }
        // It would hear itself by way of the other one.
        self.no_longer_with();
        for peer in could {
            if self.along.others.iter().any(|o| o.peer == peer) {
                continue;
            }
            let id = handoff::new_id();
            self.node.send(peer.clone(), Msg::PlayAlong { id: id.clone() });
            along_later(&self.tx, PATIENCE, News::Due(id.clone()));
            self.along.others.push(Other { id, peer, joined: false });
        }
        Ok(())
    }

    /// That device is ready.
    pub(super) fn on_plays_along(&mut self, peer: &str, id: &str) {
        let Some(o) = self.along.others.iter_mut().find(|o| o.id == id && o.peer == peer && !o.joined) else {
            self.node.send(peer.into(), Msg::ScreenEnd { id: id.into(), reason: String::new() });
            return;
        };
        let Some(show) = self.node.show_screen(peer.into(), id.into(), true, Arc::new(Heard(self.tx.clone(), id.into()))) else { return };
        o.joined = true;
        let choir = self.along.choir.get_or_insert_with(|| self.node.choir()).clone();
        choir.join(peer.into(), show);
        if self.along.together.is_none() && !std::mem::replace(&mut self.along.opens, true) {
            let tx = self.tx.clone();
            tokio::task::spawn_blocking(move || {
                let failed = tx.clone();
                let t = Together::start(choir, move |why| drop(failed.send(Input::Along(News::Failed(why)))));
                let _ = tx.send(Input::Along(News::Open(t)));
            });
        }
    }

    pub(super) fn on_along(&mut self, n: News) {
        match n {
            News::Open(t) => {
                self.along.opens = false;
                match t {
                    // By now nobody may want it any more. It ends with this, which takes a moment.
                    Ok(t) if self.along.others.is_empty() => drop(tokio::task::spawn_blocking(move || drop(t))),
                    Ok(t) => self.along.together = Some(t),
                    Err(e) => self.along_failed(format!("{e:#}")),
                }
            }
            News::Failed(why) => self.along_failed(why),
            News::Due(id) => {
                if let Some(o) = self.along.others.iter().find(|o| o.id == id && !o.joined) {
                    let peer = o.peer.clone();
                    self.toast(say!("{} did not answer", self.name_of(&peer)));
                    self.leave_out(&peer);
                }
            }
            News::Over(id) => {
                self.along.others.retain(|o| o.id != id);
                if self.along.with.take_if(|w| w.id == id).is_some() {
                    self.close_popup(ALONG.into());
                }
                self.nobody_along();
            }
            News::Deaf(id, why) => {
                if self.along.with.as_ref().is_some_and(|w| w.id == id) {
                    self.toast(why);
                    self.no_longer_with();
                }
            }
        }
    }

    fn along_failed(&mut self, why: String) {
        tracing::warn!("nobody plays along: {why}");
        if !self.along.others.is_empty() {
            self.toast(say!("What this computer plays cannot be heard elsewhere right now"));
        }
        self.end_along();
    }

    /// Another device wants to be heard here as well.
    pub(super) fn on_play_along(&mut self, peer: String, id: String) {
        // One of the two has to begin.
        self.end_along();
        self.no_longer_with();
        let (tx, over) = (self.tx.clone(), id.clone());
        self.node.watch_screen(peer.clone(), id.clone(), Arc::new(Blind(Box::new(move || {
            let _ = tx.send(Input::Along(News::Over(over.clone())));
        }))));
        let ear = self.node.play_along(peer.clone());
        let (tx, deaf) = (self.tx.clone(), id.clone());
        let going = sound::hear_along(ear, &self.name_of(&peer), move |why| drop(tx.send(Input::Along(News::Deaf(deaf, why)))));
        self.along.with = Some(With { id: id.clone(), peer: peer.clone(), _going: going });
        self.popup(Popup {
            tag: ALONG.into(),
            title: say!("This computer plays along with {}", self.name_of(&peer)),
            body: say!("At the same moment, until you stop it here or there."),
            actions: vec![("stop".into(), say!("Stop"))],
            ..Default::default()
        });
        self.node.send(peer, Msg::PlaysAlong { id });
    }

    /// Ended or refused there. False if it is not about this.
    pub(super) fn along_ended(&mut self, peer: &str, id: &str, reason: &str) -> bool {
        let ours = self.along.others.iter().any(|o| o.id == id && o.peer == peer) || self.along.with.as_ref().is_some_and(|w| w.id == id && w.peer == peer);
        if ours {
            self.node.stop_watching(id.into());
            if let Some(c) = self.along.choir.as_ref().filter(|_| self.along.others.iter().any(|o| o.id == id)) {
                c.leave(peer.into());
            }
            self.on_along(News::Over(id.into()));
            if !reason.is_empty() {
                self.toast(reason);
            }
        }
        ours
    }

    fn leave_out(&mut self, peer: &str) {
        let Some(i) = self.along.others.iter().position(|o| o.peer == peer) else { return };
        let o = self.along.others.remove(i);
        if let Some(c) = &self.along.choir {
            c.leave(o.peer.clone());
        }
        self.node.send(o.peer, Msg::ScreenEnd { id: o.id, reason: String::new() });
        self.nobody_along();
    }

    /// Once nobody else is left, this computer is heard as always.
    fn nobody_along(&mut self) {
        if self.along.others.is_empty() {
            self.along.choir = None;
            if let Some(t) = self.along.together.take() {
                tokio::task::spawn_blocking(move || drop(t));
            }
        }
    }

    /// Both ways.
    pub(super) fn end_along(&mut self) {
        while let Some(o) = self.along.others.first() {
            let peer = o.peer.clone();
            self.leave_out(&peer);
        }
    }

    pub(super) fn no_longer_with(&mut self) {
        if let Some(w) = self.along.with.take() {
            self.close_popup(ALONG.into());
            self.node.stop_watching(w.id.clone());
            self.node.send(w.peer, Msg::ScreenEnd { id: w.id, reason: String::new() });
        }
    }

    pub(super) fn along_view(&self) -> view::Along {
        let a = &self.along;
        let on = |p: &&Peer| a.others.iter().find(|o| o.peer == p.id);
        let could = self.peers.iter().filter(|p| p.status != PeerStatus::Nearby && (is_online(p) && p.along || on(p).is_some()));
        view::Along {
            with: a.with.as_ref().map(|w| self.name_of(&w.peer)).unwrap_or_default(),
            on: !a.others.is_empty(),
            joins: a.together.as_ref().is_none_or(Together::joins),
            others: could.map(|p| (p.id.clone(), p.name.clone(), on(&p).is_some())).collect(),
        }
    }
}

fn along_later(tx: &UnboundedSender<Input>, after: Duration, n: News) {
    let tx = tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        let _ = tx.send(Input::Along(n));
    });
}
