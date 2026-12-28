//! Seeing the screen of another device, and showing this one. Whoever is shown has to say
//! yes, and can see all the time that it is so.

use super::*;
use crate::linux::{hurry::Hurry, input::{self, Seat}, portal::{self, Allowed}, screen::{Cast, Eyes, Looks, Showing}, sound};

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

/// What the desktop gives away with Wayland once somebody has allowed it, and its pictures.
pub struct Given(Arc<Allowed>, Cast);

impl Given {
    async fn ask(pointer: bool) -> Result<Self> {
        let a = Arc::new(portal::screen(pointer).await?);
        let (pipe, node) = (a.pipe().await?, a.monitor.context("no monitor was chosen")?.node);
        let cast = tokio::task::spawn_blocking(move || Cast::new(pipe, node)).await??;
        Ok(Self(a, cast))
    }
}

/// Ends with this.
pub(super) struct Until(pub(super) tokio::task::AbortHandle);

impl Drop for Until {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Shown {
    id: String,
    peer: String,
    call: bool,
    /// The link is gone. It goes on when there is another one.
    away: bool,
    /// Whoever sees it can use it, too.
    used: bool,
    /// And wants to hear it.
    heard: bool,
    /// Dropping these ends it.
    sound: Option<sound::Said>,
    live: Showing,
    _seat: Seat,
    _first: Hurry,
    _allowed: Option<(Arc<Allowed>, Until)>,
}

struct Seen {
    id: String,
    peer: String,
    /// It is its camera, and not its screen.
    camera: bool,
    /// There was something to see.
    begun: bool,
    /// When the user last asked for it again.
    again: Option<Instant>,
    /// It has said that it can be heard, too.
    hearable: bool,
    /// The user wants to hear it here, also if that has to wait.
    wants: bool,
    /// What it sends is played.
    sound: Option<sound::Going>,
    _first: Hurry,
}

#[derive(Default)]
pub(super) struct Screens {
    asked: Vec<Asked>,
    /// After that, the desktop has a question of its own.
    pub(super) desktop_asks: bool,
    /// The user has said yes, and now the desktop asks as well.
    waits: Vec<(Asked, Until)>,
    shown: Vec<Shown>,
    /// Shown as the user here asked, so there is no need for another yes.
    offered: Vec<Asked>,
    seen: Vec<Seen>,
}

impl Screens {
    /// The device that sees this screen, or whose screen is seen here.
    pub(super) fn with(&self) -> Option<&str> {
        let seen = self.seen_now().map(|s| s.peer.as_str());
        self.shown.iter().map(|s| s.peer.as_str()).chain(seen).next()
    }

    /// The windows in which there is one of another device to be seen.
    pub(super) fn windows(&self) -> Vec<&str> {
        self.seen_now().map(|s| s.id.as_str()).collect()
    }

    pub(super) fn sees(&self, peer: &str) -> bool {
        self.seen_now().any(|s| s.peer == peer)
    }

    fn seen_now(&self) -> impl Iterator<Item = &Seen> {
        self.seen.iter().filter(|s| s.begun)
    }
}

/// Whoever holds a device is asked to let it be seen here.
fn asking(id: &str, camera: bool) -> Msg {
    let (id, hevc) = (id.to_string(), Eyes::know_hevc());
    if camera {
        Msg::CameraAsk { id, hevc, halves: true, app: String::new() }
    } else {
        Msg::ScreenAsk { id, hevc, pointer: true, halves: true }
    }
}

impl App {
    /// Which device asks, for the window.
    pub(super) fn screen_asked(&self) -> Option<String> {
        self.screens.asked.first().map(|a| self.name_of(&a.peer))
    }

    pub(super) fn screen_shown(&self) -> Vec<String> {
        self.screens.shown.iter().map(|s| self.name_of(&s.peer)).collect()
    }

    /// None of those is within reach now.
    pub(super) fn screen_away(&self) -> bool {
        !self.screens.shown.is_empty() && self.screens.shown.iter().all(|s| s.away)
    }

    pub(super) fn screen_heard(&self) -> bool {
        self.screens.shown.iter().any(|s| s.sound.is_some())
    }

    pub(super) fn screen_used(&self) -> bool {
        self.screens.shown.iter().any(|s| s.used)
    }

    pub(super) fn see_screen(&mut self, peer: String) -> Result<()> {
        if self.is_open(&peer, false) {
            return Ok(());
        }
        self.look(peer, handoff::new_id(), false)
    }

