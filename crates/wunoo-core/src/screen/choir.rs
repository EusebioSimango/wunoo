//! One sound on several devices at the same moment.
//!
//! The one it comes from stamps each part with the time at which it is to be heard, by its own
//! clock and a little ahead. All others know how much their clocks differ from that one, see
//! [`clock`](super::clock), and how long their own loudspeakers take, see [`steps`](super::steps).
//! They say how much time the parts had left when they came, and if that gets short for one of
//! them, all are heard a little later from then on.

use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use parking_lot::Mutex;

use super::{
    Show,
    clock::{Clock, asks_after, here},
    sound::{Ear, PART, Voice},
    steps,
};
use crate::{
    node::{Inner, Node},
    proto::Msg,
};

/// What comes out of Opus is so much later than what went in: 312 samples.
const HELD: f64 = 6500.0;
/// So far ahead it begins, in microseconds, and at most.
const AHEAD: f64 = 250e3;
const MOST: f64 = 2500e3;
/// Less than so many milliseconds left is short. Then it gets to be so many.
const SHORT: i32 = 30;
const ENOUGH: i32 = 80;
/// Until the ones that already were on their way have come.
const SETTLES: Duration = Duration::from_secs(4);
/// If sound comes so much earlier or later than it should, it has begun anew.
const BREAK: f64 = 100e3;
/// So much of each difference is believed.
const EVEN: f64 = 0.02;

/// Hands what this device plays to several others, which are all heard at the same moment.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct Choir(Mutex<Sings>);

/// Another device that plays along.
struct One {
    peer: String,
    voice: Arc<Voice>,
    /// It ends with this.
    _show: Arc<Show>,
}

struct Sings {
    voices: Vec<One>,
    /// This device joins in, too.
    own: Option<(Weak<Ear>, u32)>,
    /// Not enough for a part yet.
    rest: Vec<i16>,
    beat: Beat,
    ahead: f64,
    changed: Option<Instant>,
}

/// When what came belongs, however unevenly it is handed over.
#[derive(Default)]
struct Beat(Option<f64>);

