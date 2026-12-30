//! What goes from one device to another is seen to go there. How that looks is in `air.slint`;
//! the cards say where it begins and ends.

use std::collections::VecDeque;

use super::*;

/// Something leaves one device for another, or comes `back` as nothing came of it. A device
/// without a name is this one.
#[derive(Debug, Clone)]
pub struct Crossing {
    pub what: What,
    pub from: String,
    pub to: String,
    pub back: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum What {
    Plays,
    Files,
    Page,
    Screen,
}

/// One after the other: nobody could follow several.
#[derive(Default)]
pub(super) struct Flights {
    now: Option<Flight>,
    next: VecDeque<Crossing>,
    /// It has arrived and does not play yet, or not that one knows.
    guest: Option<(Flight, Instant)>,
}

struct Flight {
    c: Crossing,
    /// Nothing came of it, and it goes back to where it was.
    turns: bool,
    title: String,
    art: Option<Image>,
    /// What was on the other device when it left.
    before: Option<Seen>,
}

/// A player, its title, and whether it runs.
type Seen = (String, String, bool);

/// How long something may take to begin. It may never do so, and not say why.
const PATIENCE: Duration = Duration::from_secs(9);

fn seen(m: &view::Media) -> Seen {
    (m.id.clone(), m.title.clone(), m.playing)
}

/// Whether what came with this `title` is what plays there now.
fn begun(now: Option<Seen>, title: &str, before: &Option<Seen>) -> bool {
    now.is_some_and(|n| n.2 && (n.1 == title || Some(&n) != before.as_ref()))
}

impl Screen {
    pub(super) fn cross(&mut self, w: &MainWindow, c: Crossing) {
        if let Some(n) = &mut self.flights.now
            && c.back
            && n.c.what == What::Plays
            && !n.c.back
            && (&n.c.from, &n.c.to) == (&c.to, &c.from)
        {
            n.turns = true;
            w.global::<Air>().set_turns(true);
            return;
        }
        let same = |o: &Crossing| o.what == c.what && o.back == c.back && o.from == c.from && o.to == c.to;
        let f = &self.flights;
        // Two devices may both say so.
        if f.now.iter().map(|n| &n.c).chain(&f.next).any(same) || c.what == What::Plays && f.guest.iter().any(|g| same(&g.0.c)) {
            return;
        }
        self.flights.next.push_back(c);
        if self.flights.now.is_none() {
            self.take_off(w);
        }
    }

    fn take_off(&mut self, w: &MainWindow) {
        let (api, air) = (w.global::<Api>(), w.global::<Air>());
        while let Some(c) = self.flights.next.pop_front() {
            let guest = if c.back { self.flights.guest.take_if(|g| g.0.c.to == c.from) } else { None };
            if guest.is_some() {
                air.set_waits(false);
            }
            // It only comes back if it was seen to go.
            if !w.window().is_visible() || api.get_page() != Page::Now || c.back && guest.is_none() {
                continue;
            }
            let on = |id: &str| (!id.is_empty()).then(|| id.to_string());
            let source = self.playing(&on(&c.from)).map(|m| m.title.clone()).unwrap_or_default();
            let before = self.playing(&on(&c.to)).map(seen);
            let cover = self.covers.get(&c.from).map(|a| a.0.clone()).filter(|_| c.what == What::Plays);
            let art = guest.map_or_else(|| self.image(cover.as_ref()), |g| g.0.art);
            air.set_kind(
                match c.what {
                    What::Plays => "plays",
                    What::Files => "files",
                    What::Page => "page",
                    What::Screen => "screen",
                }
                .into(),
            );
            air.set_cover(c.what == What::Plays && !c.back);
            air.set_has_art(art.is_some());
            air.set_art(art.clone().unwrap_or_default());
            air.set_from((&c.from).into());
            air.set_to((&c.to).into());
            air.set_turns(false);
            air.set_start(Place::default());
            air.set_end(Place::default());
            air.set_flies(true);
            self.flights.now = Some(Flight { c, turns: false, title: source, art, before });
            return;
        }
    }

    pub(super) fn landed(&mut self, w: &MainWindow) {
        let air = w.global::<Air>();
        air.set_flies(false);
        let Some(f) = self.flights.now.take() else { return };
        if !f.turns {
            air.set_last((&f.c.to).into());
            air.set_landings(air.get_landings() + 1);
        }
        if f.c.what == What::Plays && !f.c.back && !f.turns {
            air.set_at((&f.c.to).into());
            air.set_guest_has_art(f.art.is_some());
            air.set_guest(f.art.clone().unwrap_or_default());
            air.set_waits(true);
            self.flights.guest = Some((f, Instant::now() + PATIENCE));
            self.look_after_guest(w);
        }
        if !self.flights.next.is_empty() {
            // The window has to see that this one is gone.
            let w = w.as_weak();
            Timer::single_shot(Duration::from_millis(40), move || {
                if let Some(w) = w.upgrade() {
                    SCREEN.with_borrow_mut(|s| if s.flights.now.is_none() { s.take_off(&w) });
                }
            });
        }
    }

    /// Ends its waiting once it plays, or does not.
    pub(super) fn look_after_guest(&mut self, w: &MainWindow) {
        let Some((f, until)) = &self.flights.guest else { return };
        let there = (!f.c.to.is_empty()).then(|| f.c.to.clone());
        if Instant::now() > *until || begun(self.playing(&there).map(seen), &f.title, &f.before) {
            self.flights.guest = None;
            w.global::<Air>().set_waits(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when_it_has_begun() {
        let on = |title: &str, runs| Some(("p".to_string(), title.to_string(), runs));
        assert!(!begun(None, "Song", &None));
        assert!(!begun(on("Song", false), "Song", &None));
        assert!(begun(on("Song", true), "Song", &None));
        // Other devices may call it something else.
        assert!(begun(on("Song - YouTube", true), "Song", &None));
        // It was at that already.
        assert!(!begun(on("Radio", true), "Song", &on("Radio", true)));
        assert!(begun(on("Radio", true), "Song", &on("Radio", false)));
        assert!(begun(on("Song", true), "Song", &on("Radio", true)));
    }
}
