//! What to do when the Wi-Fi radio of this computer holds up what is on its way to other devices:
//! because something keeps looking for networks, or because it sleeps between two pictures. Nobody
//! would come to think of either, so it is said, together with a way out.

use super::{screens::Until, *};
use crate::system::radio::{self, Who};

/// Whoever has not done anything about it does not want to hear it all the time.
const AGAIN: Duration = Duration::from_secs(30 * 60);
/// So long it can still be answered after whatever was slow is over.
const STAYS: Duration = Duration::from_secs(60);
const SEARCHES: &str = "radio";
const SLEEPS: &str = "sleeps";

/// Much goes on when a screen has just come up.
const SETTLES: Duration = Duration::from_secs(4);
/// Two computers cannot know which one of them is asleep. So the one where somebody sits asks
/// first, and the other one only if it did not get better by then.
const AFTER_THE_OTHER: Duration = Duration::from_secs(60);
const LISTENS: Duration = Duration::from_secs(10);
/// On a good link nothing gets stuck in that time, or once or twice. If it does so often, everybody
/// sees it.
const MANY: usize = 7;

pub enum News {
    /// Something here keeps looking for Wi-Fi networks, or does so no more.
    Searches(Option<Who>),
    /// So often nothing came through while the radio may sleep, or while it had to stay awake.
    Stuck { times: usize, awake: bool },
    /// Whether it stays awake in this network, if there is a radio and somebody who knows.
    Awake(Option<bool>),
    /// It was told to, or not to any more.
    Told { awake: bool, error: Option<String> },
}

#[derive(Default)]
pub(super) struct Radio {
    /// The device with which something goes on that has to be quick. If the way there is through a
    /// radio, somebody listens for as long.
    with: Option<(String, Option<Until>)>,
    told: Option<Instant>,
    /// How often something got stuck when it was asked whether the radio should stay awake.
    asked: Option<usize>,
    /// The same, once somebody has said yes. It is to become better by that.
    before: Option<usize>,
    pub(super) awake: Option<bool>,
    /// Somebody is about to find that out.
    looks: bool,
}

/// Finds out whether what goes to that device gets stuck again and again, and tells.
async fn listen(node: Arc<Node>, peer: String, way: String, kept: bool, first: bool, tell: impl Fn(News)) {
    tokio::time::sleep(if first { SETTLES } else { AFTER_THE_OTHER }).await;
    for _ in 0..5 {
        let sleeps = radio::may_sleep(&way).unwrap_or(false);
        if !sleeps && !kept {
            return;
        }
        // Searches do the same, and there is something else to be done about them.
        if !radio::searches(&way).await
            && let Some(all) = node.silences(&peer, LISTENS).await
        {
            let times = all.len();
            if !radio::searches(&way).await {
                tracing::debug!(times, sleeps, "what is on its way gets stuck");
                return tell(News::Stuck { times, awake: !sleeps });
            }
        }
        tokio::time::sleep(LISTENS * 2).await;
    }
}

