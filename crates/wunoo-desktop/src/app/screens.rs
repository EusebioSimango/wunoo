//! Seeing the screen of another device, and showing this one. Whoever is shown has to say
//! yes, and can see all the time that it is so.

use super::*;
use crate::linux::{hurry::Hurry, input::{self, Seat}, screen::{Eyes, Showing}};

/// How long a question waits. Whoever asked waits a little longer.
const PATIENCE: Duration = Duration::from_secs(60);

struct Asked {
    id: String,
    peer: String,
    sight: Sight,
    /// To be shown in a call there, and for no longer than that.
    call: bool,
}

/// What the other side can do with: HEVC, and the pointer for itself.
pub(super) type Sight = (bool, bool);

struct Shown {
    id: String,
    peer: String,
    call: bool,
    /// Dropping these ends it.
    _live: Showing,
    _seat: Seat,
    _first: Hurry,
}

struct Seen {
    id: String,
    peer: String,
    /// It is its camera, and not its screen.
    camera: bool,
    /// There was something to see.
    begun: bool,
    _first: Hurry,
}

#[derive(Default)]
pub(super) struct Screens {
    asked: Vec<Asked>,
    shown: Vec<Shown>,
    /// Shown as the user here asked, so there is no need for another yes.
    offered: Vec<Asked>,
    seen: Vec<Seen>,
}

impl App {
    /// Which device asks, for the window.
    pub(super) fn screen_asked(&self) -> Option<String> {
        self.screens.asked.first().map(|a| self.name_of(&a.peer))
    }

    pub(super) fn screen_shown(&self) -> Vec<String> {
        self.screens.shown.iter().map(|s| self.name_of(&s.peer)).collect()
    }

    pub(super) fn see_screen(&mut self, peer: String) -> Result<()> {
        self.look(peer, handoff::new_id(), false)
    }

    pub(super) fn see_camera(&mut self, peer: String) -> Result<()> {
        let p = self.peers.iter().find(|p| p.id == peer).context("That device is not one of yours")?;
        if is_online(p) && !p.camera {
            bail!("{} has no camera that it could lend, or an older Wunoo", p.name);
        }
        if let Some(app) = self.camera_user(&peer) {
            bail!("{app} has it already");
        }
        self.look(peer, handoff::new_id(), true)
    }

    fn look(&mut self, peer: String, id: String, camera: bool) -> Result<()> {
        let Some(ui) = self.ui.clone() else { bail!("Wunoo runs without a window") };
        // One window for each screen, and one for each camera.
        if let Some(old) = self.screens.seen.iter().find(|s| s.peer == peer && s.camera == camera).map(|s| s.id.clone()) {
            self.close_screen(&old);
        }
        let kind = self.peers.iter().find(|p| p.id == peer).map_or("desktop", |p| kind_name(p.kind));
        let sight = ui::Sight { id: id.clone(), device: self.name_of(&peer), kind, camera };
        let viewer = ui.open_screen(sight, self.node.use_screen(peer.clone(), id.clone()), self.tx.clone())?;
        self.node.watch_screen(peer.clone(), id.clone(), viewer);
        self.screens.seen.push(Seen { id: id.clone(), peer: peer.clone(), camera, begun: false, _first: Hurry::begin() });
        let (hevc, ask) = (Eyes::know_hevc(), id.clone());
        let ask = if camera {
            Msg::CameraAsk { id: ask, hevc, halves: true, app: String::new() }
        } else {
            Msg::ScreenAsk { id: ask, hevc, pointer: true, halves: true }
        };
        if let Err(e) = self.send(&peer, ask) {
            self.close_screen(&id);
            return Err(e);
        }
        self.remind(id, PATIENCE + Duration::from_secs(10));
        Ok(())
    }

    /// Whether what is done in the window is done there.
    pub(super) fn on_screen_hands(&self, peer: &str, id: &str, on: bool) {
        if let Some(ui) = &self.ui && self.screens.seen.iter().any(|s| s.id == id && s.peer == peer && !s.camera) {
            ui.set_usable(id, on);
        }
    }

    pub(super) fn ask_hands(&self, id: String) -> Result<()> {
        let s = self.screens.seen.iter().find(|s| s.id == id).context("That screen is not seen any more")?;
        self.send(&s.peer, Msg::ScreenHandsAsk { id })
    }

