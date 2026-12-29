//! How coarse pictures have to be to fit the link, and how they get sharp from there.
//!
//! What changes has to be there soon, so it is as coarse as it takes. Whenever there is room it
//! gets sharper, a few tiles at a time from top to bottom, so few that whatever happens next
//! does not have to wait for them. All else is left as it is, which costs next to nothing.
//!
//! What gets sharper goes all the way at once: to get there in small steps would take several
//! times as many bytes, each of them for something that is gone with the next step.
//!
//! For the same reason something sharp that only moves, like a page that is scrolled, does not
//! get coarse if that can be helped, even if its first picture takes a little longer. Those
//! after it take little, as nearly all of what they show is over there already. If it got
//! coarse, each of them would take as much and look bad, and in the end all would have to be
//! made anew.

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use anyhow::Result;
use wunoo_core::Room;

use super::{Part, Patch};

/// From 0 to 51. Below this no difference is seen.
const FINE: i32 = 20;
/// As fine as what moves needs to be, and as what is there for the first moment.
const SHARP: i32 = 27;
/// Text can well be read. Rather than coarser than that, a picture takes a little longer.
const READ: i32 = 36;
const COARSEST: i32 = 51;

/// How large pictures of a screen get, compared to 28: how often they double. As measured.
const SIZES: [(f64, f64); 7] = [(10.0, 1.7), (20.0, 0.62), (28.0, 0.0), (34.0, -0.46), (40.0, -1.07), (48.0, -2.4), (51.0, -3.4)];
/// Bytes for each bit of detail that is new and [`SHARP`], and for one that is sharp and gets
/// [`FINE`]. It depends on what there is to see.
const USUAL: f64 = 0.12;
const FINER_THAN_THAT: f64 = 0.06;

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// While something moves, each picture may take this long on the link: 30 a second.
const EACH: Duration = ms(33);
/// A few of them may take longer, or all if they would be too coarse otherwise.
const LARGE: Duration = ms(66);
const LARGER: Duration = ms(100);
/// Something sharp that begins to move, to keep it sharp.
const ONCE: Duration = ms(200);
/// It is a few of them if there are so many others in between, and after this much time it is
/// something else that begins.
const SOME: u32 = 4;
const APART: Duration = ms(500);

/// To get sharper while nothing moves. What moves next has to wait for it.
const STILL: Duration = ms(70);
/// The same for what is sharp, and gets fine. That is done only for what stays for a while, or
/// a lot would be sent for nothing.
const FINER: Duration = ms(25);
const STAYS: Duration = ms(500);
/// Things that change within this time belong together.
const TOGETHER: Duration = ms(300);
/// Something that is seen to move all the time does so more often than this.
const FAST: Duration = ms(40);
/// Whoever scrolls stops for less than that.
const QUIET: Duration = ms(120);

/// While something moves all the time, one in so many pictures may take longer to make some of it
/// sharp.
const TURN: u32 = 8;
/// Smaller steps than this are not worth what they take.
const WORTH: i32 = 6;

/// What the encoder can do.
#[derive(Debug, Clone, Copy)]
pub struct Able {
    /// How many tiles a picture has, across and down, if it can make some of them alone. One if
    /// it cannot.
    pub tiles: (usize, usize),
    /// Some of them can be finer than others in the same picture.
    pub mixes: bool,
    /// It may make a picture more than once, until it fits.
    pub again: bool,
    pub size: (u32, u32),
}

/// What is known of a picture.
#[derive(Debug, Clone, Default)]
pub struct Look {
    /// The tiles that are not what they were.
    pub changed: Vec<bool>,
    /// How much there is to see on each. May be empty if there is only one.
    pub detail: Vec<u32>,
}

/// Of the last picture of something that moved.
#[derive(Clone, Copy)]
struct Last {
    qp: i32,
    bytes: usize,
    tiles: usize,
    /// What it would have taken if it was [`SHARP`], and how many more pictures it is not worth
    /// finding that out.
    sharp: usize,
    skip: u32,
}

#[derive(Clone, Copy)]
struct Motion {
    /// It moves all the time.
    again: bool,
    /// The same is over there already, and sharp, only somewhere else.
    kept: bool,
    /// Nothing has taken long for a while.
    apart: bool,
    /// Something that does not move is coarse.
    others: bool,
}

/// What to do while nothing moves.
#[derive(Debug, PartialEq)]
pub enum Rest {
    /// Get so many tiles so fine as fit in this time.
    Better(i32, Duration),
    /// Nothing for this long, unless something moves.
    Wait(Duration),
    Done,
}

