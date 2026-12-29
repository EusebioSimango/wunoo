//! One shortcut that is heard whatever program is in front, for the field one just types into. With
//! Wayland only the desktop hears all keys. There somebody can give `wunoo type` a shortcut in its
//! settings.

use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use x11rb::{
    NONE,
    connection::Connection,
    protocol::{
        Event,
        xproto::{ClientMessageEvent, ConnectionExt, CreateWindowAux, EventMask, GrabMode, InputFocus, ModMask, WindowClass},
    },
    rust_connection::RustConnection,
};

use super::portal;

/// The first that no other program has taken, by the name that X11 has for the key.
const KEYS: [(u32, &str); 2] = [(0x20, "Ctrl Alt Space"), (0x6a, "Ctrl Alt J")];
/// A key that is held comes again and again. Nobody is so quick.
const AGAIN: Duration = Duration::from_millis(250);

pub struct Shortcut {
    conn: Arc<RustConnection>,
    win: u32,
    name: &'static str,
}

impl Shortcut {
    pub fn new(pressed: impl Fn() + Send + 'static) -> Result<Self> {
        if portal::is_needed() {
            bail!("only the desktop hears all keys");
        }
        let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
        let root = conn.setup().roots[screen].root;
        let win = conn.generate_id()?;
        conn.create_window(0, win, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())?;
        let (min, max) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let map = conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        let code = |sym| map.keysyms.chunks(map.keysyms_per_keycode.into()).position(|k| k.first() == Some(&sym)).map(|i| min + i as u8);
        let taken = KEYS.iter().find(|(sym, _)| code(*sym).is_some_and(|c| grab(&conn, root, c).is_ok()));
        let (_, name) = taken.context("other programs have taken all shortcuts for it")?;
        conn.flush()?;
        let conn = Arc::new(conn);
        let own = conn.clone();
        thread::Builder::new().name("shortcut".into()).spawn(move || {
            let mut last: Option<Instant> = None;
            while let Ok(e) = own.wait_for_event() {
                match e {
                    Event::KeyPress(_) => {
                        if last.replace(Instant::now()).is_none_or(|t| t.elapsed() > AGAIN) {
                            pressed();
                        }
                    }
                    Event::KeyRelease(_) => last = Some(Instant::now()),
                    // Enough. All is given back with the connection.
                    Event::ClientMessage(_) => return,
                    _ => {}
                }
            }
        })?;
        Ok(Self { conn, win, name })
    }

    pub fn name(&self) -> &'static str {
        self.name
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        let _ = self.conn.send_event(false, self.win, EventMask::NO_EVENT, ClientMessageEvent::new(32, self.win, NONE, [0; 5]));
        let _ = self.conn.flush();
    }
}

/// With Caps Lock and Num Lock, too, which count as keys that are held.
fn grab(conn: &RustConnection, root: u32, code: u8) -> Result<()> {
    let with = ModMask::CONTROL | ModMask::M1;
    let locks = [ModMask::from(0u16), ModMask::LOCK, ModMask::M2, ModMask::LOCK | ModMask::M2];
    for (i, l) in locks.iter().enumerate() {
        if let Err(e) = conn.grab_key(false, root, with | *l, code, GrabMode::ASYNC, GrabMode::ASYNC)?.check() {
            for l in &locks[..i] {
                conn.ungrab_key(code, root, with | *l)?;
            }
            return Err(e.into());
        }
    }
    Ok(())
}

/// Some desktops do not give the keyboard to a window that comes by itself. Nobody has clicked, but
/// somebody has asked for this one with a key.
pub fn focus(win: u32) {
    let give = || -> Result<()> {
        let (conn, _) = x11rb::connect(None)?;
        Ok(conn.set_input_focus(InputFocus::PARENT, win, x11rb::CURRENT_TIME)?.check()?)
    };
    if let Err(e) = give() {
        tracing::debug!("the window does not get the keyboard: {e:#}");
    }
}

/// Where the mouse is, in dots of the screen.
pub fn pointer() -> Option<(i32, i32)> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    let p = conn.query_pointer(conn.setup().roots[screen].root).ok()?.reply().ok()?;
    Some((p.root_x.into(), p.root_y.into()))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use x11rb::protocol::xtest::ConnectionExt as _;

    use super::*;

    /// With keys that are really pressed, so only on a display that nobody uses.
    #[test]
    fn it_is_heard_and_given_back() {
        if std::env::var("DISPLAY").is_ok_and(|d| d.starts_with(":0") || d.starts_with(":1")) || std::env::var_os("DISPLAY").is_none() {
            return println!("not on a display that somebody uses");
        }
        let (tx, rx) = mpsc::channel();
        let Ok(first) = Shortcut::new(move || { let _ = tx.send(()); }) else { return println!("no display") };
        // Whoever comes second gets another one.
        let second = Shortcut::new(|| ()).unwrap();
        assert_eq!((first.name(), second.name()), (KEYS[0].1, KEYS[1].1));
        let (conn, _) = x11rb::connect(None).unwrap();
        let (min, max) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let map = conn.get_keyboard_mapping(min, max - min + 1).unwrap().reply().unwrap();
        let code = |sym| min + map.keysyms.chunks(map.keysyms_per_keycode.into()).position(|k| k.contains(&sym)).unwrap() as u8;
        // Control and Alt at the left.
        let all = [code(0xffe3), code(0xffe9), code(0x20)];
        let press = |how, k| drop(conn.xtest_fake_input(how, k, 0, NONE, 0, 0, 0).unwrap().check());
        all.iter().for_each(|k| press(2, *k));
        all.iter().rev().for_each(|k| press(3, *k));
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(first);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(Shortcut::new(|| ()).unwrap().name(), KEYS[0].1);
        assert!(pointer().is_some());
    }
}
