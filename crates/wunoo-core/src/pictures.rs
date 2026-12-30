//! A picture goes over once. Covers, faces and the signs of programs belong to messages that are
//! sent again with every change: pausing a song would send its cover once more, and a phone that
//! comes back into reach the faces of all its messages. On a slow link the news itself would be
//! seconds late. So a message has only the name of a picture in it, which is made from what is in
//! that picture. Whoever does not know it asks for it, and tells the app the news meanwhile.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_bytes::ByteBuf;
use tokio::{
    sync::Notify,
    time::{Instant, timeout},
};

use crate::{
    flow::Calm,
    node::{Event, Inner},
    proto::{Msg, read_raw_frame, write_frame},
};

/// Begins with a zero, which no picture does.
type Name = [u8; 17];

/// Smaller ones go along.
const SMALL: usize = 256;
/// So much of them is kept, in memory only.
const ROOM: usize = 12 * 1024 * 1024;
/// On a fast link they are there before anybody sees that something was missing.
const PATIENCE: Duration = Duration::from_millis(150);
/// But when much comes at once, the app does not wait for each.
const AGAIN: Duration = Duration::from_secs(1);
/// So many are asked for at a time.
const MANY: usize = 32;
/// What was copied is no larger than this.
pub const MOST_COPIED: usize = 16 * 1024 * 1024;

/// "Send me these." Each comes as a frame of its own, an empty one if it is not known any more.
#[derive(Serialize, Deserialize)]
pub(crate) struct Ask {
    pictures: Vec<ByteBuf>,
    /// Somebody looks at an empty place meanwhile.
    #[serde(default)]
    waits: bool,
}

fn name(picture: &[u8]) -> Name {
    let mut n = [0; 17];
    n[1..].copy_from_slice(&blake3::hash(picture).as_bytes()[..16]);
    n
}

fn is_name(p: &[u8]) -> Option<Name> {
    p.try_into().ok().filter(|n: &Name| n[0] == 0)
}

/// What a message is about, if it may have pictures or takes the place of one that has. Of two
/// about the same only the later one counts.
fn about(msg: &Msg) -> Option<String> {
    Some(match msg {
        Msg::Media { .. } => "media".into(),
        Msg::Call { .. } => "call".into(),
        Msg::Photos { .. } => "photos".into(),
        Msg::ContactsResult { .. } => "contacts".into(),
        Msg::Abilities { .. } => "abilities".into(),
        Msg::NotificationPosted { n } => format!("notification {}", n.key),
        Msg::NotificationRemoved { key } => format!("notification {key}"),
        _ => return None,
    })
}

#[derive(Default)]
pub(crate) struct Pictures {
    kept: Mutex<Kept>,
    /// The one that was copied here last.
    copied: Mutex<Option<(Name, Arc<Vec<u8>>)>>,
    /// By device. While this is locked nothing new is said about these messages.
    late: Mutex<HashMap<String, Late>>,
    arrived: Notify,
}

#[derive(Default)]
struct Kept {
    all: HashMap<Name, (Arc<Vec<u8>>, u64)>,
    size: usize,
    /// Goes up with every use, to find out which ones nobody has needed for long.
    uses: u64,
}

impl Kept {
    fn get(&mut self, n: &Name) -> Option<Arc<Vec<u8>>> {
        self.uses += 1;
        let (p, used) = self.all.get_mut(n)?;
        *used = self.uses;
        Some(p.clone())
    }

    fn put(&mut self, n: Name, p: Vec<u8>) {
        if self.get(&n).is_some() {
            return;
        }
        self.size += p.len();
        self.all.insert(n, (Arc::new(p), self.uses));
        while self.size > ROOM {
            let oldest = self.all.iter().min_by_key(|(_, (_, used))| *used).map(|(n, _)| *n);
            let Some((p, _)) = oldest.and_then(|n| self.all.remove(&n)) else { break };
            self.size -= p.len();
        }
    }
}

/// Messages of one device that lack a picture.
#[derive(Default)]
struct Late {
    msgs: Vec<Waiting>,
    /// Still to be asked for.
    wanted: Vec<Name>,
    asking: bool,
    /// When the app was last kept waiting for one.
    waited: Option<Instant>,
}

struct Waiting {
    about: String,
    msg: Msg,
    /// The app knows it, without the picture.
    told: bool,
}

impl Pictures {
    /// Leaves only their names in it, for a device that knows what to do with them.
    pub(crate) fn name_them(&self, msg: &mut Msg) {
        msg.each_picture(|p| {
            if p.len() > SMALL {
                let n = name(p);
                self.kept.lock().put(n, std::mem::replace(p, n.to_vec()));
            }
        });
    }

