//! This computer as a wireless display for a phone that needs nothing installed, such as a
//! Samsung with DeX. The user begins it here, says yes to the phone here, and sees it in a window.

use wunoo_core::say;

use super::*;
use crate::{system::{display::link::{self, Link}, hurry::Hurry}, view::DisplayView};
#[cfg(target_os = "linux")]
use crate::system::{display::{Showing, Told, Way}, sound};

pub enum News {
    /// The helper is there now, or something was in the way.
    Ready(Result<()>),
    /// It takes the password once before that.
    SetsUp,
    Link(link::News),
    /// Mouse and keyboard work on the phone.
    #[cfg(target_os = "linux")]
    Hands,
    /// The phone shows nothing any more, and why if something went wrong.
    #[cfg(target_os = "linux")]
    Over(Option<String>),
}

#[derive(Default)]
pub(super) struct Display {
    /// Counts them, as the last words of one may come when there is another.
    turn: u64,
    now: Option<Now>,
}

struct Now {
    state: &'static str,
    /// Of the phone.
    name: String,
    link: Option<Link>,
    seen: Option<Seen>,
}

/// The phone is seen here. On Windows, the link has the window, with the sound and the mouse.
struct Seen {
    #[cfg(target_os = "linux")]
    id: String,
    #[cfg(target_os = "linux")]
    ear: Arc<wunoo_core::Ear>,
    #[cfg(target_os = "linux")]
    sound: Option<sound::Going>,
    #[cfg(target_os = "linux")]
    _showing: Showing,
    _first: Hurry,
}

impl App {
    /// Phones can find this computer, once the user has agreed to it with a password.
    pub(super) fn be_display(&mut self) -> Result<()> {
        if self.ui.is_none() {
            bail!(say!("Wunoo runs without a window"));
        }
        if let Some(n) = &self.display.now {
            match (&n.link, &n.seen) {
                #[cfg(windows)]
                (Some(l), Some(_)) => l.raise(),
                #[cfg(target_os = "linux")]
                (_, Some(s)) => if let Some(ui) = &self.ui {
                    ui.raise_screen(&s.id);
                },
                _ => self.show(),
            }
            return Ok(());
        }
        self.display.turn += 1;
        self.display.now = Some(Now { state: "starts", name: String::new(), link: None, seen: None });
        let tell = self.tell_display();
        tokio::spawn(async move {
            let r = if link::is_set_up().await {
                Ok(())
            } else {
                tell(News::SetsUp);
                link::set_up().await
            };
            tell(News::Ready(r));
        });
        Ok(())
    }

