//! Calls on devices that have no way to them themselves: a phone never gets the sound of another
//! one by Bluetooth, and not every computer has that. A computer near the phone fetches the call
//! then and carries it on over the network. This is about both, that computer and whoever talks
//! through it.
//!
//! The phone has to say yes to whoever is to talk in its call. Its user is not asked, as for a
//! computer that takes the call over: only devices that are paired with it get that far.

use wunoo_core::{Show, Watched};

use super::{microphone::Blind, *};
use crate::system::{
    relay::{self, Relay},
    sound, volume,
};

/// A phone says at once whether it knows a device. An old Wunoo there never does.
const PHONE_SAYS: Duration = Duration::from_secs(6);
/// A phone that sleeps takes its time to answer a computer by Bluetooth.
const PATIENCE: Duration = Duration::from_secs(45);
/// Whoever is out of reach for longer had better have the call on the phone again.
const AWAY: Duration = Duration::from_secs(12);

pub enum News {
    /// The way through the sound system is there, or it is not.
    Made(Result<Relay>),
    /// The other side can no longer be reached, or can again.
    Away(bool),
    /// It has been away for a while, since the time with this number.
    StillAway(u32),
    /// Nothing comes from there any more.
    Over,
    /// Somebody should have answered by now.
    Due,
    NoSound(String),
}

#[derive(Default)]
pub(super) struct Carries {
    /// Those that this computer carries for others.
    guests: Vec<Guest>,
    /// The one that is talked in here, through another computer.
    through: Option<Through>,
    /// What other computers can bring, by their id.
    ways: HashMap<String, Vec<String>>,
    /// What this one can, as others were told.
    own: Vec<String>,
    /// These calls are on their way here for somebody who has left meanwhile.
    unwanted: HashSet<String>,
}

struct Guest {
    id: String,
    /// Who talks there.
    to: String,
    phone: String,
    /// The phone has said that they may.
    may: bool,
    relay: Option<Relay>,
    show: Option<Arc<Show>>,
    /// The call is there.
    begun: bool,
    away: Away,
}

struct Through {
    id: String,
    /// The computer that carries it.
    via: String,
    phone: String,
    /// Hears it, once somebody listens.
    ear: Option<Arc<wunoo_core::Ear>>,
    sounds: Option<(Arc<Show>, sound::Said, sound::Going)>,
    begun: bool,
    away: Away,
}

/// Counts how often that has changed.
#[derive(Default)]
struct Away(bool, u32);

impl Carries {
    /// This computer has the call of this phone for another device, or it is on its way.
    pub(super) fn gives(&self, phone: &str) -> bool {
        self.unwanted.contains(phone) || self.guests.iter().any(|g| g.phone == phone && g.relay.is_some())
    }

    /// Another computer has it for this one.
    pub(super) fn takes(&self, phone: &str) -> bool {
        self.through.as_ref().is_some_and(|t| t.phone == phone)
    }

    pub(super) fn guest(&self, phone: &str) -> Option<String> {
        self.guests.iter().find(|g| g.phone == phone && g.begun).map(|g| g.to.clone())
    }

    pub(super) fn know(&mut self, peer: String, phones: Vec<String>) {
        self.ways.insert(peer, phones);
    }

    pub(super) fn lost(&mut self, peer: &str) {
        self.ways.remove(peer);
    }
}

/// Told whether the other side still hears this one.
struct Told(Box<dyn Fn(News) + Send + Sync>);

impl Watched for Told {
    fn on_key_wanted(&self) {}
    fn on_away(&self, away: bool) {
        (self.0)(News::Away(away));
    }
    fn on_end(&self) {
        (self.0)(News::Over);
    }
}