    /// Puts in all that are known here. Returns the names of the others.
    fn put_in(&self, msg: &mut Msg) -> Vec<Name> {
        let mut missing = vec![];
        msg.each_picture(|p| {
            let Some(n) = is_name(p) else { return };
            match self.kept.lock().get(&n) {
                Some(known) => *p = known.to_vec(),
                None => missing.push(n),
            }
        });
        missing
    }

    /// Others can ask for it from now on. Returns its name.
    pub(crate) fn copy(&self, picture: Vec<u8>) -> Vec<u8> {
        let n = name(&picture);
        *self.copied.lock() = Some((n, Arc::new(picture)));
        n.to_vec()
    }

    fn known(&self, n: &Name) -> Option<Arc<Vec<u8>>> {
        let copied = self.copied.lock().as_ref().filter(|c| c.0 == *n).map(|c| c.1.clone());
        copied.or_else(|| self.kept.lock().get(n))
    }

    /// The device is gone, and so is all that it said.
    pub(crate) fn forget(&self, id: &str) {
        if let Some(l) = self.late.lock().get_mut(id) {
            l.msgs.clear();
            l.wanted.clear();
        }
    }
}

/// As the app may see it.
fn without_names(mut msg: Msg) -> Msg {
    msg.each_picture(|p| {
        if is_name(p).is_some() {
            p.clear();
        }
    });
    msg
}

impl Inner {
    /// Gives a message its pictures. If that takes too long, the app is told without them now,
    /// and once more when they are there. Returns what it has not been told yet.
    pub(crate) async fn with_pictures(self: &Arc<Self>, id: &str, mut msg: Msg) -> Option<Msg> {
        let Some(about) = about(&msg).filter(|_| self.is_active(id)) else { return Some(msg) };
        let wait = {
            let mut late = self.pictures.late.lock();
            if let Some(l) = late.get_mut(id) {
                l.msgs.retain(|w| w.about != about);
            }
            let missing = self.pictures.put_in(&mut msg);
            if missing.is_empty() {
                return Some(msg);
            }
            let l = late.entry(id.to_string()).or_default();
            let wait = l.msgs.is_empty() && l.waited.is_none_or(|at| at.elapsed() > AGAIN);
            if wait {
                l.waited = Some(Instant::now());
            }
            l.wanted.extend(missing);
            l.msgs.push(Waiting { about: about.clone(), msg, told: false });
            if !std::mem::replace(&mut l.asking, true) {
                tokio::spawn(self.clone().ask_for_pictures(id.to_string()));
            }
            wait
        };
        let waits = |w: &Waiting| w.about == about && !w.told;
        if wait {
            let _ = timeout(PATIENCE, async {
                loop {
                    let arrived = self.pictures.arrived.notified();
                    if !self.pictures.late.lock().get(id).is_some_and(|l| l.msgs.iter().any(waits)) {
                        return;
                    }
                    arrived.await;
                }
            })
            .await;
        }
        let mut late = self.pictures.late.lock();
        if let Some(w) = late.get_mut(id).and_then(|l| l.msgs.iter_mut().find(|w| waits(w))) {
            w.told = true;
            self.emit(Event::Message { peer: id.to_string(), msg: without_names(w.msg.clone()) });
        }
        None
    }

    async fn ask_for_pictures(self: Arc<Self>, id: String) {
        loop {
            let wanted: Vec<Name> = {
                let mut late = self.pictures.late.lock();
                let l = late.entry(id.clone()).or_default();
                let mut seen = HashSet::new();
                l.wanted.retain(|n| seen.insert(*n) && self.pictures.kept.lock().get(n).is_none());
                let some = l.wanted.drain(..l.wanted.len().min(MANY)).collect::<Vec<_>>();
                if some.is_empty() {
                    // Whatever is missing now is not to be had.
                    for w in l.msgs.drain(..).filter(|w| !w.told) {
                        self.emit(Event::Message { peer: id.clone(), msg: without_names(w.msg) });
                    }
                    l.asking = false;
                    drop(late);
                    self.pictures.arrived.notify_waiters();
                    return;
                }
                some
            };
            let Some(conn) = self.connection(&id) else { continue };
            if let Err(e) = self.fetch(&id, &conn, &wanted).await {
                tracing::debug!("pictures did not come: {e:#}");
                // It has moved to another connection meanwhile.
                if self.connection(&id).is_some_and(|c| c.stable_id() != conn.stable_id()) {
                    self.pictures.late.lock().entry(id.clone()).or_default().wanted.extend(wanted);
                }
            }
        }
    }

    async fn fetch(&self, id: &str, conn: &quinn::Connection, wanted: &[Name]) -> Result<()> {
        let (mut send, mut recv) = conn.open_bi().await?;
        write_frame(&mut send, &Ask { pictures: wanted.iter().map(|n| ByteBuf::from(n.to_vec())).collect(), waits: false }).await?;
        send.finish()?;
        for n in wanted {
            let p = read_raw_frame(&mut recv).await?;
            if name(&p) == *n {
                self.pictures.kept.lock().put(*n, p);
                self.picture_came(id);
            }
        }
        Ok(())
    }

