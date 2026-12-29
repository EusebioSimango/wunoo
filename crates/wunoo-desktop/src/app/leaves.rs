//! Whoever walks away with their phone need not lock this computer first. It notices, if that is
//! wanted, by the Bluetooth of the phone: Wi-Fi reaches through the whole house.

use wunoo_core::say;

use super::*;
use crate::system::{handsfree, news::{Desk, desk, untouched}, session};

/// Nobody has touched anything here for that long.
const STILL: Duration = Duration::from_secs(35);
/// Nor has the phone been here. It may only change its network.
const AWAY: Duration = Duration::from_secs(25);
/// Whoever was still busy here that long after the phone had gone is here without it.
const WITHOUT: Duration = Duration::from_secs(90);
/// While it is here, and nobody touches anything.
const LOOK: Duration = Duration::from_secs(10);
/// Whoever only reads can say that they are still here.
const WARN: Duration = Duration::from_secs(10);

/// So long after they are back it is no longer about that.
const BACK_WITHIN: Duration = Duration::from_secs(30);
/// The popup about it.
pub const BACK: &str = "back";

/// Only what is sure to be found here too. Phones seldom say where something comes from.
fn can_go_on_here(p: &Player) -> bool {
    let app = p.app.to_lowercase();
    p.playing && !p.title.is_empty() && (p.url.is_some() || app.contains("youtube") || app.contains("spotify"))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// Nothing can have happened before that time is over.
    Rest(Duration),
    /// They go on without it.
    Without,
    /// It seems they have left.
    Ask,
}

/// `still`: since anything was touched here. `missed`: since the phone was here.
fn step(still: Duration, missed: Option<Duration>) -> Step {
    match missed {
        // Nobody can leave with what they have not brought.
        None => Step::Rest(STILL),
        Some(missed) if missed.saturating_sub(still) > WITHOUT => Step::Without,
        _ if still < STILL => Step::Rest(STILL - still),
        Some(missed) if missed < AWAY => Step::Rest(LOOK),
        Some(_) => Step::Ask,
    }
}

#[derive(Debug)]
pub enum Leaves {
    /// This computer is about to be locked.
    Soon,
    Now,
    /// Not after all.
    Not,
    Failed(String),
}

fn tag(phone: &str) -> String {
    format!("leaves:{phone}")
}

/// Whether nobody touches anything while they are told what is about to happen.
async fn nobody_stays(bus: &Desk) -> bool {
    let said = Instant::now();
    while said.elapsed() < WARN {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if untouched(bus).await.is_none_or(|still| still < said.elapsed()) {
            return false;
        }
    }
    true
}

async fn watch(node: Arc<Node>, id: String, name: String, tx: UnboundedSender<Input>) {
    let Some(bus) = desk().await else { return };
    let tell = |what| drop(tx.send(Input::Leaves(id.clone(), what)));
    // When it was last here, and whether that was by Bluetooth. If not, the network has to do.
    let (mut seen, mut near) = (None::<Instant>, false);
    loop {
        // Without that nobody knows whether somebody is here.
        let Some(still) = untouched(&bus).await else { return };
        let is_near = !handsfree::is_gone(&name).await;
        near |= is_near;
        if is_near || !near && node.peers().iter().any(|p| p.id == id && is_online(p)) {
            seen = Some(Instant::now());
        }
        let rest = match step(still, seen.map(|s| s.elapsed())) {
            Step::Rest(time) => time,
            Step::Without => {
                (seen, near) = (None, false);
                STILL
            }
            Step::Ask if handsfree::answers(&name).await => {
                seen = Some(Instant::now());
                LOOK
            }
            // That took some time.
            Step::Ask if untouched(&bus).await.is_none_or(|still| still < STILL) => LOOK,
            Step::Ask => {
                tell(Leaves::Soon);
                tell(if nobody_stays(&bus).await { Leaves::Now } else { Leaves::Not });
                (seen, near) = (None, false);
                STILL
            }
        };
        tokio::time::sleep(rest).await;
    }
}

impl App {
    /// Only while this computer could be used by whoever comes by, and nobody uses it from elsewhere.
    pub(super) fn look_who_leaves(&mut self) {
        let open = self.session.is_some_and(|s| !s.locked) && !self.is_seen() && self.reaching.with().is_none();
        let with: Vec<_> = phones(&self.peers)
            .filter(|p| open && self.settings.locks_without.contains(&p.id))
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        for (id, watch) in self.guards.extract_if(|id, _| !with.iter().any(|w| w.0 == *id)).collect::<Vec<_>>() {
            watch.abort();
            self.close_popup(tag(&id));
        }
        for (id, name) in with {
            let one = || tokio::spawn(watch(self.node.clone(), id.clone(), name, self.tx.clone())).abort_handle();
            self.guards.entry(id.clone()).or_insert_with(one);
        }
    }

