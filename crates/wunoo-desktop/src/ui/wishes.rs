//! The field one just types into. What it may mean is up to [`wunoo_core::wishes`]; here is what
//! there is around, and what happens then.

use slint::winit_030::winit::{
    event::KeyEvent,
    keyboard::{Key, ModifiersState},
};
use wunoo_core::wishes::{self, Around, Can, Does, Near, Person, Plays, Talk, Wish};
use wunoo_core::say;

use super::*;
use crate::goods::Goods;

#[derive(Default)]
pub(super) struct Wishes {
    typed: String,
    found: Vec<Wish>,
    /// It asked whether that is really meant.
    asks: Option<Wish>,
    /// The number of the one that a text is written to.
    to: String,
    /// The phone was asked for this name.
    name: Option<String>,
}

const PAGES: [(&str, Page); 6] = [
    ("now", Page::Now),
    ("message", Page::Messages),
    ("call", Page::Calls),
    ("files", Page::Files),
    ("devices", Page::Devices),
    ("settings", Page::Settings),
];

fn called(p: Page) -> String {
    match p {
        Page::Now => say!("Now"),
        Page::Messages => say!("Messages"),
        Page::Calls => say!("Calls"),
        Page::Files => say!("Files"),
        Page::Devices => say!("Devices"),
        Page::Settings => say!("Settings"),
    }
}

fn around(v: &View) -> Around {
    let plays = |on: &str, m: &view::Media| Plays {
        on: on.into(),
        id: m.id.clone(),
        title: m.title.clone(),
        artist: m.artist.clone(),
        app: m.app.clone(),
        playing: m.playing,
    };
    let there = || v.devices.iter().filter(|d| d.online);
    Around {
        devices: there()
            .map(|d| Near {
                id: d.id.clone(),
                name: d.name.clone(),
                camera: d.camera,
                can: d.abilities.iter().map(|a| Can { id: a.id.clone(), name: a.name.clone(), sign: a.sign.clone(), sure: a.sure }).collect(),
            })
            .collect(),
        plays: there().filter_map(|d| Some(plays(&d.id, d.media.as_ref()?))).chain(v.here.iter().map(|m| plays("", m))).collect(),
        people: v.contacts.iter().map(|c| Person { name: c.name.clone(), number: c.number.clone() }).collect(),
        chats: v.chats.iter().filter(|c| c.can_reply).map(|c| Talk { id: c.id.clone(), title: c.title.clone(), app: c.app.clone() }).collect(),
        phone: v.phone.clone().filter(|p| there().any(|d| d.id == *p)),
        in_call: v.call.is_some(),
        adds_monitors: v.adds && !v.screen_added,
        along: (v.along.on || !v.along.others.is_empty()).then_some(v.along.on),
        pages: PAGES.iter().map(|(id, p)| Can { id: (*id).into(), name: called(*p), sign: (*id).into(), sure: false }).collect(),
    }
}

impl Screen {
    /// Something else is typed, or there is something else around.
    pub(super) fn wish(&mut self, api: &Api) {
        self.wishes.found = wishes::wishes(&self.wishes.typed, &around(&self.view));
        self.show_wishes(api);
    }

    fn show_wishes(&mut self, api: &Api) {
        let found = self.wishes.found.clone();
        let rows = found.iter().map(|w| {
            let look = self.view.devices.iter().filter(|d| w.does == Does::Do && d.id == w.on).flat_map(|d| &d.abilities).find(|a| a.id == w.what);
            let look = look.and_then(|a| a.picture.clone());
            WishRow {
                title: (&w.title).into(),
                sign: (&w.sign).into(),
                picture: self.image(look.as_ref()).unwrap_or_default(),
                there: !w.on.is_empty(),
                asks: self.wishes.asks.as_ref() == Some(w),
            }
        });
        let rows = rows.collect();
        api.set_wishes(model(rows));
    }
}