    /// What was copied on another device, see [`Msg::Copied`]. `waits`: somebody pastes it now.
    pub(crate) async fn fetch_copied(&self, id: &str, copied: &[u8], waits: bool) -> Result<Vec<u8>> {
        let n = is_name(copied).context("that is no name of a picture")?;
        let conn = self.connection(id).context("that device is out of reach")?;
        let (mut send, mut recv) = conn.open_bi().await?;
        write_frame(&mut send, &Ask { pictures: vec![ByteBuf::from(n.to_vec())], waits }).await?;
        send.finish()?;
        let mut size = [0; 4];
        recv.read_exact(&mut size).await?;
        let size = u32::from_le_bytes(size) as usize;
        ensure!(size > 0, "something else was copied there since");
        ensure!(size <= MOST_COPIED, "it is too large");
        let mut p = vec![0; size];
        recv.read_exact(&mut p).await?;
        ensure!(name(&p) == n, "another picture came");
        Ok(p)
    }

    /// Tells the app of the messages it belongs to.
    fn picture_came(&self, id: &str) {
        let mut late = self.pictures.late.lock();
        let Some(l) = late.get_mut(id) else { return };
        l.msgs.retain_mut(|w| {
            let mut before = 0;
            w.msg.each_picture(|p| before += usize::from(is_name(p).is_some()));
            let missing = self.pictures.put_in(&mut w.msg).len();
            // As long as the app does not know it, it may just as well get all at once.
            if missing == 0 || w.told && missing < before {
                let mut msg = without_names(w.msg.clone());
                if let Msg::NotificationPosted { n } = &mut msg {
                    n.silent |= w.told;
                }
                w.told = true;
                self.emit(Event::Message { peer: id.to_string(), msg });
            }
            missing > 0
        });
        drop(late);
        self.pictures.arrived.notify_waiters();
    }

    /// Somebody got names from here, and wants to see.
    pub(crate) async fn hand_over(&self, conn: &quinn::Connection, ask: Ask, mut send: quinn::SendStream) {
        // The news goes first, and what is on a screen.
        let _ = send.set_priority(-1);
        let _calm = (!ask.waits).then(|| Calm::on(conn));
        for n in ask.pictures.iter().take(MANY) {
            let p = is_name(n).and_then(|n| self.pictures.known(&n)).unwrap_or_default();
            let size = (p.len() as u32).to_le_bytes();
            if send.write_all(&size).await.is_err() || send.write_all(&p).await.is_err() {
                let _ = send.reset(0u32.into());
                return;
            }
        }
        let _ = send.finish();
        // Until all of it is there, or nobody wants it any more. What is still to go would go
        // all the same otherwise.
        if let Ok(Some(_)) = send.stopped().await {
            let _ = send.reset(0u32.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{Notification, Player};

    fn media(art: Option<Vec<u8>>) -> Msg {
        Msg::Media { players: vec![Player { art, ..Default::default() }] }
    }

    #[test]
    fn a_name_stands_for_a_picture() {
        let all = Pictures::default();
        let (large, small) = (media(Some(vec![9; 5000])), media(Some(vec![9; 100])));
        let mut m = small.clone();
        all.name_them(&mut m);
        assert_eq!(m, small);

        let mut m = large.clone();
        all.name_them(&mut m);
        assert_eq!(m, media(Some(name(&[9; 5000]).to_vec())));
        assert_eq!(without_names(m.clone()), media(None));
        assert_eq!(Pictures::default().put_in(&mut m.clone()), [name(&[9; 5000])]);
        assert!(all.put_in(&mut m).is_empty());
        assert_eq!(m, large);

        let mut none = Msg::NotificationPosted { n: Notification::default() };
        all.name_them(&mut none);
        assert!(all.put_in(&mut none).is_empty());
    }

    #[test]
    fn those_nobody_needs_make_room() {
        let mut k = Kept::default();
        let one = |i: u32| [&i.to_le_bytes()[..], &vec![1; ROOM / 10]].concat();
        for i in 0..30 {
            k.put(name(&one(i)), one(i));
            // This one is looked at all the time.
            assert!(k.get(&name(&one(0))).is_some());
        }
        assert!(k.size <= ROOM && k.all.len() == 9, "{} in {}", k.all.len(), k.size);
        assert!(k.get(&name(&one(29))).is_some() && k.get(&name(&one(1))).is_none());
        // The same once more takes no more room.
        let size = k.size;
        k.put(name(&one(29)), one(29));
        assert_eq!(k.size, size);
    }
}
