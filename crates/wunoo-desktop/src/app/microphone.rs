//! The microphones of other devices for the programs of this computer. A device is asked when a
//! program records, and has its microphone back soon after none does.

use wunoo_core::say;

use super::*;
use crate::system::{microphone::{Microphone, News as Heard}, volume};

/// Programs let go for a moment when they want it a little different.
const LINGER: Duration = Duration::from_secs(4);
/// The question there waits for a minute.
const PATIENCE: Duration = Duration::from_secs(70);
/// One that is out of reach is often back soon, and programs had better not lose it for that.
const STAYS: Duration = Duration::from_secs(120);
/// How soon a device is asked again when it is no longer heard. By then it is known whether it is
/// gone.
const SOON: Duration = Duration::from_secs(1);
/// Once more does not help if it ended so soon.
const SHORT: Duration = Duration::from_secs(10);
/// It says once a second at least that it is there. Some of that may get lost.
const STILL: Duration = Duration::from_secs(3);
/// The sound system may start again.
const AGAIN: Duration = Duration::from_secs(10);

/// About the microphone of one device.
pub enum News {
    /// Programs can find it from now on, or they cannot.
    There(Result<Microphone>),
    Program(Heard),
    /// No program has recorded for a while, since the turn with this number.
    Left(u64),
    /// Nothing is heard from there any more.
    Over(String),
    /// Nothing comes from there for now, or something does again.
    Still(String, bool),
    /// Somebody there should have answered by now.
    Due(String),
    /// It is time to look again whether it is there, and wanted.
    Look,
    /// The sound system does not take it for all programs.
    NotUsual,
}

#[derive(Default)]
pub(super) struct Microphones {
    all: BTreeMap<String, One>,
    /// The device whose microphone all programs use that have not chosen one themselves.
    usual: Option<String>,
}

#[derive(Default)]
struct One {
    /// What programs find.
    device: Option<Microphone>,
    /// That is about to be there.
    opens: bool,
    /// It has been out of reach since then.
    away: Option<Instant>,
    /// The program that records.
    wanted: Option<String>,
    /// Counts how often that has changed.
    turn: u64,
    live: Option<Live>,
    /// It was refused there, or ended. It is not asked for again by itself.
    over: bool,
}

impl One {
    /// The program, as others are told of it.
    fn app(&self) -> String {
        self.wanted.clone().filter(|a| !a.is_empty()).unwrap_or(say!("A program"))
    }
}

struct Live {
    id: String,
    /// When it was agreed to there, and whether anything is to be heard now.
    begun: Option<Instant>,
    heard: bool,
    /// Its link is gone, and may come back.
    still: bool,
}

/// There is nothing to be seen, only to be heard.
pub(super) struct Blind(pub(super) Box<dyn Fn() + Send + Sync>);

impl Viewer for Blind {
    fn on_picture(&self, _: Picture, _: bool) -> bool {
        true
    }
    fn on_shape(&self, _: PointerShape) {}
    fn on_pointer(&self, _: f32, _: f32, _: u32) {}
    fn on_quiet(&self, _: bool) {}
    fn on_end(&self) {
        (self.0)();
    }
}

impl App {
    /// Programs find the microphones of the devices that are within reach, and no others.
    pub(super) fn look_at_microphones(&mut self) {
        let on = self.settings.microphones;
        let there: BTreeMap<String, String> =
            self.peers.iter().filter(|p| on && is_online(p) && p.microphone).map(|p| (p.id.clone(), p.name.clone())).collect();
        for (id, name) in &there {
            let one = self.microphones.all.entry(id.clone()).or_default();
            one.away = None;
            if one.device.is_none() && !one.opens {
                one.opens = true;
                let (id, about, tx) = (id.clone(), say!("Microphone of {}", name), self.tx.clone());
                tokio::task::spawn_blocking(move || {
                    let (to, news) = (id.clone(), tx.clone());
                    let r = Microphone::new(&id, &about, move |n| drop(news.send(Input::Microphone(to.clone(), News::Program(n)))));
                    let _ = tx.send(Input::Microphone(id, News::There(r)));
                });
            }
        }
        let ours: HashSet<&String> = self.peers.iter().filter(|p| p.status != PeerStatus::Nearby).map(|p| &p.id).collect();
        let mut gone = vec![];
        for (id, one) in self.microphones.all.iter_mut().filter(|(id, _)| !there.contains_key(*id)) {
            let since = *one.away.get_or_insert_with(|| {
                microphone_later(&self.tx, id, STAYS, News::Look);
                Instant::now()
            });
            // A program that has chosen it would go on with another one, and nobody would notice.
            let usual = self.microphones.usual.as_ref() == Some(id);
            if !on || !ours.contains(id) || since.elapsed() >= STAYS && (usual || one.wanted.is_none()) {
                gone.push(id.clone());
            }
        }
        for id in gone {
            if self.usual_microphone(&id) {
                self.toast(say!("{} is out of reach. Programs hear this computer again", self.name_of(&id)));
            }
            self.end_microphone(&id);
            self.microphones.all.remove(&id);
        }
        // A program may wait for one that is back.
        for id in there.into_keys() {
            self.ask_microphone(&id);
        }
    }

