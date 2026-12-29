//! The pointer of this computer goes over to the device that lies beside it, see
//! `linux/reach.rs`, and those of other computers come here.

use wunoo_core::say;

use super::{screens::Until, *};
use crate::{input::Seat, system::{portal, reach::{self, May, Reach, Visit}}};

/// Whoever holds a phone may have to say yes there first. After this, nobody waits any more.
const PATIENCE: Duration = Duration::from_secs(2);
/// What is said about the pointer is of use for so long.
const SAID: Duration = Duration::from_secs(15);

/// On its way to another device, or there.
struct Over {
    id: String,
    peer: String,
    there: bool,
    /// Whether that device still answers.
    _heard: Option<Until>,
}

#[derive(Default)]
pub(super) struct Reaching {
    reach: Option<Reach>,
    /// Where devices lie, and those of these sides that lead somewhere now.
    sides: (Vec<Side>, Vec<Side>),
    /// Whether the desktop lets the pointer leave this screen, once that is known.
    pub(super) may: Option<May>,
    /// Somebody was told that it has to be allowed.
    told: bool,
    over: Option<Over>,
    /// Computers whose pointer is here, or wants to be.
    here: Vec<Guest>,
    /// Something was said, and goes away again by itself.
    _said: Option<Until>,
}

impl Reaching {
    /// Whether this pointer is there now.
    pub(super) fn is_on(&self, peer: &str) -> bool {
        self.over.iter().any(|o| o.there && o.peer == peer)
    }

    /// The device that this pointer is on, or whose pointer is here.
    pub(super) fn with(&self) -> Option<&str> {
        let here = self.here.iter().filter(|g| !g.waits).map(|g| g.peer.as_str());
        self.over.iter().filter(|o| o.there).map(|o| o.peer.as_str()).chain(here).next()
    }
}

/// The pointer of another computer.
struct Guest {
    peer: String,
    id: String,
    /// How large this screen is, in millimetres. It is told once the pointer may move here.
    size: (f32, f32),
    waits: bool,
    _seat: Seat,
}

impl App {
    /// Only sides at which a device is within reach lead somewhere.
    pub(super) fn look_beside(&mut self) {
        let mut all: Vec<Side> = self.settings.beside.values().copied().collect();
        let mut now: Vec<Side> = self.settings.beside.iter().filter(|(id, _)| self.online().any(|p| p.id == **id)).map(|(_, s)| *s).collect();
        // Whoever comes from there wants to go back there, and not on from here. And whoever cannot
        // unlock this one is not to use the others with it.
        if !self.reaching.here.is_empty() || self.session.is_some_and(|s| s.locked) {
            now.clear();
        }
        all.sort();
        now.sort();
        let sides = (all, now);
        if sides == self.reaching.sides {
            return;
        }
        if self.reaching.reach.is_none() && !sides.1.is_empty() {
            let tx = self.tx.clone();
            match Reach::new(move |n| drop(tx.send(Input::Reach(n)))) {
                Ok(r) => self.reaching.reach = Some(r),
                Err(e) => return tracing::warn!("the pointer stays on this computer: {e:#}"),
            }
        }
        self.reaching.sides = sides.clone();
        if let Some(r) = &self.reaching.reach {
            r.sides(sides.0, sides.1);
        }
        self.tell_of_may();
    }

    /// With Wayland the desktop asks whether the pointer may leave this screen, and many of them do
    /// so after each login. A question that comes out of nowhere would only frighten somebody.
    fn tell_of_may(&mut self) {
        let asks = self.reaching.may == Some(May::Asks) && !self.reaching.sides.1.is_empty();
        if !asks || std::mem::replace(&mut self.reaching.told, true) {
            return;
        }
        let there: Vec<&Peer> = self.online().filter(|p| self.settings.beside.contains_key(&p.id)).collect();
        let whom = if let [p] = there[..] { p.name.clone() } else { "your other devices".into() };
        self.popup(Popup {
            tag: "may".into(),
            title: say!("Share this mouse with {}?", whom),
            body: say!("Your desktop wants to be asked again first."),
            actions: vec![("default".into(), say!("Share mouse")), ("may".into(), say!("Share mouse"))],
            ..Default::default()
        });
    }

    /// Somebody sits here and wants the pointer to go over.
    pub(super) fn let_go_over(&mut self) {
        self.close_popup("may".into());
        if let Some(r) = &self.reaching.reach {
            r.ask();
        }
    }