    /// Whether it is seen here already. Then its window comes to the front, and nobody is asked again.
    fn is_open(&mut self, peer: &str, camera: bool) -> bool {
        let Some(s) = self.screens.seen.iter_mut().find(|s| s.peer == peer && s.camera == camera) else { return false };
        s.again = Some(Instant::now());
        if let Some(ui) = &self.ui {
            ui.raise_screen(&s.id);
        }
        true
    }

    pub(super) fn see_camera(&mut self, peer: String) -> Result<()> {
        let p = self.peers.iter().find(|p| p.id == peer).context("That device is not one of yours")?;
        if is_online(p) && !p.camera {
            bail!("{} has no camera that it could lend, or an older Wunoo", p.name);
        }
        if let Some(app) = self.camera_user(&peer) {
            bail!("{app} has it already");
        }
        if self.is_open(&peer, true) {
            return Ok(());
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
        let sight = ui::Sight { id: id.clone(), peer: peer.clone(), device: self.name_of(&peer), kind, camera };
        let viewer = ui.open_screen(sight, self.node.use_screen(peer.clone(), id.clone()), self.tx.clone())?;
        self.node.watch_screen(peer.clone(), id.clone(), viewer);
        self.screens.seen.push(Seen { id: id.clone(), peer: peer.clone(), camera, begun: false, again: None, hearable: false, wants: false, sound: None, _first: Hurry::begin() });
        if let Err(e) = self.send(&peer, asking(&id, camera)) {
            self.close_screen(&id);
            return Err(e);
        }
        self.remind(id, PATIENCE + Duration::from_secs(10));
        Ok(())
    }

    /// That device is back. Whatever it was asked and has not answered yet, it has forgotten.
    pub(super) fn ask_again(&self, peer: &str) {
        for s in self.screens.seen.iter().filter(|s| s.peer == peer && !s.begun) {
            self.node.send(peer.into(), asking(&s.id, s.camera));
        }
        self.ask_camera_again(peer);
        self.ask_microphone_again(peer);
    }

    /// Whether what is done in the window is done there.
    pub(super) fn on_screen_hands(&self, peer: &str, id: &str, on: bool) {
        if let Some(ui) = &self.ui && self.screens.seen.iter().any(|s| s.id == id && s.peer == peer && !s.camera) {
            ui.set_usable(id, on);
        }
    }

    /// Whether that device is heard here, or can be.
    pub(super) fn on_screen_sound(&mut self, peer: &str, id: &str, may: bool, on: bool) {
        if self.microphone_heard(peer, id, on) {
            return;
        }
        let Some(s) = self.screens.seen.iter_mut().find(|s| s.id == id && s.peer == peer) else { return };
        let first = !std::mem::replace(&mut s.hearable, true);
        if !on {
            // It was not allowed there, or it stops for a while, as for a call on a computer.
            s.wants &= may;
            s.sound = None;
        } else if s.wants && s.sound.is_none() {
            self.play(id);
        }
        let heard = self.screens.seen.iter().any(|s| s.id == id && s.sound.is_some());
        if let Some(ui) = &self.ui {
            ui.set_sound(id, heard && on);
        }
        // As it was the last time. But nobody is asked for it unless the user wants that now.
        if first && may && self.settings.hear_screens && let Err(e) = self.hear_screen(id, true) {
            self.toast(format!("{e:#}"));
        }
    }

    pub(super) fn hear_screen(&mut self, id: &str, on: bool) -> Result<()> {
        let s = self.screens.seen.iter_mut().find(|s| s.id == id).context("That screen is not seen any more")?;
        (s.wants, s.sound) = (on, None);
        let peer = s.peer.clone();
        if on {
            self.play(id);
            // It would hear itself, and that again and again.
            for s in self.screens.shown.iter_mut().filter(|s| s.peer == peer) {
                s.heard = false;
            }
        } else if let Some(ui) = &self.ui {
            ui.set_sound(id, false);
        }
        self.send(&peer, Msg::ScreenSoundAsk { id: id.into(), on })
    }

    /// Plays what comes from the device that is seen there.
    fn play(&mut self, id: &str) {
        let Some(i) = self.screens.seen.iter().position(|s| s.id == id) else { return };
        let peer = self.screens.seen[i].peer.clone();
        let (tx, id) = (self.tx.clone(), id.to_string());
        let sound = sound::hear(self.node.hear(peer.clone()), &self.name_of(&peer), move |why| drop(tx.send(Input::NoSound(id, why))));
        self.screens.seen[i].sound = Some(sound);
    }

    /// Whoever sees this screen wants to hear this computer, or no longer.
    pub(super) fn on_sound_ask(&mut self, peer: &str, id: &str, on: bool) {
        let Some(s) = self.screens.shown.iter_mut().find(|s| s.id == id && s.peer == peer) else { return };
        s.heard = on;
        if on && self.calls.iter().any(|c| c.1.here) {
            let text = format!("{} can be heard again when the call on it is over", self.settings.name);
            self.node.send(peer.into(), Msg::Problem { text });
            self.node.send(peer.into(), Msg::ScreenSound { id: id.into(), may: true, on: false });
        }
        let both = self.screens.seen.iter().find(|s| on && s.peer == peer && s.wants).map(|s| s.id.clone());
        if let Some(id) = both {
            let _ = self.hear_screen(&id, false);
        }
    }

    /// Those who want to hear this computer do so, except while somebody calls and is heard here:
    /// they would hear themselves, and the user would not hear them.
    pub(super) fn let_hear(&mut self) {
        let call = self.calls.iter().any(|c| c.1.here);
        for s in &mut self.screens.shown {
            let on = s.heard && !call;
            if on == s.sound.is_some() {
                continue;
            }
            s.sound = on.then(|| {
                let (tx, id) = (self.tx.clone(), s.id.clone());
                sound::say(s.live.voice(), move |why| drop(tx.send(Input::NoSound(id, why))))
            });
            self.node.send(s.peer.clone(), Msg::ScreenSound { id: s.id.clone(), may: true, on });
        }
    }

    /// This computer cannot play it, or cannot let others hear what it plays.
    pub(super) fn no_sound(&mut self, id: &str, why: String) {
        if self.screens.seen.iter().any(|s| s.id == id) {
            let _ = self.hear_screen(id, false);
            self.toast(why);
        } else if let Some(s) = self.screens.shown.iter_mut().find(|s| s.id == id) {
            s.heard = false;
            let peer = s.peer.clone();
            self.node.send(peer, Msg::Problem { text: format!("{} cannot be heard: {why}", self.settings.name) });
        }
    }

    pub(super) fn ask_hands(&self, id: String) -> Result<()> {
        let s = self.screens.seen.iter().find(|s| s.id == id).context("That screen is not seen any more")?;
        self.send(&s.peer, Msg::ScreenHandsAsk { id })
    }

    pub(super) fn on_hands(&mut self, news: input::News) {
        match news {
            input::News::Usable { peer, id } => {
                self.visit_begins(&peer, &id);
                if self.screens.shown.iter().any(|s| s.id == id) {
                    self.node.send(peer, Msg::ScreenHands { id, on: true });
                }
            }
            input::News::Cannot { peer, why } => {
                if !self.visit_refused(&peer, &why) {
                    self.node.send(peer, Msg::Problem { text: why });
                }
            }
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
        let online = self.online().any(|p| p.id == s.peer);
        if online && s.again.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
            // Its pictures had stopped by then, but nobody knew that they would not go on.
            let (peer, camera) = (s.peer.clone(), s.camera);
            if let Err(e) = self.look(peer, handoff::new_id(), camera) {
                self.toast(format!("{e:#}"));
            }
            return;
        }
        self.toast(if online {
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
        self.screens.waits.retain(|(a, _)| !a.call || a.peer != peer);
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
        // It was out of reach for a moment, and asks again.
        if self.screens.asked.iter().chain(self.screens.waits.iter().map(|(a, _)| a)).any(|a| a.id == id && a.peer == peer) {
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
        self.screens.desktop_asks = portal::asks_for_screen();
        let body = if self.screens.desktop_asks {
            "It can be seen there until you stop. Your desktop asks next, also whether it can be used"
        } else {
            "This computer can be seen and used there until you stop"
        };
        self.popup(Popup {
            tag: "screen".into(),
            title: format!("Show this screen on {name}?"),
            body: body.into(),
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

    fn begin_showing(&mut self, a: Asked) {
        self.screens.shown.retain(|s| s.peer != a.peer);
        self.screens.waits.retain(|(w, _)| w.peer != a.peer);
        if !portal::is_needed() {
            return self.show_it(a, None);
        }
        let (tx, id, pointer) = (self.tx.clone(), a.id.clone(), a.sight.1);
        let asks = tokio::spawn(async move {
            let given = Given::ask(pointer).await;
            let _ = tx.send(Input::ScreenAllowed(id, given));
        });
        self.screens.waits.push((a, Until(asks.abort_handle())));
    }

    pub(super) fn screen_allowed(&mut self, id: &str, given: Result<Given>) {
        // By now nobody may want to see it any more.
        let Some(i) = self.screens.waits.iter().position(|(a, _)| a.id == id) else { return };
        let (a, _) = self.screens.waits.remove(i);
        match given {
            Ok(g) => self.show_it(a, Some(g)),
            Err(e) if e.is::<portal::Refused>() => {
                let reason = format!("{} does not show its screen now", self.settings.name);
                self.node.send(a.peer, Msg::ScreenEnd { id: a.id, reason });
            }
            Err(e) => self.cannot_show(a.peer, a.id, &e),
        }
    }

    fn cannot_show(&mut self, peer: String, id: String, e: &anyhow::Error) {
        let text = format!("{e:#}");
        tracing::warn!("cannot show this screen: {text}");
        self.toast(text.clone());
        self.node.send(peer, Msg::ScreenEnd { id, reason: text });
    }

    fn show_it(&mut self, Asked { id, peer, sight, call }: Asked, given: Option<Given>) {
        let (allowed, cast) = given.map(|Given(a, c)| (a, c)).unzip();
        let (tx, over) = (self.tx.clone(), id.clone());
        let tell = move |l| {
            let id = over.clone();
            let _ = tx.send(match l {
                Looks::Away(away) => Input::ScreenAway(id, away),
                Looks::Over => Input::ScreenOver(id),
            });
        };
        match Showing::start(&self.node, &peer, &id, sight, cast, tell) {
            Ok(live) => {
                let seat = self.hands.shown(&peer, &id, live.area(), allowed.clone());
                self.node.send(peer.clone(), Msg::ScreenSound { id: id.clone(), may: true, on: false });
                let allowed = allowed.map(|a| {
                    // The desktop has a button of its own that ends it.
                    let (tx, id, over) = (self.tx.clone(), id.clone(), a.over());
                    let until = tokio::spawn(async move {
                        if over.await.is_ok() {
                            let _ = tx.send(Input::ScreenOver(id));
                        }
                    });
                    (a, Until(until.abort_handle()))
                });
                let used = allowed.as_ref().is_none_or(|(a, _)| a.hands);
                self.screens.shown.push(Shown { id, peer, call, away: false, used, heard: false, sound: None, live, _seat: seat, _first: Hurry::begin(), _allowed: allowed });
            }
            Err(e) => self.cannot_show(peer, id, &e),
        }
    }

    pub(super) fn screen_away_now(&mut self, id: &str, away: bool) {
        let Some(s) = self.screens.shown.iter_mut().find(|s| s.id == id) else { return };
        s.away = away;
        if !away {
            // It has not heard of what changed meanwhile.
            self.node.send(s.peer.clone(), Msg::ScreenSound { id: id.into(), may: true, on: s.sound.is_some() });
        }
    }

    pub(super) fn screen_over(&mut self, id: &str) {
        self.screens.shown.retain(|s| s.id != id);
    }

    pub(super) fn stop_showing(&mut self) {
        self.screens.offered.clear();
        self.screens.waits.clear();
        self.screens.shown.clear();
    }

    /// Refused or ended by the other side, whichever of the two it was.
    pub(super) fn on_screen_end(&mut self, peer: &str, id: &str, reason: String) {
        if self.camera_ended(peer, id, &reason) || self.microphone_ended(peer, id, &reason) {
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
        s.waits.retain(|(a, _)| a.id != id || a.peer != peer);
        s.offered.retain(|a| a.id != id || a.peer != peer);
        s.shown.retain(|a| a.id != id || a.peer != peer);
        if s.offered.len() < offered {
            let name = self.name_of(peer);
            self.toast(if reason.is_empty() { format!("{name} did not want to see this screen") } else { reason });
        }
    }

    /// Pictures that come or go do so again when it is back, or end by themselves.
    pub(super) fn screens_lost(&mut self, peer: &str) {
        if self.screens.asked.first().is_some_and(|a| a.peer == peer) {
            self.close_popup("screen".into());
        }
        self.screens.asked.retain(|a| a.peer != peer);
        self.screens.waits.retain(|(a, _)| a.peer != peer);
        self.screens.offered.retain(|a| a.peer != peer);
    }
}
