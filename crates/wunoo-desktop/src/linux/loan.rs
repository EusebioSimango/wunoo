//! Lends a text to whoever pastes next. The clipboard belongs to a window of its own meanwhile:
//! only so one learns when the text was fetched, and the next one may take its place.

use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use parking_lot::{Condvar, Mutex};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent,
            SelectionRequestEvent, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

/// The desktop has to tell the programs about it first. It takes no longer than that.
const TOLD: Duration = Duration::from_millis(120);
/// Whoever has not fetched it by then does not want it.
const PATIENCE: Duration = Duration::from_millis(400);
/// So long it takes to where it was pasted.
const ON_ITS_WAY: Duration = Duration::from_millis(15);
/// If nobody says when that was.
const SURELY: Duration = Duration::from_millis(120);

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        UTF8_STRING,
        PLAIN: b"text/plain",
        PLAIN_UTF8: b"text/plain;charset=utf-8",
        // Whoever remembers what was copied leaves this out.
        SECRET: b"x-kde-passwordManagerHint",
    }
}

#[derive(Default)]
pub struct Now {
    text: String,
    /// How often somebody wanted to know what there is, and how often it was fetched.
    asked: u32,
    fetched: u32,
}

type Shared = Arc<(Mutex<Now>, Condvar)>;

pub struct Loans {
    conn: Arc<RustConnection>,
    win: u32,
    atoms: Atoms,
    now: Shared,
}

/// A text that can be pasted now.
pub enum Lent {
    /// How often it was fetched before the keys for that were pressed.
    Heard(Shared, u32),
    /// By something else than [`Loans`], which does not tell.
    Unheard,
}

impl Lent {
    /// Until it was pasted. The keys for that have to be pressed already.
    pub fn wait(self) {
        let Lent::Heard(shared, before) = self else { return thread::sleep(SURELY) };
        let (now, heard) = &*shared;
        let until = Instant::now() + PATIENCE;
        let mut n = now.lock();
        while n.fetched == before && !heard.wait_until(&mut n, until).timed_out() {}
        drop(n);
        thread::sleep(ON_ITS_WAY);
    }
}

impl Loans {
    /// `own`: the window of this app that asks about all that is copied.
    pub fn new(own: u32) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let atoms = Atoms::new(&conn)?.reply()?;
        let (win, root) = (conn.generate_id()?, conn.setup().roots[screen].root);
        conn.create_window(0, win, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())?;
        conn.flush()?;
        let (conn, now) = (Arc::new(conn), Shared::default());
        let (c, n) = (conn.clone(), now.clone());
        thread::Builder::new().name("clipboard-lent".into()).spawn(move || {
            while let Ok(e) = c.wait_for_event() {
                if let Event::SelectionRequest(r) = e
                    && let Err(e) = answer(&c, &atoms, &n, &r, r.requestor == own)
                {
                    tracing::debug!("cannot lend a text: {e:#}");
                }
            }
        })?;
        Ok(Self { conn, win, atoms, now })
    }

    /// Nothing else was copied since, or marked.
    pub fn has(&self, marked: bool) -> bool {
        let what = if marked { AtomEnum::PRIMARY.into() } else { self.atoms.CLIPBOARD };
        let owner = || Ok::<_, anyhow::Error>(self.conn.get_selection_owner(what)?.reply()?.owner);
        owner().is_ok_and(|w| w == self.win)
    }

    /// Nothing was marked before.
    pub fn unmark(&self) {
        let _ = self.conn.set_selection_owner(NONE, AtomEnum::PRIMARY.into(), CURRENT_TIME).map(drop);
        let _ = self.conn.flush();
    }

    /// None if nobody takes notice of it: whoever pastes then gets what was there before.
    pub fn lend(&self, text: &str) -> Result<Option<Lent>> {
        let (now, heard) = &*self.now;
        *now.lock() = Now { text: text.into(), ..Default::default() };
        // Terminals paste what is marked, and others what was copied.
        for s in [AtomEnum::PRIMARY.into(), self.atoms.CLIPBOARD] {
            self.conn.set_selection_owner(self.win, s, CURRENT_TIME)?;
        }
        self.conn.flush()?;
        let until = Instant::now() + TOLD;
        let mut n = now.lock();
        // A desktop reads at once what was copied, to keep it, and tells the programs.
        while n.fetched == 0 && !heard.wait_until(&mut n, until).timed_out() {}
        Ok((n.asked + n.fetched > 0).then(|| Lent::Heard(self.now.clone(), n.fetched)))
    }
}

fn answer(conn: &RustConnection, a: &Atoms, now: &Shared, r: &SelectionRequestEvent, own: bool) -> Result<()> {
    let property = if r.property == NONE { r.target } else { r.property };
    let kinds = r.target == a.TARGETS;
    let text = [a.UTF8_STRING, a.PLAIN_UTF8, a.PLAIN].contains(&r.target);
    if kinds {
        let all = [a.TARGETS, a.UTF8_STRING, a.PLAIN_UTF8, a.PLAIN, a.SECRET];
        conn.change_property32(PropMode::REPLACE, r.requestor, property, AtomEnum::ATOM, &all)?;
    } else if text {
        let t = now.0.lock().text.clone();
        conn.change_property8(PropMode::REPLACE, r.requestor, property, r.target, t.as_bytes())?;
    } else if r.target == a.SECRET {
        conn.change_property8(PropMode::REPLACE, r.requestor, property, r.target, b"secret")?;
    }
    let there = kinds || text || r.target == a.SECRET;
    let told = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: r.time,
        requestor: r.requestor,
        selection: r.selection,
        target: r.target,
        property: if there { property } else { NONE },
    };
    conn.send_event(false, r.requestor, EventMask::NO_EVENT, told)?;
    conn.flush()?;
    if (kinds || text) && !own {
        let mut n = now.0.lock();
        n.asked += u32::from(kinds);
        n.fetched += u32::from(text);
        now.1.notify_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use arboard::{Clipboard, GetExtLinux, LinuxClipboardKind::Primary};

    /// Needs a display that nobody uses: `DISPLAY=:98 cargo test … -- --ignored`.
    #[test]
    #[ignore]
    fn what_is_lent_is_fetched_before_the_next_one_comes() {
        let loans = Loans::new(0).unwrap();
        // No desktop is there that takes notice.
        assert!(loans.lend("nobody").unwrap().is_none());
        let mut program = Clipboard::new().unwrap();
        for word in ["ç", "ã", "😀"] {
            loans.lend(word).unwrap();
            let lent = Lent::Heard(loans.now.clone(), 0);
            let slow = thread::spawn(|| {
                thread::sleep(Duration::from_millis(150));
                Clipboard::new().unwrap().get_text().unwrap()
            });
            let since = Instant::now();
            lent.wait();
            assert!((150..380).contains(&since.elapsed().as_millis()), "{:?}", since.elapsed());
            assert_eq!(slow.join().unwrap(), word);
            assert_eq!(program.get().clipboard(Primary).text().unwrap(), word);
        }
    }
}