pub struct Grain {
    able: Able,
    /// How coarse each tile is over there, at worst.
    there: Vec<i32>,
    detail: Vec<u32>,
    /// Bytes for each bit of detail, see [`USUAL`].
    each: f64,
    finer: f64,
    /// `None` if nothing has moved since something else was made better.
    last: Option<Last>,
    /// The size of a picture on which nothing is new.
    nothing: usize,
    /// Which tile is next to get sharper.
    at: usize,
    /// When something moved, how often it does, and when a picture of it took long.
    moved: Option<Instant>,
    every: Option<Duration>,
    large: Option<Instant>,
    /// How many pictures have passed since that, and since something else got sharper.
    quick: u32,
    waited: u32,
    /// How many took longer to make some of it sharp, and it still is not.
    turns: u32,
}

/// Makes video of the picture that is being looked at, so coarse.
pub trait Make: FnMut(i32, Part) -> Result<Vec<u8>> {}
impl<T: FnMut(i32, Part) -> Result<Vec<u8>>> Make for T {}

impl Grain {
    pub fn new(able: Able) -> Self {
        let all = able.tiles.0 * able.tiles.1;
        Self {
            able,
            there: vec![COARSEST; all],
            detail: vec![],
            each: USUAL,
            finer: FINER_THAN_THAT,
            last: None,
            nothing: 0,
            at: 0,
            moved: None,
            every: None,
            large: None,
            quick: 0,
            waited: 0,
            turns: 0,
        }
    }

    /// How coarse the worst part is, over there.
    pub fn worst(&self) -> i32 {
        self.there.iter().copied().max().unwrap_or(FINE)
    }

    /// The same for all there is to see, on average.
    #[cfg(all(test, target_os = "linux"))]
    pub fn mean(&self) -> i32 {
        let all: f64 = self.detail.iter().map(|d| f64::from(*d)).sum();
        let sum: f64 = self.there.iter().zip(&self.detail).map(|(t, d)| f64::from(*t) * f64::from(*d)).sum();
        if all > 0.0 { (sum / all).round() as i32 } else { self.worst() }
    }

    /// What these tiles take if all on them is new, more or less.
    fn takes(&self, tiles: impl Iterator<Item = usize>, qp: i32) -> f64 {
        tiles.map(|t| f64::from(self.detail[t])).sum::<f64>() * self.each * (size(qp) - size(SHARP)).exp2()
    }

    /// What it takes to get this one so fine from what is there.
    fn takes_more(&self, tile: usize, to: i32) -> f64 {
        match self.there[tile] {
            t if t <= to => 0.0,
            t if t <= READ => f64::from(self.detail[tile]) * self.finer,
            _ => self.takes(std::iter::once(tile), to),
        }
    }

    /// These would have taken so many. From that it can be told better what others take.
    fn learn_from(&mut self, tiles: Range<usize>, to: i32, bytes: usize) {
        let expected: f64 = tiles.clone().map(|t| self.takes_more(t, to)).sum();
        if expected > 400.0 {
            let by = (bytes.saturating_sub(self.nothing) as f64 / expected).clamp(0.4, 2.5).powf(0.7);
            let coarse = tiles.clone().filter(|t| self.there[*t] > READ).count();
            if coarse * 2 > tiles.len() {
                self.each = (self.each * by).clamp(USUAL / 8.0, USUAL * 8.0);
            } else {
                self.finer = (self.finer * by).clamp(FINER_THAN_THAT / 8.0, FINER_THAN_THAT * 8.0);
            }
        }
    }

    /// To be called after the first picture, while the same one is still being looked at.
    pub fn learn(&mut self, make: &mut impl Make) -> Result<()> {
        if self.able.again {
            self.nothing = make(COARSEST, Part::Only(&[]))?.len();
        }
        Ok(())
    }

    /// Something has moved. How often it does so, if it is not the first time.
    fn moves_now(&mut self, now: Instant) -> Option<Duration> {
        let gap = self.moved.replace(now).map(|t| now.duration_since(t)).filter(|g| *g < TOGETHER);
        self.every = gap.map(|g| self.every.map_or(g, |e| (e + g) / 2));
        self.every
    }

    /// How long a picture may take on the link that is so coarse.
    fn patience(&self, qp: i32, m: Motion) -> Duration {
        match qp {
            ..=READ if m.kept && m.apart => ONCE,
            ..=SHARP if !m.again && m.apart => LARGER,
            ..=SHARP if self.quick < SOME => EACH * 5 / 4,
            _ if m.kept && qp >= READ => LARGER,
            // All of it follows, so that something is there soon.
            _ if !m.again && !m.kept => EACH,
            // The others get their share.
            _ if m.others => LARGE * 2 / 3,
            _ => LARGE,
        }
    }