    pub(super) fn on_microphone(&mut self, of: String, n: News) {
        let Some(one) = self.microphones.all.get_mut(&of) else { return };
        match n {
            News::There(r) => {
                one.opens = false;
                match r {
                    Ok(d) => one.device = Some(d),
                    Err(e) => tracing::debug!("programs cannot find the microphone of another device: {e:#}"),
                }
            }
            News::Program(Heard::Wanted(app)) => {
                tracing::debug!(app, "records with the microphone of another device");
                one.turn += 1;
                one.wanted = app;
                if one.wanted.is_none() {
                    return microphone_later(&self.tx, &of, LINGER, News::Left(one.turn));
                }
                if one.live.is_none() {
                    one.over = false;
                    self.ask_microphone(&of);
                }
            }
            News::Program(Heard::Gone) => {
                (one.device, one.wanted) = (None, None);
                self.end_microphone(&of);
                microphone_later(&self.tx, &of, AGAIN, News::Look);
            }
            News::Left(turn) => {
                if turn == one.turn {
                    self.end_microphone(&of);
                    // Its device may have been out of reach for long, and only waited for this.
                    self.look_at_microphones();
                }
            }
            News::Over(id) => {
                let Some(l) = one.live.take_if(|l| l.id == id) else { return };
                if let Some(d) = &one.device {
                    d.plays(None);
                }
                if self.peers.iter().any(|p| p.id == of && is_online(p)) && l.begun.is_none_or(|b| b.elapsed() < SHORT) {
                    one.over = true;
                    self.node.send(of, Msg::ScreenEnd { id, reason: String::new() });
                } else {
                    microphone_later(&self.tx, &of, SOON, News::Look);
                }
            }
            News::Still(id, still) => {
                if let Some(l) = one.live.as_mut().filter(|l| l.id == id) {
                    l.still = still;
                }
            }
            News::Due(id) => {
                if one.live.as_ref().is_some_and(|l| l.id == id && l.begun.is_none()) {
                    let text = say!("{} did not answer", self.name_of(&of));
                    self.toast(text);
                    self.microphone_off();
                }
            }
            News::Look => self.look_at_microphones(),
            News::NotUsual => {
                self.microphones.usual = None;
                self.toast(say!("The sound system of this computer does not take the microphone of {}", self.name_of(&of)));
            }
        }
    }

    /// Whether programs can use it, and whether all do that have not chosen one themselves.
    pub(super) fn microphone_of(&self, device: &str) -> (bool, bool) {
        let there = self.microphones.all.get(device).is_some_and(|o| o.device.is_some());
        (there, self.microphones.usual.as_deref() == Some(device))
    }

    /// All programs that have not chosen a microphone themselves use this one from now on, also
    /// those that record already. Or what they used before.
    pub(super) fn use_microphone(&mut self, of: String, on: bool) -> Result<()> {
        if !on {
            self.usual_microphone(&of);
            return Ok(());
        }
        let name = self.name_of(&of);
        let one = self.microphones.all.get_mut(&of).filter(|o| o.device.is_some()).with_context(|| say!("The microphone of {} is not within reach", name))?;
        one.over = false;
        if one.wanted.is_none() {
            self.toast(say!("Calls and recordings here use the microphone of {} now. It asks you when one begins", name));
        }
        self.microphones.usual = Some(of.clone());
        let tx = self.tx.clone();
        tokio::spawn(async move {
            if !volume::use_microphone(&of).await {
                let _ = tx.send(Input::Microphone(of, News::NotUsual));
            }
        });
        Ok(())
    }

    /// If all programs used this one, they use what they did before again.
    fn usual_microphone(&mut self, of: &str) -> bool {
        let was = self.microphones.usual.take_if(|u| u == of).is_some();
        if was {
            tokio::spawn(volume::usual_microphone());
        }
        was
    }

    /// Asks for it if a program records and it is within reach.
    fn ask_microphone(&mut self, of: &str) {
        let online = self.peers.iter().any(|p| p.id == of && is_online(p) && p.microphone);
        let Some(one) = self.microphones.all.get_mut(of).filter(|o| online && o.live.is_none() && !o.over) else { return };
        let Some(device) = one.device.as_ref().filter(|_| one.wanted.is_some()) else { return };
        let id = handoff::new_id();
        let (tx, to, over) = (self.tx.clone(), of.to_string(), id.clone());
        self.node.watch_screen(of.into(), id.clone(), Arc::new(Blind(Box::new(move || {
            let _ = tx.send(Input::Microphone(to.clone(), News::Over(over.clone())));
        }))));
        let ear = self.node.listen(of.into());
        watch(&self.tx, of, &id, &ear);
        device.plays(Some(ear));
        one.live = Some(Live { id: id.clone(), begun: None, heard: false, still: false });
        microphone_later(&self.tx, of, PATIENCE, News::Due(id));
        self.ask_microphone_again(of);
    }

