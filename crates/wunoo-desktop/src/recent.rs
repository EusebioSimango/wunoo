//! Which of several players people mean: of those that play, the one that began last; of
//! those that do not, the one heard last.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// Some players pause for a moment between two songs. That is not a new beginning.
const GAP: Duration = Duration::from_secs(3);

struct Seen {
    playing: bool,
    began: Instant,
    heard: Instant,
}

#[derive(Default)]
pub struct Recent(HashMap<String, Seen>);

impl Recent {
    /// What `group` has now, as (id, playing). Of players that are gone, nothing is kept.
    pub fn update<'a>(&mut self, group: &str, players: impl Iterator<Item = (&'a str, bool)>, now: Instant) {
        let mut old = std::mem::take(&mut self.0);
        for (id, playing) in players {
            let key = key(group, id);
            let seen = match old.remove(&key) {
                Some(s) if s.playing || !playing => {
                    Seen { playing, began: s.began, heard: if s.playing { now } else { s.heard } }
                }
                Some(s) if now - s.heard < GAP => Seen { playing, began: s.began, heard: now },
                None if !playing => continue,
                _ => Seen { playing, began: now, heard: now },
            };
            self.0.insert(key, seen);
        }
        let others = key(group, "");
        self.0.extend(old.into_iter().filter(|(k, _)| !k.starts_with(&others)));
    }

    /// Sorts the one people mean first.
    pub fn rank(&self, group: &str, id: &str, playing: bool) -> impl Ord + use<> {
        let at = self.0.get(&key(group, id)).map(|s| if playing { s.began } else { s.heard });
        (!playing, std::cmp::Reverse(at))
    }
}

fn key(group: &str, id: &str) -> String {
    format!("{group}|{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(r: &Recent, v: &[(&'static str, bool)]) -> Vec<&'static str> {
        let mut v = v.to_vec();
        v.sort_by_key(|(id, playing)| r.rank("", id, *playing));
        v.into_iter().map(|(id, _)| id).collect()
    }

    #[test]
    fn the_latest_to_begin_comes_first_and_stays_there() {
        let (mut r, t) = (Recent::default(), Instant::now());
        let at = |s| t + Duration::from_secs(s);
        let mut see = |v: &[(&'static str, bool)], s| {
            r.update("", v.iter().copied(), at(s));
            order(&r, v)
        };
        assert_eq!(see(&[("film", true)], 0), ["film"]);
        assert_eq!(see(&[("film", true), ("song", true)], 10), ["song", "film"]);
        // Progress on either is no news.
        assert_eq!(see(&[("film", true), ("song", true)], 60), ["song", "film"]);
        // What plays goes before what does not.
        assert_eq!(see(&[("film", true), ("song", false)], 70), ["film", "song"]);
        // Both paused: the one heard last.
        assert_eq!(see(&[("film", false), ("song", false)], 80), ["film", "song"]);
        // A real new start.
        assert_eq!(see(&[("film", true), ("song", false)], 90), ["film", "song"]);
        assert_eq!(see(&[("film", true), ("song", true)], 100), ["song", "film"]);
        // The gap before the next track of the film's playlist does not bring it up.
        assert_eq!(see(&[("film", false), ("song", true)], 110), ["song", "film"]);
        assert_eq!(see(&[("film", true), ("song", true)], 111), ["song", "film"]);
    }

    #[test]
    fn devices_do_not_disturb_each_other() {
        let (mut r, t) = (Recent::default(), Instant::now());
        r.update("a", [("x", true)].into_iter(), t);
        r.update("b", [("x", true)].into_iter(), t + Duration::from_secs(9));
        assert!(r.rank("b", "x", true) < r.rank("a", "x", true));
        r.update("b", std::iter::empty(), t + Duration::from_secs(12));
        assert!(r.rank("a", "x", true) < r.rank("b", "x", true));
    }
}