    /// These tiles are not what they were. All of them, and nothing to go on from, if it is a
    /// `key`. Returns `None` if there is nothing to be seen of it.
    pub fn moving(&mut self, now: Instant, look: Look, key: bool, room: Room, make: &mut impl Make) -> Result<Option<Vec<u8>>> {
        let (able, all, wide) = (self.able, self.there.len(), self.able.tiles.0);
        self.detail = look.detail;
        if self.detail.len() != all {
            // As a picture of text, more or less.
            let whole = f64::from(able.size.0 * able.size.1) / 21.0 / USUAL;
            self.detail = vec![(whole / all as f64) as u32; all];
        }
        let changed = if key { vec![true; all] } else { look.changed };
        let new = if key { vec![Patch { cols: 0..wide, rows: 0..able.tiles.1 }] } else { around(&changed, wide) };
        let count = tiles(&new);
        if count == 0 {
            return Ok(None);
        }
        if key {
            self.last = None;
        }
        if !able.again {
            self.moves_now(now);
            let qp = self.guess(room);
            let data = make(qp, Part::All)?;
            self.moved(&changed, Last { qp, bytes: data.len(), tiles: all, sharp: 0, skip: 0 });
            return Ok(Some(data));
        }
        let only = part(&new, all);
        let is_new = |t: &usize| changed[*t];
        let whole = self.takes((0..all).filter(is_new), SHARP);
        // Coarse as it was, and more or less of the same.
        let mut last = self.last.filter(|l| l.qp > SHARP && count * 2 <= l.tiles * 3);
        let mut data = vec![];
        let mut qp = SHARP;
        let sharp = match &mut last {
            Some(l) if l.skip > 0 => {
                l.skip -= 1;
                l.sharp
            }
            _ => {
                // It gets there at once if there is more than enough room.
                if whole * (size(FINE) - size(SHARP)).exp2() < room.of(EACH / 2) as f64 {
                    qp = FINE;
                }
                // Most often it is only a small part that changes, or it only moves.
                data = make(qp, only)?;
                if qp < SHARP && data.len() > room.of(EACH) {
                    qp = SHARP;
                    data = make(qp, only)?;
                }
                data.len()
            }
        };
        if !key && !data.is_empty() && data.len() <= self.nothing + 8 {
            return Ok(None);
        }
        let m = Motion {
            again: self.moves_now(now).is_some(),
            kept: !key && (sharp as f64) < whole * 0.4,
            apart: self.large.is_none_or(|t| now.duration_since(t) > APART),
            others: self.next(SHARP, 0.0, &changed).is_some(),
        };
        self.waited += 1;
        if data.is_empty() || data.len() > room.of(self.patience(qp, m)) * 9 / 8 {
            let fits = |g: &Self, qp: i32, bytes: usize| {
                let size_of = |to: i32| bytes as f64 * (size(to) - size(qp)).exp2();
                (qp + 2..COARSEST).find(|to| size_of(*to) <= room.of(g.patience(*to, m)) as f64).unwrap_or(COARSEST)
            };
            let fit = fits(self, SHARP, sharp);
            let skip = match last {
                Some(l) if data.is_empty() => l.skip,
                _ if sharp > room.of(LARGE) * 2 => SOME,
                _ => 0,
            };
            let last = last.filter(|l| fit > l.qp - WORTH);
            qp = last.map_or(fit, |l| l.qp);
            // It takes little if it stays like that. The rest of the room is for some of it that
            // gets as good as it can.
            let mut bytes = last.map_or(0, |l| l.bytes);
            // One that is new all the time does not get sharp, however often it takes longer.
            let but = if self.turns >= SOME { &*changed } else { &[] };
            let turn = self.waited >= TURN && self.next(SHARP, 0.0, but).is_some();
            let (space, but) = if m.others { (LARGE, &*changed) } else if turn { (LARGE, but) } else { (EACH, &[][..]) };
            let more = match last {
                Some(_) if able.mixes => self.with_more(&new, but, qp, bytes, room.of(space).saturating_sub(bytes), make)?,
                _ => None,
            };
            self.turns += u32::from(turn);
            let better = match more {
                Some((with, tiles)) => {
                    data = with;
                    bytes = bytes.min(data.len());
                    Some(tiles)
                }
                None => {
                    data = make(qp, only)?;
                    // Its size is not known that well before.
                    if qp < COARSEST && data.len() > room.of(self.patience(qp, m)) * 5 / 4 {
                        qp = fits(self, qp, data.len());
                        data = make(qp, only)?;
                    }
                    bytes = data.len();
                    None
                }
            };
            self.moved(&changed, Last { qp, bytes, tiles: count, sharp, skip });
            if let Some(tiles) = better {
                self.better(tiles, SHARP);
            }
        } else {
            self.moved(&changed, Last { qp, bytes: data.len(), tiles: count, sharp, skip: 0 });
            self.turns = 0;
            // While it moves all the time, something else may use what is left of the room.
            let space = room.of(EACH / 2).saturating_sub(data.len());
            if !key && self.every.is_some_and(|e| e < FAST) && self.next(SHARP, space as f64, &[]).is_some() {
                data = match self.with_more(&new, &[], qp, data.len(), space, make)? {
                    Some((with, tiles)) => {
                        self.better(tiles, SHARP);
                        with
                    }
                    None => make(qp, only)?,
                };
            }
        }
        if data.len() > room.of(EACH * 5 / 4) {
            (self.quick, self.large) = (0, Some(now));
        } else {
            self.quick += 1;
        }
        Ok(Some(data))
    }