    /// Whoever sits here says where that device lies.
    pub(super) fn put_beside(&mut self, peer: &str, side: Option<Side>) {
        if self.settings.beside.get(peer).copied() != side {
            self.place(peer, side);
            self.node.send(peer.into(), Msg::Beside { side: side.map(Side::name).unwrap_or_default().into() });
            // Whoever has just done that knows what the desktop asks about. It can wait until that
            // device is there.
            if side.is_some() && self.online().any(|p| p.id == peer) {
                self.reaching.told = true;
                self.look_beside();
                self.let_go_over();
            }
        }
    }

    fn place(&mut self, peer: &str, side: Option<Side>) {
        // There is room for one on each side.
        self.settings.beside.retain(|id, s| id != peer && Some(*s) != side);
        if let Some(s) = side {
            self.settings.beside.insert(peer.into(), s);
        }
        self.settings.save(&data_dir());
    }

    /// Whoever sits at that computer has said where this one lies. Seen from here, the other one
    /// lies the other way.
    pub(super) fn on_beside(&mut self, peer: &str, side: &str) {
        let side = Side::named(side).map(Side::opposite);
        if !self.settings.beside.iter().any(|(id, s)| id != peer && Some(*s) == side) {
            self.place(peer, side);
        }
        // Then the desktop can ask now, and not when the pointer comes.
        if side.is_some() && portal::is_needed() && let Ok((area, _)) = reach::desk() {
            drop(self.hands.shown(peer, &handoff::new_id(), Arc::new(parking_lot::Mutex::new(area)), None));
        }
    }