    fn tell_display(&self) -> impl Fn(News) + Clone + Send + Sync + 'static {
        let (tx, turn) = (self.tx.clone(), self.display.turn);
        move |n| drop(tx.send(Input::Display(turn, n)))
    }

    pub(super) fn on_display(&mut self, turn: u64, news: News) {
        let tell = self.tell_display();
        let Some(now) = self.display.now.as_mut().filter(|_| turn == self.display.turn) else { return };
        match news {
            News::SetsUp => now.state = "password",
            News::Ready(Ok(())) => {
                now.state = "starts";
                now.link = Some(Link::begin(move |n| tell(News::Link(n))));
            }
            News::Ready(Err(e)) => self.end_display(Some(format!("{e:#}"))),
            News::Link(link::News::Visible) => now.state = "visible",
            News::Link(link::News::Linking) => now.state = "links",
            News::Link(link::News::Asks(name)) => {
                (now.state, now.name) = ("asks", name.clone());
                self.popup(Popup {
                    tag: "display".into(),
                    title: say!("Show {} here?", name),
                    body: say!("It wants to use this computer as a wireless display"),
                    actions: vec![("yes".into(), say!("Show it")), ("no".into(), say!("Not now"))],
                    urgent: true,
                    ..Default::default()
                });
                self.show();
            }
            // It goes on by itself once somebody has changed that.
            #[cfg(windows)]
            News::Link(link::News::Taken) => now.state = "taken",
            #[cfg(windows)]
            News::Link(link::News::Linked) => {
                now.state = "shows";
                now.seen = Some(Seen { _first: Hurry::begin() });
            }
            #[cfg(windows)]
            News::Link(link::News::Over(why)) => self.end_display(why),
            #[cfg(target_os = "linux")]
            News::Link(link::News::Linked { phone, own }) => {
                if let Err(e) = self.show_display(phone, own) {
                    self.end_display(Some(format!("{e:#}")));
                }
            }
            #[cfg(target_os = "linux")]
            News::Link(link::News::Over(why)) | News::Over(why) => self.end_display(why),
            #[cfg(target_os = "linux")]
            News::Hands => {
                if let (Some(ui), Some(s)) = (&self.ui, &now.seen) {
                    ui.set_usable(&s.id, true);
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn show_display(&mut self, phone: std::net::Ipv4Addr, own: std::net::Ipv4Addr) -> Result<()> {
        let tell = self.tell_display();
        let (Some(ui), Some(now)) = (&self.ui, &mut self.display.now) else { return Ok(()) };
        let (id, way) = (handoff::new_id(), Way::default());
        let hand = Arc::new(way.hand(tokio::runtime::Handle::current()));
        let sight = ui::Sight { id: id.clone(), peer: String::new(), device: now.name.clone(), kind: "desktop", camera: false, monitor: false, way: Some(way.clone()) };
        let viewer = ui.open_screen(sight, hand, self.tx.clone())?;
        let (hands, over) = (tell.clone(), tell);
        let told = Told { hands: Box::new(move || hands(News::Hands)), over: Box::new(move |why| over(News::Over(why))) };
        let ear = wunoo_core::Ear::plain();
        now.state = "shows";
        now.seen = Some(Seen { id: id.clone(), ear: ear.clone(), sound: None, _showing: Showing::begin(phone, own, way, viewer, ear, told), _first: Hurry::begin() });
        self.hear_display(&id, true);
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn hear_display(&mut self, _: &str, _: bool) -> bool {
        false
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn close_display(&mut self, _: &str) -> bool {
        false
    }

    /// False if it is not about this.
    #[cfg(target_os = "linux")]
    pub(super) fn hear_display(&mut self, id: &str, on: bool) -> bool {
        let Some(n) = &mut self.display.now else { return false };
        let Some(s) = n.seen.as_mut().filter(|s| s.id == id) else { return false };
        let (tx, this) = (self.tx.clone(), id.to_string());
        s.sound = on.then(|| sound::hear_calmly(s.ear.clone(), &n.name, move |why| drop(tx.send(Input::NoSound(this, why)))));
        if let Some(ui) = &self.ui {
            ui.set_sound(id, on);
        }
        true
    }

    /// The window was closed. False if it is not about this.
    #[cfg(target_os = "linux")]
    pub(super) fn close_display(&mut self, id: &str) -> bool {
        let this = self.display.now.as_ref().and_then(|n| n.seen.as_ref()).is_some_and(|s| s.id == id);
        if this {
            self.end_display(None);
        }
        this
    }

    pub(super) fn answer_display(&mut self, yes: bool) {
        self.close_popup("display".into());
        let Some(now) = self.display.now.as_mut().filter(|n| n.state == "asks") else { return };
        if let Some(l) = now.link.as_ref().filter(|_| yes) {
            now.state = "links";
            l.answer(true);
        } else {
            self.end_display(None);
        }
    }

    /// Everything is as before soon after this.
    pub(super) fn end_display(&mut self, why: Option<String>) {
        let Some(now) = self.display.now.take() else { return };
        self.close_popup("display".into());
        #[cfg(not(target_os = "linux"))]
        drop(now);
        #[cfg(target_os = "linux")]
        if let Some(s) = now.seen {
            if let Some(ui) = &self.ui {
                ui.close_screen(&s.id);
            }
            // The phone is told first that it is over, and for that it still needs the link.
            let link = now.link;
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(700)).await;
                drop(link);
            });
        }
        if let Some(why) = why {
            self.toast(why);
        }
    }

    pub(super) fn display_view(&self) -> DisplayView {
        self.display.now.as_ref().map(|n| DisplayView { state: n.state.into(), name: n.name.clone() }).unwrap_or_default()
    }
}