impl App {
    pub(super) fn mind_the_radio(&mut self) {
        let with = self.screens.with().or(self.camera.with()).or(self.reaching.with());
        if with == self.radio.with.as_ref().map(|w| w.0.as_str()) {
            return;
        }
        let Some(peer) = with.map(str::to_owned) else {
            self.radio.with = None;
            // If the pointer was on another device, it can do something about it only now.
            let tx = self.tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(STAYS).await;
                let _ = tx.send(Input::Radio(News::Searches(None)));
            });
            return;
        };
        // Without a link there is no way yet. It is looked at again soon.
        self.radio.with = self.node.way_to(&peer).map(|way| {
            let listens = radio::is_one(&way).then(|| {
                let (node, tx, there) = (self.node.clone(), self.tx.clone(), peer.clone());
                let kept = self.radio.before.is_some();
                let first = self.is_phone(&peer)
                    || self.screens.sees(&peer)
                    || self.camera.with() == Some(&peer)
                    || self.reaching.is_on(&peer);
                let task = tokio::spawn(async move {
                    let tell = |n| tx.send(Input::Radio(n)).is_ok();
                    let searches = async {
                        if let Err(e) = radio::watch(&way, |who| tell(News::Searches(who))).await {
                            tracing::debug!("nobody tells about searches for networks: {e:#}");
                        }
                    };
                    let sleep = listen(node, there, way.clone(), kept, first, |n| {
                        tell(n);
                    });
                    tokio::join!(searches, sleep);
                });
                Until(task.abort_handle())
            });
            (peer, listens)
        });
    }

    /// For the settings.
    pub(super) fn look_at_radio(&mut self) {
        // Several devices often come back at once.
        if std::mem::replace(&mut self.radio.looks, true) {
            return;
        }
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let awake = match radio::any() {
                Some(way) => radio::stays_awake(&way).await.ok(),
                None => None,
            };
            let _ = tx.send(Input::Radio(News::Awake(awake)));
        });
    }

    pub(super) fn on_radio(&mut self, news: News) {
        match news {
            News::Searches(who) => self.on_searches(who),
            News::Awake(awake) => {
                self.radio.looks = false;
                self.radio.awake = awake;
            }
            News::Stuck { times, awake: false } => {
                if times >= MANY && !self.settings.wifi_sleeps && self.radio.asked.is_none() {
                    self.radio.asked = Some(times);
                    self.hint(Popup {
                        tag: SLEEPS.into(),
                        title: "Your Wi-Fi keeps falling asleep".into(),
                        body: "It does that to save power, and everything between your devices waits meanwhile. \
                               To keep it awake, the connection drops for a few seconds."
                            .into(),
                        actions: vec![("awake".into(), "Keep it awake".into()), ("leave".into(), "Leave it".into())],
                        ..Default::default()
                    });
                }
            }
            News::Stuck { times, awake: true } => {
                let Some(before) = self.radio.before.take() else { return };
                // Then it was not the sleep, and there is no use in what that costs.
                let (title, body) = if times * 2 > before {
                    self.let_wifi_sleep();
                    self.keep_awake(false);
                    ("It made no difference".into(), "So your Wi-Fi may sleep again from the next connection on.".into())
                } else {
                    let now = match times {
                        0 => "Now it didn't.".into(),
                        1 => "Now it was once.".into(),
                        n => format!("Now it was {n} times."),
                    };
                    ("That helped".into(), format!("Before, everything got stuck {before} times in ten seconds. {now}"))
                };
                self.hint(Popup { tag: SLEEPS.into(), title, body, ..Default::default() });
            }
            News::Told { awake, error: None } if awake => {
                self.toast("Wi-Fi stays awake in this network now");
                // Listens anew, also if the link has survived that.
                self.radio.with = None;
            }
            News::Told { error: None, .. } => {}
            News::Told { error: Some(e), .. } => {
                self.radio.before = None;
                self.look_at_radio();
                self.toast(format!("Wi-Fi could not be changed: {e}"));
            }
        }
    }

    /// What was chosen in the message about it.
    pub(super) fn on_sleeps(&mut self, answer: &str) {
        match answer {
            "awake" => {
                self.radio.before = self.radio.asked;
                self.keep_awake(true);
            }
            "leave" => self.let_wifi_sleep(),
            _ => return,
        }
        self.no_hint(SLEEPS);
    }

    /// Where nobody overlooks it: in the window with the screen of the other device, if there is
    /// one. The desktop says nothing above a window that fills the screen, and elsewhere only one
    /// line of it is to be seen, without the button.
    fn hint(&self, p: Popup) {
        let windows = self.screens.windows();
        match &self.ui {
            Some(ui) if !windows.is_empty() => windows.iter().for_each(|id| ui.hint(id, &p)),
            _ => self.popup(p),
        }
    }

    fn no_hint(&self, tag: &str) {
        self.close_popup(tag.into());
        if let Some(ui) = &self.ui {
            ui.no_hint(tag);
        }
    }

    /// It is not asked about that again.
    fn let_wifi_sleep(&mut self) {
        self.settings.wifi_sleeps = true;
        self.settings.save(&data_dir());
    }

    pub(super) fn keep_awake(&mut self, awake: bool) {
        self.radio.awake = Some(awake);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let done = match radio::any() {
                Some(way) => radio::keep_awake(&way, awake).await,
                None => Err(anyhow!("there is no Wi-Fi radio any more")),
            };
            let _ = tx.send(Input::Radio(News::Told { awake, error: done.err().map(|e| format!("{e:#}")) }));
        });
    }

    fn on_searches(&mut self, who: Option<Who>) {
        let Some(who) = who else {
            // The next time it is something new.
            self.radio.told = None;
            return self.no_hint(SEARCHES);
        };
        if self.radio.with.is_none() || self.radio.told.is_some_and(|t| t.elapsed() < AGAIN) {
            return;
        }
        self.radio.told = Some(Instant::now());
        let (title, body, close) = match who {
            Who::Settings => (
                "Settings slows Wunoo down",
                "Its Wi-Fi page keeps searching for networks, and everything between your devices waits meanwhile.",
                true,
            ),
            Who::Somebody => (
                "A Wi-Fi search slows Wunoo down",
                "This computer keeps searching for networks, and everything between your devices waits meanwhile. If a list of networks is open, close it.",
                false,
            ),
        };
        self.hint(Popup {
            tag: SEARCHES.into(),
            title: title.into(),
            body: body.into(),
            actions: if close { vec![("close".into(), "Close Settings".into())] } else { vec![] },
            ..Default::default()
        });
    }

    pub(super) fn close_settings(&mut self) {
        self.no_hint(SEARCHES);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            if let Err(e) = radio::close_settings().await {
                let _ = tx.send(Input::Say(format!("Settings could not be closed: {e:#}")));
            }
        });
    }
}