impl Beat {
    /// When the first of what has come by `now` was heard, if it lasts so long.
    fn next(&mut self, now: f64, lasts: f64) -> f64 {
        let begins = self.0.filter(|b| (now - lasts - b).abs() < BREAK).unwrap_or(now - lasts);
        self.0 = Some(begins + lasts + (now - lasts - begins) * EVEN);
        begins
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Choir {
    /// `peer` is heard as well, through a `show` for it that has no pictures.
    pub fn join(&self, peer: String, show: Arc<Show>) {
        let mut s = self.0.lock();
        s.voices.retain(|o| o.peer != peer);
        s.voices.push(One { peer, voice: show.voice(), _show: show });
    }

    pub fn leave(&self, peer: String) {
        self.0.lock().voices.retain(|o| o.peer != peer);
    }

    /// For this device, if it can play what the others do instead of what it gets.
    pub fn own(&self) -> Arc<Ear> {
        let ear = Arc::new(Ear::along(Arc::new(Mutex::new(Clock::own())), true));
        self.0.lock().own = Some((Arc::downgrade(&ear), 0));
        ear
    }

    /// What was to be heard here next, as much of it as there is by now, in the form of
    /// [`Ear::next`]. False if nobody else is there any more.
    pub fn say(&self, samples: Vec<u8>) -> bool {
        self.say_at(&samples, here(Instant::now()))
    }

    /// False while nobody answers. Until then this device had better be heard itself.
    pub fn is_heard(&self) -> bool {
        let voices: Vec<_> = self.0.lock().voices.iter().map(|o| o.voice.clone()).collect();
        voices.iter().any(|v| v.is_heard())
    }

    /// How many milliseconds after it was handed over it is heard everywhere.
    pub fn later(&self) -> u32 {
        (self.0.lock().ahead / 1000.0) as u32
    }
}

impl Choir {
    fn say_at(&self, samples: &[u8], now: f64) -> bool {
        let mut s = self.0.lock();
        let s = &mut *s;
        const SAMPLE: f64 = steps::PART / PART as f64;
        let lasts = (samples.len() / 4) as f64 * SAMPLE;
        let mut at = s.beat.next(now, lasts) - (s.rest.len() / 2) as f64 * SAMPLE + s.ahead;
        s.rest.extend(samples.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        s.voices.retain(|o| !o.voice.is_over());
        while s.rest.len() >= PART * 2 {
            let part: Vec<i16> = s.rest.drain(..PART * 2).collect();
            for o in &s.voices {
                o.voice.say_at(&part, (at - HELD) as u64);
            }
            if let Some((ear, n)) = &mut s.own
                && let Some(ear) = ear.upgrade()
            {
                *n += 1;
                ear.bring_at(*n, at, part.iter().flat_map(|v| v.to_le_bytes()).collect());
            }
            at += steps::PART;
        }
        !s.voices.is_empty()
    }

    /// What came to `peer` had so much time left.
    fn spare(&self, peer: &str, ms: i32) {
        let mut s = self.0.lock();
        if ms >= SHORT || !s.voices.iter().any(|o| o.peer == peer) || s.changed.is_some_and(|c| c.elapsed() < SETTLES) {
            return;
        }
        let ahead = (s.ahead + f64::from(ENOUGH - ms) * 1000.0).min(MOST);
        if ahead > s.ahead {
            tracing::info!("all are heard {:.0} ms later from now on, as a device had only {ms} ms left", (ahead - s.ahead) / 1000.0);
            (s.ahead, s.changed) = (ahead, Some(Instant::now()));
        }
    }
}

#[derive(Default)]
pub(crate) struct Choirs {
    here: Mutex<Vec<Weak<Choir>>>,
    /// Those of the devices that are heard here.
    clocks: Mutex<HashMap<String, Arc<Mutex<Clock>>>>,
}

impl Choirs {
    /// `peer` has asked for the time.
    pub(crate) fn asked(&self, peer: &str, spare: Option<i32>) {
        let Some(ms) = spare else { return };
        let all: Vec<_> = self.here.lock().iter().filter_map(Weak::upgrade).collect();
        all.iter().for_each(|c| c.spare(peer, ms));
    }

    pub(crate) fn answered(&self, peer: &str, asked: u64, there: u64) {
        let now = here(Instant::now());
        if let Some(c) = self.clocks.lock().get(peer) {
            c.lock().answered(asked as f64, there as f64, now);
        }
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Node {
    /// To play what this device plays on several others at the same moment.
    pub fn choir(&self) -> Arc<Choir> {
        let c = Arc::new(Choir(Mutex::new(Sings { voices: vec![], own: None, rest: vec![], beat: Beat::default(), ahead: AHEAD, changed: None })));
        let mut all = self.inner().choirs.here.lock();
        all.retain(|c| c.strong_count() > 0);
        all.push(Arc::downgrade(&c));
        c
    }

    /// Hears what `peer` plays, at the moment at which all others do. It takes [`Ear::next_in`]
    /// for that. To be called before saying that this device plays along.
    pub fn play_along(&self, peer: String) -> Arc<Ear> {
        let inner = self.inner();
        let clock = Arc::new(Mutex::new(Clock::default()));
        inner.choirs.clocks.lock().insert(peer.clone(), clock.clone());
        let ear = Arc::new(Ear::along(clock.clone(), false));
        inner.ears.put(&peer, &ear);
        inner.runtime.spawn(ask(inner.clone(), peer, clock, Arc::downgrade(&ear)));
        ear
    }
}

/// Asks for the time there, for as long as somebody has the ear.
async fn ask(inner: Arc<Inner>, peer: String, clock: Arc<Mutex<Clock>>, ear: Weak<Ear>) {
    for asked in 0.. {
        let Some(spare) = ear.upgrade().map(|e| e.spare(asked)) else { break };
        inner.send(&peer, Msg::TimeAsk { asked: here(Instant::now()) as u64, spare });
        tokio::time::sleep(asks_after(asked)).await;
    }
    let mut all = inner.choirs.clocks.lock();
    if all.get(&peer).is_some_and(|c| Arc::ptr_eq(c, &clock)) {
        all.remove(&peer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_handed_over_unevenly_belongs_evenly() {
        let mut b = Beat::default();
        let mut last = None;
        for i in 0..2000 {
            // A hundredth of a second each time, but two at once now and then, and 3 ms late.
            let late = if i % 7 == 3 { 9000.0 } else { f64::from(i % 3) * 1500.0 };
            let at = b.next(5e6 + f64::from(i) * 1e4 + late, 1e4);
            if let Some(l) = last.replace(at) {
                assert!(i < 200 || (at - l - 1e4).abs() < 200.0, "{i}: {}", at - l);
            }
        }
        // The sound system had stopped for a while.
        assert!((b.next(5e6 + 60e6, 1e4) - (5e6 + 60e6 - 1e4)).abs() < 1.0);
    }

    #[test]
    fn if_time_gets_short_all_are_heard_later() {
        let c = Choir(Mutex::new(Sings { voices: vec![], own: None, rest: vec![], beat: Beat::default(), ahead: AHEAD, changed: None }));
        let ear = c.own();
        let b = vec![1; 1920 * 4];
        assert!(!c.say_at(&b, 9e6), "nobody else is there");
        assert_eq!(c.later(), 250);
        c.spare("anna", 5);
        assert_eq!(c.later(), 250, "it does not play along");
        drop(ear);
    }
}