impl App {
    fn carry_news(&self, id: &str) -> impl Fn(News) + Send + Sync + Clone + 'static {
        let (tx, id) = (self.tx.clone(), id.to_string());
        move |n| drop(tx.send(Input::Carry(id.clone(), n)))
    }

    fn carry_later(&self, id: &str, after: Duration, n: News) {
        let tell = self.carry_news(id);
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            tell(n);
        });
    }

    /// Gets ready to hear `peer`, and to be told when that is over.
    fn hear_call(&self, peer: &str, id: &str, stream: String) -> Arc<wunoo_core::Ear> {
        let tell = self.carry_news(id);
        self.node.watch_screen(peer.into(), stream, Arc::new(Blind(Box::new(move || tell(News::Over)))));
        self.node.listen(peer.into())
    }

    // The computer that carries it

    /// Looks for which phones it can. Others offer it to their user then.
    pub(super) fn look_for_ways(&self) {
        if !relay::CAN {
            return;
        }
        let phones: Vec<_> =
            phones(&self.peers).filter(|p| is_online(p) && !self.no_bluetooth.contains(&p.id)).map(|p| (p.id.clone(), p.name.clone())).collect();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let mut can = vec![];
            for (id, name) in phones {
                if handsfree::missing(&name).await.is_none() {
                    can.push(id);
                }
            }
            let _ = tx.send(Input::Ways(can));
        });
    }

    pub(super) fn tell_ways(&mut self, phones: Vec<String>) {
        if self.carries.own != phones {
            self.carries.own = phones.clone();
            self.node.broadcast(Msg::CallWays { phones });
        }
    }

    pub(super) fn ways_for(&self, peer: &str) {
        if !self.carries.own.is_empty() {
            self.node.send(peer.into(), Msg::CallWays { phones: self.carries.own.clone() });
        }
        self.look_for_ways();
    }

    /// The devices that can have the call of `phone` through this computer.
    pub(super) fn call_places(&self, phone: &str) -> Vec<CallPlace> {
        let guest = self.carries.guest(phone);
        let can = self.carries.own.iter().any(|p| p == phone);
        let all = self.paired().filter(|p| p.id != phone && (guest.as_ref() == Some(&p.id) || can && is_online(p)));
        all.map(|p| CallPlace { id: p.id.clone(), name: p.name.clone(), kind: kind_name(p.kind).into(), on: guest.as_ref() == Some(&p.id) }).collect()
    }

    /// `to` wants to talk in the call of `phone`.
    pub(super) fn carry(&mut self, to: String, id: String, phone: String) {
        let call = self.calls.iter().find(|c| c.0 == phone).map(|c| &c.1);
        let why = match call {
            _ if !self.carries.own.contains(&phone) => format!("{} cannot reach that phone by Bluetooth", self.settings.name),
            None => "The call is over".into(),
            Some(c) if c.moving => "The call is moving already".into(),
            Some(_) if self.carries.takes(&phone) => "The call comes from another computer".into(),
            Some(_) => {
                self.carries.guests.retain(|g| g.may || g.phone != phone);
                self.node.send(phone.clone(), Msg::CallGuest { id: id.clone(), who: to.clone() });
                self.carry_later(&id, PHONE_SAYS, News::Due);
                self.carries.guests.push(Guest {
                    id, to, phone, may: false, relay: None, show: None, begun: false, away: Away::default(),
                });
                return;
            }
        };
        self.node.send(to, Msg::CallCarryEnd { id, why });
    }

    /// The phone has answered.
    pub(super) fn on_guest_may(&mut self, phone: &str, id: &str, may: bool) {
        let Some(i) = self.carries.guests.iter().position(|g| g.id == id && g.phone == phone && !g.may) else { return };
        if !may {
            let g = self.carries.guests.remove(i);
            let why = format!("{} is not paired with {}", self.name_of(&g.to), self.name_of(phone));
            self.node.send(g.to, Msg::CallCarryEnd { id: g.id, why });
            return;
        }
        self.carries.guests[i].may = true;
        // Whoever talks elsewhere so far. The call itself stays on the way it has.
        if let Some(j) = self.carries.guests.iter().position(|g| g.phone == phone && g.id != id && g.may) {
            let mut before = self.carries.guests.remove(j);
            let relay = before.relay.take();
            let to = self.carries.guests.iter().find(|g| g.id == id).map(|g| self.name_of(&g.to)).unwrap_or_default();
            self.part(before, &format!("The call is on {to} now"));
            if let Some(r) = relay {
                return self.on_relay(id, Ok(r));
            }
        }
        let tell = self.carry_news(id);
        // Nothing else waits for the sound system.
        tokio::task::spawn_blocking(move || tell(News::Made(Relay::new())));
    }

    fn on_relay(&mut self, id: &str, made: Result<Relay>) {
        let Some(g) = self.carries.guests.iter().find(|g| g.id == id) else { return };
        let (to, phone) = (g.to.clone(), g.phone.clone());
        let tell = self.carry_news(id);
        let show = self.node.show_screen(to.clone(), wunoo_core::proto::carried(id), true, Arc::new(Told(Box::new(tell))));
        let (relay, show) = match (made, show) {
            (Ok(r), Some(s)) => (r, s),
            (Err(e), _) => {
                self.guest_leaves(&phone, &format!("{e:#}"));
                return;
            }
            // It is gone.
            (_, None) => return self.guest_leaves(&phone, ""),
        };
        relay.leads(show.microphone(), self.hear_call(&to, id, id.into()));
        let Some(g) = self.carries.guests.iter_mut().find(|g| g.id == id) else { return };
        (g.relay, g.show) = (Some(relay), Some(show));
        self.node.send(to, Msg::CallCarried { id: id.into(), on: false });
        let Some((_, c)) = self.calls.iter_mut().find(|c| c.0 == phone) else { return self.guest_leaves(&phone, "The call is over") };
        if c.here || c.at.is_some() {
            // It is here already, and only goes somewhere else from here.
            c.muted = false;
            if std::mem::take(&mut c.unmute) {
                tokio::spawn(volume::mute_microphone(false));
            }
            self.given(&phone, true, None);
        } else {
            self.bring_call(&phone);
        }
    }

    /// The sound of the call has come to this computer, or not, and goes on from here.
    pub(super) fn given(&mut self, phone: &str, here: bool, error: Option<String>) {
        let left = self.carries.unwanted.remove(phone);
        let call = self.calls.iter().position(|c| c.0 == phone);
        if let Some(why) = error {
            if let Some(i) = call {
                self.calls[i].1.moving = false;
            }
            return self.guest_leaves(phone, &why);
        }
        let Some(i) = call.filter(|_| here && !left) else {
            if let Some(i) = call {
                (self.calls[i].1.moving, self.calls[i].1.at) = (false, None);
            }
            let name = self.name_of(phone);
            tokio::spawn(async move { handsfree::talk(&name, false).await.ok() });
            return self.end_guest(phone, "The call is over");
        };
        let Some(g) = self.carries.guests.iter_mut().find(|g| g.phone == phone && g.relay.is_some()) else { return };
        g.begun = true;
        let (to, id) = (g.to.clone(), g.id.clone());
        let name = self.name_of(&to);
        let c = &mut self.calls[i].1;
        (c.here, c.at, c.held, c.moving) = (false, Some(name), None, false);
        if c.ringing && !c.app.is_empty() {
            self.node.send(phone.into(), Msg::CallAnswer);
        }
        self.node.broadcast(Msg::CallSound { phone: phone.into(), here: true, at: to.clone() });
        self.node.send(to, Msg::CallCarried { id, on: true });
    }

    /// Whoever talks elsewhere is told that it is over.
    fn part(&self, g: Guest, why: &str) {
        if let Some(r) = &g.relay {
            tracing::debug!("a call for another device: {}", r.about());
        }
        self.node.stop_watching(g.id.clone());
        self.node.send(g.to, Msg::CallCarryEnd { id: g.id, why: why.into() });
    }

    fn end_guest(&mut self, phone: &str, why: &str) {
        while let Some(i) = self.carries.guests.iter().position(|g| g.phone == phone) {
            let g = self.carries.guests.remove(i);
            // It would arrive here instead.
            if g.relay.is_some() && !g.begun && self.calls.iter().any(|c| c.0 == phone && c.1.moving) {
                self.carries.unwanted.insert(phone.into());
            }
            self.part(g, why);
        }
    }

    /// Nobody talks elsewhere any more: the phone has its call back.
    fn guest_leaves(&mut self, phone: &str, why: &str) {
        self.end_guest(phone, why);
        if self.calls.iter().any(|c| c.0 == phone && c.1.at.is_some()) {
            self.talk(phone, false);
        }
    }

    /// The user is at this computer now, and the call was only passed on by it.
    pub(super) fn take_back(&mut self, phone: &str) -> bool {
        if !self.calls.iter().any(|c| c.0 == phone && c.1.at.is_some() && !c.1.moving) {
            return false;
        }
        let why = format!("The call is on {} now", self.settings.name);
        self.end_guest(phone, &why);
        if let Some((_, c)) = self.calls.iter_mut().find(|c| c.0 == phone) {
            (c.here, c.at) = (true, None);
        }
        self.node.broadcast(Msg::CallSound { phone: phone.into(), here: true, at: String::new() });
        true
    }

    // Whoever talks through it

    /// The computer that can bring calls of `phone` here.
    pub(super) fn way_to(&self, phone: &str) -> Option<String> {
        self.online().find(|p| p.id != phone && self.carries.ways.get(&p.id).is_some_and(|w| w.iter().any(|x| x == phone))).map(|p| p.id.clone())
    }

    /// Asks another computer for the call if this one has no way to it.
    pub(super) fn ask_to_carry(&mut self, phone: &str) -> bool {
        if self.calls_need.is_none() {
            return false;
        }
        let Some(via) = self.way_to(phone) else { return false };
        let Some((_, c)) = self.calls.iter_mut().find(|c| c.0 == phone) else { return false };
        if c.here || c.moving {
            return true;
        }
        c.moving = true;
        self.leave_through("");
        let id = handoff::new_id();
        let ear = self.hear_call(&via, &id, wunoo_core::proto::carried(&id));
        self.node.send(via.clone(), Msg::CallCarry { id: id.clone(), phone: phone.into() });
        self.carry_later(&id, PATIENCE, News::Due);
        self.carries.through = Some(Through { id, via, phone: phone.into(), ear: Some(ear), sounds: None, begun: false, away: Away::default() });
        true
    }

    /// It is ready to hear, or the call is there.
    pub(super) fn on_carried(&mut self, peer: &str, id: &str, on: bool) {
        let Some(t) = self.carries.through.as_mut().filter(|t| t.id == id && t.via == peer) else { return };
        if on {
            t.begun = true;
            let phone = t.phone.clone();
            if let Some((_, c)) = self.calls.iter_mut().find(|c| c.0 == phone) {
                (c.here, c.held, c.moving) = (true, None, false);
            }
            let tx = self.tx.clone();
            tokio::spawn(async move {
                if let Some(text) = volume::microphone_problem().await {
                    let _ = tx.send(Input::Say(text));
                }
            });
            return;
        }
        let Some(ear) = t.ear.take() else { return };
        let tell = self.carry_news(id);
        let Some(show) = self.node.show_screen(peer.into(), id.into(), true, Arc::new(Told(Box::new(tell.clone())))) else {
            return self.through_over("");
        };
        let deaf = tell.clone();
        let said = sound::lend(show.microphone(), move |e| deaf(News::NoSound(e)));
        let going = sound::hear(ear, &self.name_of(peer), move |e| tell(News::NoSound(e)));
        if let Some(t) = &mut self.carries.through {
            t.sounds = Some((show, said, going));
        }
    }

    /// Lets go of it, and says so to the computer that carries it.
    fn leave_through(&mut self, why: &str) -> bool {
        let Some(t) = self.carries.through.take() else { return false };
        self.node.stop_watching(wunoo_core::proto::carried(&t.id));
        self.node.send(t.via, Msg::CallCarryEnd { id: t.id, why: why.into() });
        true
    }

    /// The call is on the phone again, and nobody here wanted that.
    fn through_over(&mut self, why: &str) {
        let Some(phone) = self.carries.through.as_ref().map(|t| t.phone.clone()) else { return };
        self.leave_through("");
        self.not_here(&phone);
        if self.calls.iter().any(|c| c.0 == phone) {
            self.toast(if why.is_empty() { format!("The call is on {} again", self.name_of(&phone)) } else { why.into() });
        }
    }

    // Both

    pub(super) fn on_carry(&mut self, id: String, n: News) {
        let through = self.carries.through.as_mut().filter(|t| t.id == id);
        let guest = self.carries.guests.iter_mut().find(|g| g.id == id);
        let begun = through.as_ref().is_some_and(|t| t.begun) || guest.as_ref().is_some_and(|g| g.may);
        let (is_through, phone, away) = match (through, guest) {
            (Some(t), _) => (true, t.phone.clone(), &mut t.away),
            (_, Some(g)) => (false, g.phone.clone(), &mut g.away),
            // Nobody waits for the way through the sound system any more, and it goes with this.
            _ => return,
        };
        let why = match n {
            News::Made(r) => return self.on_relay(&id, r),
            News::Away(now) => {
                *away = Away(now, away.1 + 1);
                let turn = away.1;
                if now {
                    self.carry_later(&id, AWAY, News::StillAway(turn));
                }
                return;
            }
            News::StillAway(turn) if away.0 && away.1 == turn => String::new(),
            News::Due if !begun && is_through => "The call did not come here in time".into(),
            News::Due if !begun => format!("{} does not answer, or its Wunoo is too old for that", self.name_of(&phone)),
            News::StillAway(_) | News::Due => return,
            News::Over => String::new(),
            News::NoSound(why) => why,
        };
        if is_through { self.through_over(&why) } else { self.guest_leaves(&phone, &why) }
    }

    pub(super) fn on_carry_end(&mut self, peer: &str, id: &str, why: String) {
        if self.carries.through.as_ref().is_some_and(|t| t.id == id && t.via == peer) {
            self.through_over(&why);
        } else if let Some(phone) = self.carries.guests.iter().find(|g| g.id == id && g.to == peer).map(|g| g.phone.clone()) {
            self.guest_leaves(&phone, "");
        }
    }

    /// The call is over, or goes back to the phone. True if it came through another computer,
    /// which then does the rest.
    pub(super) fn stop_carrying(&mut self, phone: &str, why: &str) -> bool {
        self.end_guest(phone, why);
        self.carries.takes(phone) && self.leave_through("")
    }

    /// Somebody holds `phone`, and wants to go on talking here.
    pub(super) fn on_call_offer(&mut self, peer: &str, phone: &str) {
        let Some((_, c)) = self.calls.iter().find(|c| c.0 == phone && !c.1.here && (peer == phone || self.peers.iter().any(|p| p.id == peer))) else { return };
        self.popup(Popup {
            tag: "take".into(),
            title: format!("Take over the call with {}?", c.who),
            body: format!("It is on {}", c.device),
            icon: c.photo.as_ref().map(|p| p.to_vec()),
            actions: vec![("default".into(), "Open".into()), (format!("take {phone}"), "Talk here".into())],
            urgent: true,
            ..Default::default()
        });
    }
}