    pub(super) fn on_reach(&mut self, news: reach::News) {
        match news {
            reach::News::Pushed(side) => {
                let peer = self.settings.beside.iter().find(|(id, s)| **s == side && self.online().any(|p| p.id == **id)).map(|(id, _)| id.clone());
                let Some(peer) = peer else {
                    if let Some(r) = &self.reaching.reach {
                        r.back(String::new());
                    }
                    return;
                };
                let id = handoff::new_id();
                self.node.send(peer.clone(), Msg::Visit { id: id.clone() });
                self.reaching.over = Some(Over { id: id.clone(), peer, there: false, _heard: None });
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(PATIENCE).await;
                    let _ = tx.send(Input::VisitDue(id));
                });
            }
            reach::News::May(may) => {
                // It was allowed, so the next time it is something new again.
                if may == May::Yes {
                    self.reaching.told = false;
                }
                self.reaching.may = Some(may);
                self.tell_of_may();
            }
            reach::News::Stuck(key) => self.say_beside(match key {
                Some(k) => say!("Press {} once. This computer did not see you let go of it.", k),
                None => say!("Press any key once. This computer did not see you let go of one."),
            }),
            reach::News::Back(id) => {
                if let Some(o) = self.reaching.over.take_if(|o| o.id == id) {
                    self.node.send(o.peer, Msg::VisitEnd { id, why: String::new() });
                }
            }
        }
    }

    /// Nobody has answered.
    pub(super) fn visit_due(&mut self, id: &str) {
        if let Some(o) = self.reaching.over.take_if(|o| o.id == id && !o.there) {
            let name = self.name_of(&o.peer);
            self.say_beside(say!("{} does not answer. It may need a newer Wunoo.", name));
        }
    }

    /// The pointer is on a device that does not answer any more, and mouse and keyboard with it.
    pub(super) fn visit_silent(&mut self, id: &str) {
        if let Some(o) = self.reaching.over.as_ref().filter(|o| o.id == id) {
            let name = self.name_of(&o.peer);
            self.call_back();
            self.say_beside(say!("{} does not answer. Your mouse is back here.", name));
        }
    }

    pub(super) fn on_visited(&mut self, peer: &str, id: String, on: bool, size: (f32, f32), why: String) {
        let Some(o) = self.reaching.over.as_mut().filter(|o| o.id == id && o.peer == peer) else {
            // Too late: the pointer has stayed here, and nobody there should wait for it.
            if on {
                self.node.send(peer.into(), Msg::VisitEnd { id, why: String::new() });
            }
            return;
        };
        let Some(r) = &self.reaching.reach else { return };
        let there = std::mem::replace(&mut o.there, on);
        // What is not even a finger wide is a mistake.
        let size = (size.0.clamp(20.0, 5000.0), size.1.clamp(20.0, 5000.0));
        if on && there {
            r.size(id, size);
        } else if on {
            let (node, tx, whom, what) = (self.node.clone(), self.tx.clone(), peer.to_owned(), id.clone());
            let silent = tokio::spawn(async move {
                node.falls_silent(&whom).await;
                let _ = tx.send(Input::VisitSilent(what));
            });
            o._heard = Some(Until(silent.abort_handle()));
            let fingers = self.is_phone(peer);
            r.go(Visit { id: id.clone(), hand: self.node.visit(peer.into(), id), size, fingers });
        } else {
            self.reaching.over = None;
            r.back(id);
            if !why.is_empty() {
                self.say_beside(why);
            }
        }
    }

    /// Whoever has the mouse looks at the edge of the screen, and not at this window.
    fn say_beside(&mut self, text: String) {
        // The first line of a message is cut where there is no room for it.
        let (title, body) = text.rsplit_once(". ").unwrap_or((&text, ""));
        self.popup(Popup { tag: "beside".into(), title: title.into(), body: body.into(), ..Default::default() });
        if let Some(n) = self.notifier.clone() {
            let end = tokio::spawn(async move {
                tokio::time::sleep(SAID).await;
                n.close("beside").await;
            });
            self.reaching._said = Some(Until(end.abort_handle()));
        }
    }

    /// The pointer of another computer wants to come here. It has the right to, as a phone that
    /// is a touchpad has.
    pub(super) fn on_visit(&mut self, peer: String, id: String) {
        // Both were pushed over at the same moment. Each of them would move the other one, for ever.
        if self.reaching.over.as_ref().is_some_and(|o| o.peer == peer) {
            self.node.send(peer, Msg::Visited { id, on: false, wide: 0.0, high: 0.0, why: String::new() });
            return;
        }
        // Whoever comes has to find this one here, and not on a third device.
        self.call_back();
        match reach::desk() {
            Ok((area, size)) => {
                self.reaching.here.retain(|g| g.peer != peer);
                let _seat = self.hands.shown(&peer, &id, Arc::new(parking_lot::Mutex::new(area)), None);
                self.reaching.here.push(Guest { peer, id, size, waits: true, _seat });
            }
            Err(e) => {
                tracing::warn!("no pointer can come here: {e:#}");
                let why = say!("The pointer cannot go to {}: {}", self.settings.name, format!("{:#}", e));
                self.node.send(peer, Msg::Visited { id, on: false, wide: 0.0, high: 0.0, why });
            }
        }
    }

    pub(super) fn visit_begins(&mut self, peer: &str, id: &str) {
        let Some(g) = self.reaching.here.iter_mut().find(|g| g.peer == peer && g.id == id) else { return };
        g.waits = false;
        let (wide, high) = g.size;
        self.node.send(peer.into(), Msg::Visited { id: id.into(), on: true, wide, high, why: String::new() });
    }

    /// False if that is not about a pointer that waits.
    pub(super) fn visit_refused(&mut self, peer: &str, why: &str) -> bool {
        let Some(i) = self.reaching.here.iter().position(|g| g.peer == peer && g.waits) else { return false };
        let g = self.reaching.here.remove(i);
        self.node.send(g.peer, Msg::Visited { id: g.id, on: false, wide: 0.0, high: 0.0, why: why.into() });
        true
    }

    /// From either side.
    pub(super) fn on_visit_end(&mut self, peer: &str, id: &str, why: String) {
        self.reaching.here.retain(|g| g.peer != peer || g.id != id);
        if self.reaching.over.take_if(|o| o.id == id && o.peer == peer).is_some() {
            if let Some(r) = &self.reaching.reach {
                r.back(id.into());
            }
            if !why.is_empty() {
                self.say_beside(why);
            }
        }
    }

    /// That device is out of reach.
    pub(super) fn visits_lost(&mut self, peer: &str) {
        self.reaching.here.retain(|g| g.peer != peer);
        if let Some(o) = self.reaching.over.take_if(|o| o.peer == peer)
            && let Some(r) = &self.reaching.reach
        {
            r.back(o.id);
        }
    }

    /// The pointer is needed here, such as to unlock the screen.
    pub(super) fn call_back(&mut self) {
        if let (Some(o), Some(r)) = (&self.reaching.over, &self.reaching.reach) {
            r.back(o.id.clone());
        }
    }
}
