//! The mouse and the keyboard of this computer, used from another device. Not on Windows yet: whoever
//! tries it is told so.

use std::sync::Arc;

use anyhow::Result;
use parking_lot::Mutex;
use tokio::runtime::Handle;
use wunoo_core::Msg;

use super::{clipboard::Lent, portal::Allowed, screen::Area};

pub type Lend = Arc<dyn Fn(&str) -> Option<Lent> + Send + Sync>;

#[allow(dead_code, reason = "nothing here can be used yet")]
pub enum News {
    /// The screen `id` can be used by those who see it.
    Usable { peer: String, id: String },
    Cannot { peer: String, why: String },
}

/// Whoever has it may use this computer.
pub struct Seat;

#[derive(Clone)]
pub struct Hands(Arc<Mutex<Told>>);

struct Told {
    news: Box<dyn Fn(News) + Send>,
    /// Who was told. Once is enough.
    all: Vec<String>,
}

impl Hands {
    pub fn new(_: Handle, _: Lend, news: impl Fn(News) + Send + 'static) -> Result<Self> {
        Ok(Self(Arc::new(Mutex::new(Told { news: Box::new(news), all: vec![] }))))
    }

    /// False if it is about something else.
    pub fn take(&self, peer: &str, msg: &Msg) -> bool {
        let used = matches!(
            msg,
            Msg::PointerMove { .. } | Msg::PointerButton { .. } | Msg::Scroll { .. } | Msg::TypeText { .. } | Msg::KeyPress { .. }
                | Msg::ScreenMove { .. } | Msg::ScreenTouch { .. } | Msg::ScreenPull { .. } | Msg::ScreenWheel { .. } | Msg::ScreenType { .. }
                | Msg::ScreenKey { .. }
        );
        if used {
            let mut t = self.0.lock();
            if !t.all.iter().any(|p| p == peer) {
                t.all.push(peer.into());
                t.cannot(peer);
            }
        }
        used
    }

    pub fn shown(&self, peer: &str, _: &str, _: Arc<Mutex<Area>>, _: Option<Arc<Allowed>>) -> Seat {
        self.0.lock().cannot(peer);
        Seat
    }

    pub fn gone(&self) {}
}

impl Told {
    fn cannot(&self, peer: &str) {
        (self.news)(News::Cannot { peer: peer.into(), why: "A computer with Windows cannot be used from other devices yet".into() });
    }
}

/// As X11 has them, which is how devices tell each other of keys.
pub fn keysym(c: char) -> u32 {
    match c {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        c if (' '..='~').contains(&c) || ('\u{a0}'..='\u{ff}').contains(&c) => c as u32,
        c => 0x0100_0000 | c as u32,
    }
}