    /// Says what it wants if nobody has answered yet. See [`App::ask_again`].
    pub(super) fn ask_microphone_again(&self, of: &str) {
        let Some(one) = self.microphones.all.get(of) else { return };
        if let Some(l) = one.live.as_ref().filter(|l| l.begun.is_none()) {
            self.node.send(of.into(), Msg::MicAsk { id: l.id.clone(), app: one.app() });
        }
    }

    /// It is heard here from now on, or no longer for a while. False if it is not about this.
    pub(super) fn microphone_heard(&mut self, peer: &str, id: &str, on: bool) -> bool {
        let live = self.microphones.all.get_mut(peer).and_then(|o| o.live.as_mut()).filter(|l| l.id == id);
        let Some(l) = live else { return false };
        l.heard = on;
        l.begun.get_or_insert_with(Instant::now);
        true
    }

    /// Whoever holds the device has its microphone back.
    fn end_microphone(&mut self, of: &str) {
        let Some(one) = self.microphones.all.get_mut(of) else { return };
        let Some(l) = one.live.take() else { return };
        if let Some(d) = &one.device {
            tracing::debug!("a microphone: {}", d.about().unwrap_or_default());
            d.plays(None);
        }
        self.node.stop_watching(l.id.clone());
        self.node.send(of.into(), Msg::ScreenEnd { id: l.id, reason: String::new() });
    }

    /// Refused or ended there. False if it is not about this.
    pub(super) fn microphone_ended(&mut self, peer: &str, id: &str, reason: &str) -> bool {
        let Some(one) = self.microphones.all.get_mut(peer) else { return false };
        let Some(l) = one.live.take_if(|l| l.id == id) else { return false };
        if let Some(d) = &one.device {
            d.plays(None);
        }
        one.over = true;
        self.node.stop_watching(l.id);
        let back = self.usual_microphone(peer);
        if !reason.is_empty() {
            self.toast(reason);
        } else if back {
            self.toast(say!("Programs hear this computer again"));
        }
        true
    }

    /// The one that a program records with, or is about to.
    fn used_microphone(&self) -> Option<(&String, &One)> {
        self.microphones.all.iter().find(|(_, o)| o.live.is_some()).or_else(|| self.microphones.all.iter().find(|(_, o)| o.wanted.is_some()))
    }

    /// The user here has had enough, though the program has not.
    pub(super) fn microphone_off(&mut self) {
        let Some(id) = self.used_microphone().map(|u| u.0.clone()) else { return };
        self.end_microphone(&id);
        self.usual_microphone(&id);
        if let Some(one) = self.microphones.all.get_mut(&id) {
            one.over = true;
        }
    }

    pub(super) fn microphone_on(&mut self) {
        let Some(id) = self.used_microphone().map(|u| u.0.clone()) else { return };
        if let Some(one) = self.microphones.all.get_mut(&id) {
            one.over = false;
        }
        self.ask_microphone(&id);
    }

    pub(super) fn microphone_use(&self) -> Option<Lent> {
        let (id, one) = self.used_microphone()?;
        Some(Lent {
            app: one.app(),
            device: self.name_of(id),
            state: match &one.live {
                Some(l) if l.heard && l.still => "lost",
                Some(l) if l.heard => "on",
                Some(l) if l.begun.is_some() => "muted",
                Some(_) => "asks",
                None if one.over => "over",
                None => "away",
            }
            .into(),
        })
    }
}

/// Says whether something comes from there, for as long as somebody has this ear.
fn watch(tx: &UnboundedSender<Input>, of: &str, id: &str, ear: &Arc<wunoo_core::Ear>) {
    let (tx, of, id, ear) = (tx.clone(), of.to_string(), id.to_string(), Arc::downgrade(ear));
    tokio::spawn(async move {
        let mut was = false;
        loop {
            tokio::time::sleep(STILL / 6).await;
            let Some(e) = ear.upgrade() else { return };
            let still = e.came().is_some_and(|t| t.elapsed() > STILL);
            if std::mem::replace(&mut was, still) != still {
                let _ = tx.send(Input::Microphone(of.clone(), News::Still(id.clone(), still)));
            }
        }
    });
}

fn microphone_later(tx: &UnboundedSender<Input>, of: &str, after: Duration, n: News) {
    let (tx, of) = (tx.clone(), of.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        let _ = tx.send(Input::Microphone(of, n));
    });
}