    /// That picture, and as many of the tiles that can get sharper as there is space for, except
    /// those of `but`.
    fn with_more(
        &mut self,
        new: &[Patch],
        but: &[bool],
        qp: i32,
        bytes: usize,
        space: usize,
        make: &mut impl Make,
    ) -> Result<Option<(Vec<u8>, Range<usize>)>> {
        let mut want = space as f64;
        for _ in 0..2 {
            let Some(tiles) = self.next(SHARP, want, but).filter(|_| space > 0) else { break };
            let more = patches(tiles.clone(), self.able.tiles.0);
            let both = [new, &*more].concat();
            let data = make(qp, if qp > SHARP { Part::Finer(&both, &more, SHARP) } else { Part::Only(&both) })?;
            let took = data.len().saturating_sub(bytes);
            if took <= space * 5 / 4 {
                return Ok(Some((data, tiles)));
            }
            want *= space as f64 / took as f64 * 0.8;
        }
        Ok(None)
    }

    /// What has changed is that coarse from now on.
    fn moved(&mut self, changed: &[bool], last: Last) {
        self.there.iter_mut().zip(changed).filter(|(_, c)| **c).for_each(|(t, _)| *t = last.qp);
        self.last = Some(last);
    }

    /// Nothing has moved until now. What to do about it.
    pub fn rest(&self, now: Instant) -> Rest {
        let since = self.moved.map_or(STAYS, |t| now.duration_since(t));
        let wait = |until: Duration| (since < until).then(|| Rest::Wait(until - since));
        match (self.worst(), self.every) {
            (..=FINE, _) => Rest::Done,
            (..=SHARP, _) => wait(STAYS).unwrap_or(Rest::Better(FINE, FINER)),
            _ if since >= QUIET => Rest::Better(SHARP, STILL),
            // It may just be the time between two pictures.
            (_, Some(e)) if e < FAST => wait(FAST).unwrap_or(Rest::Better(SHARP, EACH / 2)),
            // Until it is time for the next one.
            (_, Some(e)) => Rest::Better(SHARP, e.saturating_sub(since).clamp(EACH / 2, STILL)),
            (_, None) => Rest::Better(SHARP, EACH),
        }
    }

    /// The next tiles get that fine, as many as fit. `None` if there are none.
    pub fn still(&mut self, to: i32, bytes: usize, make: &mut impl Make) -> Result<Option<Vec<u8>>> {
        let all = self.there.len();
        (self.last, self.turns) = (None, 0);
        // One that can only do all of it goes there step by step.
        let to = if self.able.again { to } else { to.max(self.worst() - 9) };
        loop {
            let mut want = bytes as f64;
            let mut tries = 0;
            let (data, tiles) = loop {
                let Some(tiles) = self.next(to, want, &[]) else { return Ok(None) };
                let expected: f64 = tiles.clone().map(|t| self.takes_more(t, to)).sum();
                let data = make(to, part(&patches(tiles.clone(), self.able.tiles.0), all))?;
                tries += 1;
                if !self.able.again || tries == 3 {
                    break (data, tiles);
                }
                self.learn_from(tiles.clone(), to, data.len());
                let left = self.there[tiles.end..].iter().any(|t| *t > to);
                if data.len() > bytes * 5 / 4 && tiles.len() > 1 {
                    // Fewer than these, whatever is known by now.
                    want = want.min(expected) * (bytes as f64 / data.len() as f64) * 0.9;
                } else if data.len() * 2 < bytes && left {
                    want = want.max(expected) * (bytes as f64 / data.len() as f64).min(8.0) * 0.8;
                } else {
                    break (data, tiles);
                }
            };
            self.better(tiles, to);
            if self.able.again && data.len() <= self.nothing + 8 {
                continue;
            }
            return Ok(Some(data));
        }
    }

    /// Tiles that follow each other and can get that fine, beginning with the next one of them:
    /// as many as that many bytes are enough for, more or less, and without those of `but`.
    fn next(&self, to: i32, bytes: f64, but: &[bool]) -> Option<Range<usize>> {
        let all = self.there.len();
        let is_out = |t: usize| but.get(t).is_some_and(|b| *b);
        let from = (self.at..all).chain(0..self.at).find(|t| self.there[*t] > to && !is_out(*t))?;
        let (mut left, mut end) = (bytes, from + 1);
        for t in from..all {
            if is_out(t) {
                break;
            }
            if self.there[t] > to {
                left -= self.takes_more(t, to);
                if left < 0.0 && t > from {
                    break;
                }
                end = t + 1;
            }
        }
        Some(from..end)
    }

    fn better(&mut self, tiles: Range<usize>, to: i32) {
        self.at = tiles.end % self.there.len();
        self.waited = 0;
        self.there[tiles].iter_mut().for_each(|t| *t = to.min(*t));
    }