    pub(super) fn on_leaves(&mut self, phone: String, what: Leaves) {
        // It may have been switched off since, or somebody looks from elsewhere.
        if !self.guards.contains_key(&phone) {
            return;
        }
        match what {
            Leaves::Soon => self.popup(Popup {
                tag: tag(&phone),
                title: say!("{} is out of reach", self.name_of(&phone)),
                body: say!("This computer locks in {} seconds. Touch anything to stay.", WARN.as_secs()),
                urgent: true,
                ..Default::default()
            }),
            Leaves::Not => self.close_popup(tag(&phone)),
            Leaves::Now => {
                self.close_popup(tag(&phone));
                tracing::info!("whoever was here has left with a phone: locks");
                self.offer_to_take(&phone);
                self.left_with = Some(phone.clone());
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    if let Err(e) = session::lock(true).await {
                        let _ = tx.send(Input::Leaves(phone, Leaves::Failed(format!("{e:#}"))));
                    }
                });
            }
            Leaves::Failed(why) => self.popup(Popup {
                tag: tag(&phone),
                title: say!("This computer is not locked"),
                body: say!("{} is out of reach, but this computer could not be locked. {}", self.name_of(&phone), why),
                urgent: true,
                ..Default::default()
            }),
        }
    }

    /// What plays here waits on the phone, for whoever walks away while they listen. It goes on
    /// here until they say so: others may listen too.
    fn offer_to_take(&self, phone: &str) {
        let on = self.peers.iter().any(|p| p.id == phone && is_online(p));
        let Some(p) = self.find_player(None).filter(|p| on && p.player.playing) else { return };
        // Without its address it would have to be looked for on the web, and nobody asked for that.
        if p.player.url.is_none() {
            return;
        }
        let (id, now, peer, tx) = (p.player.id.clone(), p.now(), phone.to_string(), self.tx.clone());
        tokio::task::spawn_blocking(move || {
            if let Some(item) = handoff::from_player(&now) {
                let _ = tx.send(Input::HandoffReady { peer, player: Some(id), item: Some(Handoff { waits: true, ..item }) });
            }
        });
    }

    /// Whoever is back can go on here with what they hear on the phone they had with them. It may
    /// take a moment until that is heard of.
    pub(super) fn offer_back(&mut self) {
        let Some((phone, since)) = self.back_with.clone() else { return };
        if since.elapsed() > BACK_WITHIN {
            self.back_with = None;
            return;
        }
        let plays = self.there.get(&phone).and_then(|v| best(v)).filter(|p| can_go_on_here(&p.player));
        let Some(title) = plays.map(|p| p.player.title.clone()) else { return };
        self.back_with = None;
        self.popup(Popup {
            tag: BACK.into(),
            title: say!("Go on with {} here?", title),
            body: say!("It plays on {}", self.name_of(&phone)),
            actions: vec![(format!("here {phone}"), say!("Continue here"))],
            ..Default::default()
        });
    }

    pub(super) fn lock_without(&mut self, phone: String, on: bool) {
        if on {
            self.settings.locks_without.insert(phone);
        } else {
            self.settings.locks_without.remove(&phone);
        }
        self.settings.save(&settings::data_dir());
    }

    /// The phones that somebody may leave with. None if this computer cannot be locked.
    pub(super) fn carried(&self) -> Vec<view::Carried> {
        let all = phones(&self.peers).filter(|_| self.session.is_some());
        all.map(|p| view::Carried { id: p.id.clone(), name: p.name.clone(), on: self.settings.locks_without.contains(&p.id) }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_can_go_on_is_offered() {
        let p = |app: &str, playing| Player { app: app.into(), title: "A song".into(), playing, ..Default::default() };
        assert!(can_go_on_here(&p("YouTube Music", true)));
        assert!(can_go_on_here(&Player { url: Some("https://vimeo.com/1".into()), ..p("Chrome", true) }));
        assert!(!can_go_on_here(&p("Spotify", false)), "it is paused");
        assert!(!can_go_on_here(&p("Podcasts", true)), "nobody knows where it is from");
    }

    #[test]
    fn it_is_locked_only_if_nobody_is_there() {
        let s = Duration::from_secs;
        // The phone lies here, and somebody works, reads, or has gone without it.
        assert_eq!(step(s(3), Some(s(0))), Step::Rest(s(32)));
        assert_eq!(step(s(40), Some(s(0))), Step::Rest(LOOK));
        assert_eq!(step(s(4000), Some(s(0))), Step::Rest(LOOK));
        // Both have gone.
        assert_eq!(step(s(35), Some(s(60))), Step::Ask);
        assert_eq!(step(s(300), Some(s(26))), Step::Ask);
        // Only for a moment.
        assert_eq!(step(s(300), Some(s(20))), Step::Rest(LOOK));
        // It lies in the kitchen, and somebody goes on working.
        assert_eq!(step(s(2), Some(s(35))), Step::Rest(s(33)));
        assert_eq!(step(s(2), Some(s(100))), Step::Without);
        assert_eq!(step(s(50), Some(s(200))), Step::Without);
        // It was never here.
        assert_eq!(step(s(500), None), Step::Rest(STILL));
    }
}
