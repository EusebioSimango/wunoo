//! Whoever has just put Wunoo on this computer may not have it on the phone yet. The installers bring the app
//! for Android with them, so the phone gets it from here, with nothing but its camera and a browser.

use std::{path::PathBuf, sync::LazyLock};

use wunoo_core::give::Giving;

use super::*;
use crate::view::Give;

/// The app for Android, if it came with this one.
static APP: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    #[cfg(debug_assertions)]
    if let Some(it) = std::env::var_os("WUNOO_APK") {
        return Some(it.into());
    }
    let here = std::env::current_exe().ok()?.canonicalize().ok()?;
    // Windows, a Mac, and Linux.
    ["wunoo.apk", "../Resources/wunoo.apk", "../share/wunoo/wunoo.apk"].iter().map(|at| here.with_file_name("").join(at)).find(|at| at.is_file())
});

pub(super) struct Gives {
    giving: Arc<Giving>,
    /// There can be several networks: which of its links.
    which: usize,
    /// Instead of the code for pairing.
    shown: bool,
    /// So many had it when it was shown.
    had: u32,
}

impl App {
    pub(super) fn give_app(&mut self) -> Result<()> {
        if let Some(g) = &mut self.gives {
            (g.shown, g.had) = (true, g.giving.taken().done);
            return Ok(());
        }
        let app = APP.as_ref().context("the app for phones did not come with this one")?;
        let giving = self.node.give_app(app.to_string_lossy().into_owned())?;
        let (weak, tx) = (Arc::downgrade(&giving), self.tx.clone());
        self.gives = Some(Gives { giving, which: 0, shown: true, had: 0 });
        tokio::spawn(async move {
            while weak.strong_count() > 0 && tx.send(Input::Gives).is_ok() {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        });
        Ok(())
    }

    pub(super) fn give_another_way(&mut self) {
        if let Some(g) = &mut self.gives {
            g.which += 1;
        }
    }

    /// Back to the code for pairing. Whoever is still getting the app gets all of it.
    pub(super) fn show_pair_code(&mut self) {
        if let Some(g) = &mut self.gives {
            g.shown = false;
        }
    }

    /// Time has passed.
    pub(super) fn look_who_takes(&mut self) {
        // It can be had for as long as somebody pairs here.
        if self.pairing.link.is_none() {
            self.gives = None;
        }
        let Some(g) = self.gives.as_mut().filter(|g| g.shown && g.giving.taken().done > g.had) else { return };
        g.shown = false;
        self.toast(say!("Wunoo is on the phone. Open it there, and point it at this code."));
    }

    pub(super) fn pairing_view(&self) -> Pairing {
        let give = self.gives.as_ref().filter(|g| g.shown).map(|g| {
            let (links, t) = (g.giving.links(), g.giving.taken());
            let on = t.bytes > 0 && t.bytes < t.total;
            let part = if on { t.bytes as f32 / t.total as f32 } else { 0.0 };
            Give {
                more: links.len() > 1,
                link: links.get(g.which % links.len().max(1)).cloned(),
                part,
                says: match () {
                    () if on => say!("{}% is there", ((part * 100.0) as u32).min(99)),
                    () if t.opened > 0 => say!("The other phone has found it."),
                    () => say!("Waiting for the other phone"),
                },
            }
        });
        Pairing { can_give: APP.is_some(), give, ..self.pairing.clone() }
    }
}