    /// How coarse it should be if there is only one try.
    fn guess(&self, room: Room) -> i32 {
        let (qp, bytes) = match &self.last {
            Some(l) => (l.qp, l.bytes as f64),
            None => (SHARP, self.takes(0..self.there.len(), SHARP)),
        };
        // Somewhat better if the last one was smaller than it had to be.
        let from = if self.last.is_some() { (qp - WORTH).max(SHARP) } else { SHARP };
        let time = |to: i32| if to <= READ { EACH } else { LARGE };
        let fits = |to: &i32| bytes * (size(*to) - size(qp)).exp2() <= room.of(time(*to)) as f64;
        (from..COARSEST).find(fits).unwrap_or(COARSEST)
    }
}

/// How many they are.
fn tiles(patches: &[Patch]) -> usize {
    patches.iter().map(|p| p.cols.len() * p.rows.len()).sum()
}

fn part(patches: &[Patch], all: usize) -> Part<'_> {
    if tiles(patches) == all { Part::All } else { Part::Only(patches) }
}

/// A few patches with all of these tiles, and not many others.
fn around(tiles: &[bool], wide: usize) -> Vec<Patch> {
    let size = |p: &Patch| p.cols.len() * p.rows.len();
    let both = |a: &Patch, b: &Patch| Patch {
        cols: a.cols.start.min(b.cols.start)..a.cols.end.max(b.cols.end),
        rows: a.rows.start.min(b.rows.start)..a.rows.end.max(b.rows.end),
    };
    // What is around two that follow each other, and how much more that is.
    let waste = |a: &Patch, b: &Patch| size(&both(a, b)) - size(a) - size(b);
    let mut all: Vec<Patch> = vec![];
    for (y, row) in tiles.chunks_exact(wide).enumerate() {
        let Some(from) = row.iter().position(|t| *t) else { continue };
        let to = row.iter().rposition(|t| *t).unwrap() + 1;
        all.push(Patch { cols: from..to, rows: y..y + 1 });
    }
    while let Some((i, w)) = all.windows(2).map(|p| waste(&p[0], &p[1])).enumerate().min_by_key(|w| w.1) {
        // Each takes a moment too.
        if w > 4 && all.len() <= 6 {
            break;
        }
        all[i] = both(&all[i], &all[i + 1]);
        all.remove(i + 1);
    }
    all
}

/// Tiles that follow each other, line by line, as parts of a picture that is so wide.
pub fn patches(tiles: Range<usize>, wide: usize) -> Vec<Patch> {
    let mut all = vec![];
    let mut from = tiles.start;
    while from < tiles.end {
        let (row, col) = (from / wide, from % wide);
        let to = if col > 0 || tiles.end - from < wide { tiles.end.min((row + 1) * wide) } else { tiles.end / wide * wide };
        all.push(Patch { cols: col..(to - 1) % wide + 1, rows: row..(to - 1) / wide + 1 });
        from = to;
    }
    all
}