    pub(super) fn on_hands(&mut self, news: input::News) {
        match news {
            input::News::Usable { peer, id } => {
                if self.screens.shown.iter().any(|s| s.id == id) {
                    self.node.send(peer, Msg::ScreenHands { id, on: true });
                }
            }
            input::News::Cannot { peer, why } => drop(self.node.send(peer, Msg::Problem { text: why })),
        }
    }

    fn remind(&self, id: String, after: Duration) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(Input::ScreenDue(id));
        });
    }

    /// Nobody has answered by now, here or there.
    pub(super) fn screen_due(&mut self, id: &str) {
        if let Some(s) = self.screens.seen.iter().find(|s| s.id == id && !s.begun) {
            let text = format!("{} did not answer", self.name_of(&s.peer));
            self.toast(text);
            self.close_screen(id);
        }
        self.screens.offered.retain(|o| o.id != id);
        if let Some(i) = self.screens.asked.iter().position(|a| a.id == id) {
            let reason = format!("Nobody answered on {}", self.settings.name);
            self.refuse(i, reason);
        }
    }

    pub(super) fn screen_begun(&mut self, id: &str) {
        if let Some(s) = self.screens.seen.iter_mut().find(|s| s.id == id) {
            s.begun = true;
        }
    }

    /// The user has seen enough, or never got to see anything.
    pub(super) fn close_screen(&mut self, id: &str) {
        let Some(i) = self.screens.seen.iter().position(|s| s.id == id) else { return };
        let s = self.screens.seen.remove(i);
        self.node.stop_watching(s.id.clone());
        self.node.send(s.peer, Msg::ScreenEnd { id: s.id, reason: String::new() });
        if let Some(ui) = &self.ui {
            ui.close_screen(id);
        }
    }

    /// No more pictures come, and it was not us who ended it.
    pub(super) fn screen_gone(&mut self, id: &str) {
        let Some(s) = self.screens.seen.iter().find(|s| s.id == id) else { return };
        if s.camera && self.camera_user(&s.peer).is_some() {
            // A program has them now.
            return self.close_screen(id);
        }
        let name = self.name_of(&s.peer);
        self.toast(if self.online().any(|p| p.id == s.peer) {
            format!("{name} no longer {}", if s.camera { "lends its camera" } else { "shows its screen" })
        } else {
            format!("{name} is out of reach")
        });
        self.close_screen(id);
    }

    pub(super) fn close_camera_window(&mut self, peer: &str) {
        if let Some(id) = self.screens.seen.iter().find(|s| s.camera && s.peer == peer).map(|s| s.id.clone()) {
            self.close_screen(&id);
        }
    }

    /// Shows it on the phone on which they talk. The app they talk in can share what that shows.
    pub(super) fn show_in_call(&mut self) -> Result<()> {
        let (peer, _) = self.call().filter(|(_, c)| c.in_app()).context("There is no call that could show it")?;
        self.show_screen(peer.clone(), true)
    }

    /// It was only there for the call.
    pub(super) fn call_over(&mut self, peer: &str) {
        self.screens.offered.retain(|o| !o.call || o.peer != peer);
        self.screens.shown.retain(|s| !s.call || s.peer != peer);
    }

    pub(super) fn show_screen(&mut self, peer: String, call: bool) -> Result<()> {
        let id = handoff::new_id();
        self.send(&peer, Msg::ScreenOffer { id: id.clone() })?;
        self.toast(format!("Waiting for {} to open", self.name_of(&peer)));
        self.screens.offered.push(Asked { id: id.clone(), peer, sight: (false, false), call });
        // Enough to find the other device and tap on it.
        self.remind(id, PATIENCE);
        Ok(())
    }

    pub(super) fn on_screen_offer(&mut self, peer: String, id: String) {
        if let Err(e) = self.look(peer.clone(), id.clone(), false) {
            self.node.send(peer, Msg::ScreenEnd { id, reason: format!("{e:#}") });
        }
    }

    pub(super) fn on_screen_ask(&mut self, peer: String, id: String, sight: Sight) {
        if let Some(i) = self.screens.offered.iter().position(|o| o.id == id && o.peer == peer) {
            let o = self.screens.offered.remove(i);
            self.toast = None;
            self.begin_showing(Asked { sight, ..o });
            return;
        }
        if self.ui.is_none() {
            let reason = format!("Nobody can agree on {}: Wunoo runs without a window", self.settings.name);
            self.node.send(peer, Msg::ScreenEnd { id, reason });
            return;
        }
        // It only waits for the last one it asked for.
        self.screens.asked.retain(|a| a.peer != peer);
        let name = self.name_of(&peer);
        self.popup(Popup {
            tag: "screen".into(),
            title: format!("Show this screen on {name}?"),
            body: "This computer can be seen and used there until you stop".into(),
            actions: vec![("show".into(), "Show it".into()), ("refuse".into(), "Not now".into())],
            urgent: true,
            ..Default::default()
        });
        self.screens.asked.push(Asked { id: id.clone(), peer, sight, call: false });
        self.remind(id, PATIENCE);
        self.show();
    }

    pub(super) fn answer_screen(&mut self, yes: bool) -> Result<()> {
        if self.screens.asked.is_empty() {
            bail!("No device asks to see this screen");
        }
        if yes {
            let a = self.screens.asked.remove(0);
            self.close_popup("screen".into());
            self.begin_showing(a);
        } else {
            let reason = format!("{} does not show its screen now", self.settings.name);
            self.refuse(0, reason);
        }
        Ok(())
    }

    fn refuse(&mut self, i: usize, reason: String) {
        let a = self.screens.asked.remove(i);
        self.close_popup("screen".into());
        self.node.send(a.peer, Msg::ScreenEnd { id: a.id, reason });
    }

    fn begin_showing(&mut self, Asked { id, peer, sight, call }: Asked) {
        self.screens.shown.retain(|s| s.peer != peer);
        let (tx, over) = (self.tx.clone(), id.clone());
        match Showing::start(&self.node, &peer, &id, sight, move || drop(tx.send(Input::ScreenOver(over.clone())))) {
            Ok(live) => {
                let seat = self.hands.shown(&peer, &id, live.area());
                self.screens.shown.push(Shown { id, peer, call, _live: live, _seat: seat, _first: Hurry::begin() });
            }
            Err(e) => {
                let text = format!("{e:#}");
                tracing::warn!("cannot show this screen: {text}");
                self.toast(text.clone());
                self.node.send(peer, Msg::ScreenEnd { id, reason: text });
            }
        }
    }

    pub(super) fn screen_over(&mut self, id: &str) {
        self.screens.shown.retain(|s| s.id != id);
    }

    pub(super) fn stop_showing(&mut self) {
        self.screens.offered.clear();
        self.screens.shown.clear();
    }

    /// Refused or ended by the other side, whichever of the two it was.
    pub(super) fn on_screen_end(&mut self, peer: &str, id: &str, reason: String) {
        if self.camera_ended(peer, id, &reason) {
            return;
        }
        let s = &mut self.screens;
        if s.seen.iter().any(|s| s.id == id && s.peer == peer) {
            self.close_screen(id);
            if !reason.is_empty() {
                self.toast(reason);
            }
            return;
        }
        if s.asked.first().is_some_and(|a| a.id == id && a.peer == peer) {
            self.close_popup("screen".into());
        }
        let s = &mut self.screens;
        let offered = s.offered.len();
        s.asked.retain(|a| a.id != id || a.peer != peer);
        s.offered.retain(|a| a.id != id || a.peer != peer);
        s.shown.retain(|a| a.id != id || a.peer != peer);
        if s.offered.len() < offered {
            let name = self.name_of(peer);
            self.toast(if reason.is_empty() { format!("{name} did not want to see this screen") } else { reason });
        }
    }

    /// The pictures end by themselves.
    pub(super) fn screens_lost(&mut self, peer: &str) {
        if self.screens.asked.first().is_some_and(|a| a.peer == peer) {
            self.close_popup("screen".into());
        }
        self.screens.asked.retain(|a| a.peer != peer);
        self.screens.offered.retain(|a| a.peer != peer);
        self.screens.shown.retain(|s| s.peer != peer);
    }
}