/// What the app does for it, one after the other. None: it is something of the window.
fn does(w: &Wish) -> Vec<Action> {
    let (on, what) = (w.on.clone(), w.what.clone());
    let there = (!on.is_empty()).then(|| on.clone());
    let one = match w.does {
        Does::ContinueThere => Action::ContinueThere { player: Some(what), to: there },
        Does::ContinueHere => match what.split_once(' ') {
            Some((from, player)) => Action::ContinueHere { from: from.into(), player: Some(player.into()) },
            None => return vec![],
        },
        Does::Everywhere => Action::PlayAlong { on: None, yes: what.is_empty() },
        Does::PlayPause => Action::Media { on: there, player: what, action: MediaAction::PlayPause },
        Does::Next => Action::Media { on: there, player: what, action: MediaAction::Next },
        Does::Call => Action::Dial { number: what },
        Does::HangUp => Action::Hangup,
        Does::Ring => Action::Ring { peer: there },
        Does::Do => Action::Do { on, id: what },
        Does::SeeScreen => Action::SeeScreen { on },
        Does::SeeCamera => Action::SeeCamera { on },
        Does::ShowScreen => Action::ShowScreen { to: there },
        Does::AddMonitor => Action::AddMonitor { on },
        Does::SendFiles => Action::PickFiles { to: there },
        Does::Browse => Action::Browse { on, path: String::new() },
        Does::Find => return vec![Action::Browse { on, path: String::new() }, Action::FindInFolder { text: what }],
        Does::Copy => Action::Give { to: on, goods: Goods::Text(what) },
        Does::Open => Action::Give { to: on, goods: Goods::Page { url: what, title: String::new() } },
        Does::Text | Does::Chat | Does::Go => return vec![],
    };
    vec![one]
}

/// `go` opens a page of the main window, and there the conversation, if one is given.
pub(super) fn wire<W: ComponentHandle + 'static>(win: &W, send: Rc<impl Fn(Action) + 'static>, go: impl Fn(&W, Page, Option<&str>) + 'static)
where
    for<'a> Api<'a>: slint::Global<'a, W>,
{
    let api = win.global::<Api>();
    api.on_begins(|t| t.chars().next().is_some_and(char::is_alphanumeric));
    let (w, tell) = (win.as_weak(), send.clone());
    api.on_wish_typed(move |text| {
        let Some(w) = w.upgrade() else { return };
        let ask = SCREEN.with_borrow_mut(|s| {
            s.wishes.typed = text.into();
            s.wishes.asks = None;
            s.wish(&w.global::<Api>());
            // The phone keeps the names, and is only asked while somebody types one.
            let name = wishes::name_in(&s.wishes.typed).filter(|_| around(&s.view).phone.is_some());
            let new = name != s.wishes.name;
            s.wishes.name = name;
            new.then(|| s.wishes.name.clone().unwrap_or_default())
        });
        if let Some(query) = ask {
            tell(Action::FindContacts { query });
        }
    });
    let (w, tell) = (win.as_weak(), send.clone());
    api.on_wish_for(move |i| {
        let Some(w) = w.upgrade() else { return };
        let api = w.global::<Api>();
        let wish = SCREEN.with_borrow_mut(|s| {
            let wish = usize::try_from(i).ok().and_then(|i| s.wishes.found.get(i)).cloned()?;
            if wish.sure && s.wishes.asks.as_ref() != Some(&wish) {
                s.wishes.asks = Some(wish);
                s.show_wishes(&api);
                return None;
            }
            if wish.does == Does::Text {
                let who = s.view.contacts.iter().find(|c| c.number == wish.what).map_or(&wish.what, |c| &c.name);
                api.set_wish_to(who.into());
                s.wishes.to = wish.what;
                return None;
            }
            Some(wish)
        });
        let Some(wish) = wish else { return };
        tracing::debug!("wished for: {:?}", wish.does);
        api.set_wishing(false);
        api.invoke_wish_typed(SharedString::new());
        match wish.does {
            Does::Chat => go(&w, Page::Messages, Some(&wish.what)),
            Does::Go => {
                if let Some(p) = PAGES.iter().find(|p| p.0 == wish.what) {
                    go(&w, p.1, None);
                }
            }
            Does::Browse | Does::Find => go(&w, Page::Files, None),
            _ => {}
        }
        does(&wish).into_iter().for_each(&*tell);
    });
    api.on_wish_text(move |text| {
        let number = SCREEN.with_borrow_mut(|s| std::mem::take(&mut s.wishes.to));
        send(Action::Sms { number, text: text.into() });
    });
}

/// Ctrl+K, whatever has the keys.
pub(super) fn is_for_it(e: &KeyEvent, held: ModifiersState) -> bool {
    e.state.is_pressed() && !e.repeat && held == ModifiersState::CONTROL && matches!(&e.logical_key, Key::Character(c) if c.eq_ignore_ascii_case("k"))
}