fn size(qp: i32) -> f64 {
    let qp = f64::from(qp);
    let at = SIZES.windows(2).find(|w| qp <= w[1].0).unwrap_or(&SIZES[SIZES.len() - 2..]);
    let ((q, s), (r, t)) = (at[0], at[1]);
    s + (qp - q) * (t - s) / (r - q)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: usize = 30;
    const HIGH: usize = 17;
    const TILES: usize = WIDE * HIGH;

    /// A screen as the other side sees it: what each tile shows there, and how coarse. Costs
    /// what a chip was seen to need.
    struct Screen {
        /// What each tile takes at 28.
        cost: Vec<f64>,
        shown: Vec<u32>,
        there: Vec<(u32, i32)>,
        next: Vec<(u32, i32)>,
        changed: Vec<bool>,
        slides: Vec<Option<f64>>,
        made: u32,
        now: Instant,
    }

    impl Screen {
        fn new() -> Self {
            let there = vec![(9999, COARSEST); TILES];
            Self { cost: vec![170.0; TILES], shown: vec![0; TILES], there, next: vec![], changed: vec![false; TILES], slides: vec![None; TILES], made: 0, now: Instant::now() }
        }

        fn change(&mut self, tiles: impl IntoIterator<Item = usize>) {
            tiles.into_iter().for_each(|t| (self.shown[t], self.changed[t]) = (self.shown[t] + 1, true));
        }

        /// What is on them only moves, but so much of it has to be made anew.
        fn slide(&mut self, tiles: Range<usize>, new: f64) {
            self.slides[tiles.clone()].fill(Some(new));
            self.change(tiles);
        }

        fn make(&mut self, qp: i32, part: Part) -> Vec<u8> {
            self.made += 1;
            let mut bytes = 20.0;
            self.next.clone_from(&self.there);
            for t in 0..TILES {
                let is_in = |p: &Patch| p.cols.contains(&(t % WIDE)) && p.rows.contains(&(t / WIDE));
                if matches!(part, Part::Only(o) | Part::Finer(o, ..) if !o.iter().any(is_in)) {
                    continue;
                }
                let qp = if matches!(part, Part::Finer(_, f, _) if f.iter().any(is_in)) { SHARP } else { qp };
                let (shown, was) = self.there[t];
                let changed = shown != self.shown[t];
                self.next[t] = (self.shown[t], if changed { qp } else { was.min(qp) });
                // What it takes to get from there to here.
                let from = if changed { 0.0 } else { size(was).exp2() };
                if let Some(new) = self.slides[t].filter(|_| changed && was <= qp) {
                    bytes += self.cost[t] * size(qp).exp2() * new;
                } else if changed || qp + 2 < was {
                    bytes += self.cost[t] * (size(qp).exp2() - from * 0.3);
                }
            }
            vec![0; bytes as usize]
        }

        fn look(&mut self) -> Look {
            let detail = self.cost.iter().map(|c| (c * size(SHARP).exp2() / USUAL) as u32).collect();
            Look { changed: std::mem::replace(&mut self.changed, vec![false; TILES]), detail }
        }

        fn sent(&mut self) {
            self.there.clone_from(&self.next);
            self.slides.fill(None);
        }

        fn worst(&self) -> i32 {
            self.there.iter().map(|t| t.1).max().unwrap()
        }

        fn is_right(&self) -> bool {
            self.there.iter().zip(&self.shown).all(|(t, s)| t.0 == *s)
        }
    }

    fn room(mbit: f64) -> Room {
        Room { rate: mbit * 125e3, most: usize::MAX, each: 0.0, byte: 0.0 }
    }

    fn begin(mbit: f64) -> (Screen, Grain, usize) {
        let (mut s, mut g) = (Screen::new(), Grain::new(Able { tiles: (WIDE, HIGH), mixes: true, again: true, size: (1920, 1080) }));
        let (now, look) = (s.now, s.look());
        let first = g.moving(now, look, true, room(mbit), &mut |qp: i32, p: Part| Ok(s.make(qp, p))).unwrap().unwrap().len();
        s.sent();
        g.learn(&mut |qp: i32, p: Part| Ok(s.make(qp, p))).unwrap();
        (s, g, first)
    }

    /// The next one, so much later.
    fn moving(s: &mut Screen, g: &mut Grain, mbit: f64, later: u64) -> Option<usize> {
        s.now += ms(later);
        let (now, look) = (s.now, s.look());
        let r = g.moving(now, look, false, room(mbit), &mut |qp: i32, p: Part| Ok(s.make(qp, p))).unwrap().map(|d| d.len());
        if r.is_some() {
            s.sent();
        }
        r
    }

    /// Whatever there is to do as long as nothing moves. How much it was, or how long to wait.
    fn rest(s: &mut Screen, g: &mut Grain, mbit: f64) -> Option<Result<usize, Duration>> {
        match g.rest(s.now) {
            Rest::Done => None,
            Rest::Wait(t) => Some(Err(t)),
            Rest::Better(to, time) => {
                let d = g.still(to, room(mbit).of(time), &mut |qp: i32, p: Part| Ok(s.make(qp, p))).unwrap();
                if d.is_some() {
                    s.sent();
                }
                Some(Ok(d.map_or(0, |d| d.len())))
            }
        }
    }

    /// Until nothing is left. The sizes of what it took.
    fn sharpen(s: &mut Screen, g: &mut Grain, mbit: f64) -> Vec<usize> {
        let mut all = vec![];
        while let Some(d) = rest(s, g, mbit) {
            match d {
                Ok(bytes) => {
                    s.now += Duration::from_secs_f64(bytes as f64 / room(mbit).rate);
                    all.push(bytes);
                }
                Err(t) => s.now += t,
            }
            assert!(all.len() < 300);
        }
        assert!(s.worst() == FINE && s.is_right(), "{} {} {:?}", s.worst(), s.is_right(), s.there);
        all
    }

    #[test]
    fn sizes_and_how_coarse_belong_together() {
        assert_eq!((size(28), size(51)), (0.0, -3.4));
        assert!((10..51).all(|qp| size(qp) > size(qp + 1)));
    }

    #[test]
    fn tiles_in_a_row_become_few_patches() {
        let p = |cols: Range<usize>, rows: Range<usize>| Patch { cols, rows };
        assert_eq!(patches(0..TILES, WIDE), [p(0..30, 0..17)]);
        assert_eq!(patches(3..9, WIDE), [p(3..9, 0..1)]);
        assert_eq!(patches(25..33, WIDE), [p(25..30, 0..1), p(0..3, 1..2)]);
        assert_eq!(patches(29..121, WIDE), [p(29..30, 0..1), p(0..30, 1..4), p(0..1, 4..5)]);
        assert_eq!(patches(60..120, WIDE), [p(0..30, 2..4)]);
        for (from, to) in [(0, 1), (0, 30), (7, 100), (59, 61), (30, 95), (480, 510)] {
            let of = |p: &Patch| p.rows.clone().flat_map(|r| p.cols.clone().map(move |c| r * WIDE + c)).collect::<Vec<_>>();
            assert_eq!(patches(from..to, WIDE).iter().flat_map(of).collect::<Vec<_>>(), (from..to).collect::<Vec<_>>());
        }
    }

    #[test]
    fn what_has_changed_is_in_few_patches() {
        let p = |cols: Range<usize>, rows: Range<usize>| Patch { cols, rows };
        let of = |on: &[usize]| {
            let mut t = vec![false; TILES];
            on.iter().for_each(|i| t[*i] = true);
            around(&t, WIDE)
        };
        assert_eq!(of(&[]), []);
        assert_eq!(of(&[33]), [p(3..4, 1..2)]);
        assert_eq!(of(&(0..TILES).collect::<Vec<_>>()), [p(0..30, 0..17)]);
        // A clock at the top, and lines of text.
        assert_eq!(of(&[28, 29, 303, 304, 306, 333, 334]), [p(28..30, 0..1), p(3..7, 10..12)]);
        let every_other: Vec<_> = (0..TILES).filter(|i| i / WIDE % 2 == 0).collect();
        let all = of(&every_other);
        assert!(all.len() <= 6 && every_other.iter().all(|i| all.iter().any(|p| p.rows.contains(&(i / WIDE)) && p.cols.contains(&(i % WIDE)))));
    }

    #[test]
    fn a_new_page_is_there_soon_and_then_sharp() {
        // Milliseconds of what the link carries until something is there, and all of it is sharp.
        for (mbit, tries, first, sharp) in [(60.0, 1, 18, 18), (8.0, 1, 95, 95), (5.0, 3, 42, 190), (1.0, 2, 67, 850), (0.5, 2, 135, 1700)] {
            let (mut s, mut g, begins) = begin(mbit);
            // It cannot be coarser than this.
            let least = (85e3 * size(COARSEST).exp2()) as usize + 300;
            assert!(begins <= (room(mbit).of(LARGER) * 5 / 4).max(least), "{mbit}: {begins}");
            sharpen(&mut s, &mut g, mbit);
            // Another one.
            s.made = 0;
            s.change(0..TILES);
            let bytes = moving(&mut s, &mut g, mbit, 1000).unwrap();
            assert!(bytes <= room(mbit).of(ms(first)) && s.made <= tries, "{mbit}: {bytes}, tried {}", s.made);
            let (from, mut at) = (s.now, None);
            s.now += Duration::from_secs_f64(bytes as f64 / room(mbit).rate);
            loop {
                // As good as sharp.
                at = at.or((s.worst() <= SHARP + 2).then(|| s.now - from));
                let Some(d) = rest(&mut s, &mut g, mbit) else { break };
                match d {
                    // Nothing else has to wait for long.
                    Ok(b) => {
                        assert!(b <= room(mbit).of(STILL) * 5 / 4, "{mbit}: {b}");
                        s.now += Duration::from_secs_f64(b as f64 / room(mbit).rate);
                    }
                    Err(t) => s.now += t,
                }
            }
            assert!(at.unwrap() <= ms(sharp), "{mbit}: {at:?}");
        }
    }

    #[test]
    fn typing_does_not_wait_for_the_rest_to_get_sharp() {
        let (mut s, mut g, _) = begin(1.0);
        assert!(s.worst() > READ);
        let at = 5 * WIDE + 7;
        let mut free = s.now;
        for n in 0..15 {
            // Ten letters a second.
            let next = s.now + ms(100);
            while s.now.max(free) < next {
                s.now = s.now.max(free);
                match rest(&mut s, &mut g, 1.0) {
                    Some(Ok(b)) => free = s.now + Duration::from_secs_f64(b as f64 / room(1.0).rate),
                    Some(Err(t)) => s.now += t,
                    None => break,
                }
            }
            let waits = free.saturating_duration_since(next);
            assert!(waits < ms(if n > 1 { 25 } else { 75 }), "{n}: {waits:?}");
            s.now = next;
            s.change([at]);
            let bytes = moving(&mut s, &mut g, 1.0, 0).unwrap();
            assert!(bytes < 300 && s.there[at].1 <= SHARP, "{bytes}");
            free = free.max(next) + Duration::from_secs_f64(bytes as f64 / room(1.0).rate);
        }
        // While that goes on all else does get better.
        assert!(s.worst() <= SHARP);
        sharpen(&mut s, &mut g, 1.0);
    }

    #[test]
    fn a_video_does_not_keep_the_rest_from_getting_sharp() {
        let (mut s, mut g, _) = begin(1.0);
        // Too much to be sharp itself.
        let video = 8 * WIDE..14 * WIDE;
        s.cost[video.clone()].iter_mut().for_each(|c| *c = 60.0);
        let (mut sizes, mut time) = (vec![], 0.0);
        while s.there[..video.start].iter().chain(&s.there[video.end..]).any(|t| t.1 > SHARP) {
            s.change(video.clone());
            let bytes = moving(&mut s, &mut g, 1.0, 60).unwrap();
            time += bytes as f64 / room(1.0).rate;
            sizes.push(bytes);
            assert!(sizes.len() < 100, "{sizes:?}");
        }
        assert!(time < 2.8, "{time} s");
        assert!(sizes.iter().all(|b| *b <= room(1.0).of(LARGER)), "{sizes:?}");
        // Then it gets all of the link.
        let before = g.worst();
        for _ in 0..20 {
            s.change(video.clone());
            assert!(moving(&mut s, &mut g, 1.0, 60).unwrap() <= room(1.0).of(LARGE) * 5 / 4);
        }
        assert!(g.worst() <= before && g.worst() <= 40, "{} {before}", g.worst());
    }

    #[test]
    fn what_did_not_change_is_not_sent() {
        let (mut s, mut g, _) = begin(1.0);
        assert_eq!(moving(&mut s, &mut g, 1.0, 33), None);
        sharpen(&mut s, &mut g, 1.0);
        assert_eq!(moving(&mut s, &mut g, 1.0, 33), None);
        assert_eq!(g.rest(s.now), Rest::Done);
    }

    #[test]
    fn a_menu_makes_nothing_else_coarse() {
        let (mut s, mut g, _) = begin(1.0);
        sharpen(&mut s, &mut g, 1.0);
        s.change((0..5).flat_map(|r| (0..8).map(move |c| r * WIDE + c)));
        s.cost[..5 * WIDE].iter_mut().for_each(|c| *c = 600.0);
        moving(&mut s, &mut g, 1.0, 1000).unwrap();
        assert!(s.there[..8].iter().all(|t| t.1 > SHARP) && s.there[5 * WIDE..].iter().all(|t| t.1 == FINE));
        sharpen(&mut s, &mut g, 1.0);
    }

    #[test]
    fn what_is_scrolled_stays_sharp_on_a_very_thin_link() {
        for mbit in [0.6, 1.0, 5.0] {
            let (mut s, mut g, _) = begin(mbit);
            sharpen(&mut s, &mut g, mbit);
            let page = 2 * WIDE..14 * WIDE;
            let mut times = vec![];
            for n in 0..40 {
                // Some of it has to be made anew, most of all in the beginning.
                s.slide(page.clone(), if n == 0 { 0.2 } else { 0.05 });
                let last = times.last().map_or(1000, |t: &Duration| (t.as_millis() as u64).max(16));
                let bytes = moving(&mut s, &mut g, mbit, last).unwrap();
                times.push(Duration::from_secs_f64(bytes as f64 / room(mbit).rate));
                assert!(g.worst() <= if mbit < 1.0 { READ } else { SHARP }, "{mbit}, {n}: {}", g.worst());
            }
            assert!(times[0] <= ONCE && times[1..].iter().all(|t| *t <= LARGE * 5 / 4), "{mbit}: {times:?}");
            sharpen(&mut s, &mut g, mbit);
        }
    }

    #[test]
    fn it_gets_better_while_it_moves() {
        let (mut s, mut g, _) = begin(2.0);
        let mut seen = vec![];
        for _ in 0..12 {
            // All of it is new each time, but there is less and less on it.
            s.change(0..TILES);
            s.cost.iter_mut().for_each(|c| *c = (*c * 0.6).max(3.0));
            moving(&mut s, &mut g, 2.0, 33).unwrap();
            seen.push(g.worst());
        }
        assert!(seen[0] > READ && seen[11] <= 28, "{seen:?}");
    }

    #[test]
    fn an_encoder_that_can_do_neither_is_careful() {
        let mut g = Grain::new(Able { tiles: (1, 1), mixes: false, again: false, size: (1920, 1080) });
        let now = Instant::now();
        let look = || Look { changed: vec![true], detail: vec![] };
        let mut qps = vec![];
        let mut make = |qp: i32, p: Part| { assert_eq!(p, Part::All); qps.push(qp); Ok(vec![0; (85e3 * size(qp).exp2()) as usize]) };
        g.moving(now, look(), true, room(2.0), &mut make).unwrap();
        while let Rest::Better(to, time) = g.rest(now + STAYS) {
            g.still(to, room(2.0).of(time), &mut make).unwrap().unwrap();
        }
        assert!(qps[0] > READ && qps.windows(2).all(|w| w[1] < w[0]) && qps.ends_with(&[SHARP, FINE]), "{qps:?}");
        g.moving(now, look(), false, room(60.0), &mut |qp: i32, _: Part| { assert_eq!(qp, SHARP); Ok(vec![0; 9000]) }).unwrap();
    }
}
