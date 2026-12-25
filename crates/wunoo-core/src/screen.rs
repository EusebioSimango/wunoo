//! What is on a screen, live on another device.
//!
//! The one that shows opens a stream: a header with the id of the show, then pictures, each
//! with its length (`u32`, little-endian), width and height (`u16`) and a byte of flags. The one that looks answers with one
//! byte for each picture it is done with. So the first knows how far behind the second is, and
//! takes fewer pictures rather than letting them queue up: what one sees is never old.

use std::{
    collections::HashMap,
    sync::{Arc, atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}},
};

use anyhow::{Result, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::{
    node::{Inner, Node},
    proto::{read_frame, write_frame},
};

const MAX_PICTURE: usize = 8 << 20;
const KEY: u8 = 1;
const SEEN: u8 = 1;
const KEY_WANTED: u8 = 2;

#[derive(Serialize, Deserialize)]
struct Header {
    id: String,
}

/// H.264, Annex B.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Picture {
    pub width: u16,
    pub height: u16,
    /// It stands alone, with all it takes to begin with it.
    pub key: bool,
    pub data: Vec<u8>,
}

/// Looks at the screen of another device. Called from threads of the network.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait Viewer: Send + Sync {
    /// May take as long as it needs to show it. False if it needs a key one to go on.
    fn on_picture(&self, picture: Picture) -> bool;
    /// No more will come. Called once.
    fn on_end(&self);
}

/// Told by whoever looks at the screen of this device.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait Watched: Send + Sync {
    /// One picture has been seen, and `waiting` are still on their way.
    fn on_seen(&self, waiting: u32);
    fn on_key_wanted(&self);
    /// Nobody looks any more. Called once.
    fn on_end(&self);
}

/// The screen of this device, while another one looks at it.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct Show {
    pictures: mpsc::UnboundedSender<Picture>,
    waiting: Arc<AtomicU32>,
    stop: CancellationToken,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Show {
    /// False if nobody looks any more.
    pub fn send(&self, picture: Picture) -> bool {
        if picture.data.len() > MAX_PICTURE || self.stop.is_cancelled() {
            return !self.stop.is_cancelled();
        }
        self.waiting.fetch_add(1, Relaxed);
        self.pictures.send(picture).is_ok()
    }

    /// How many pictures have not been seen yet.
    pub fn waiting(&self) -> u32 {
        self.waiting.load(Relaxed)
    }

    pub fn stop(&self) {
        self.stop.cancel();
    }
}

impl Drop for Show {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

struct Watching {
    peer: String,
    viewer: Arc<dyn Viewer>,
    stop: CancellationToken,
    key_wanted: Notify,
    /// Its pictures come. There is only one stream for each.
    open: AtomicBool,
}

#[derive(Default)]
pub(crate) struct Screens(Mutex<HashMap<String, Arc<Watching>>>);

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Node {
    /// Gets ready for the screen of `peer`. To be called before asking for it: pictures that
    /// nobody waits for are refused.
    pub fn watch_screen(&self, peer: String, id: String, viewer: Arc<dyn Viewer>) {
        let w = Watching { peer, viewer, stop: CancellationToken::new(), key_wanted: Notify::new(), open: AtomicBool::new(false) };
        self.inner().screens.0.lock().insert(id, Arc::new(w));
    }

    /// Asks for a picture to begin with, when the last ones were not looked at.
    pub fn refresh_screen(&self, id: String) {
        if let Some(w) = self.inner().screens.0.lock().get(&id) {
            w.key_wanted.notify_one();
        }
    }

    pub fn stop_watching(&self, id: String) {
        self.inner().end_watching(&id);
    }

    /// Lets `peer` see pictures of this screen. The user must have agreed. `None` if it is not
    /// connected.
    pub fn show_screen(&self, peer: String, id: String, watched: Arc<dyn Watched>) -> Option<Arc<Show>> {
        let conn = self.inner().connection(&peer)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let (waiting, stop) = (Arc::new(AtomicU32::new(0)), CancellationToken::new());
        let show = Show { pictures: tx, waiting: waiting.clone(), stop: stop.clone() };
        self.inner().runtime.spawn(async move {
            let r = tokio::select! {
                r = send_pictures(conn, id, rx, &waiting, &*watched) => r,
                _ = stop.cancelled() => Ok(()),
            };
            if let Err(e) = r {
                tracing::debug!("nobody looks at the screen any more: {e:#}");
            }
            stop.cancel();
            let _ = tokio::task::spawn_blocking(move || watched.on_end()).await;
        });
        Some(Arc::new(show))
    }
}

async fn send_pictures(
    conn: quinn::Connection,
    id: String,
    mut rx: mpsc::UnboundedReceiver<Picture>,
    waiting: &AtomicU32,
    watched: &dyn Watched,
) -> Result<()> {
    let (mut send, mut recv) = conn.open_bi().await?;
    // Before files, after messages.
    let _ = send.set_priority(1);
    write_frame(&mut send, &Header { id }).await?;
    let pictures = async {
        while let Some(p) = rx.recv().await {
            let mut head = [0; 9];
            head[..4].copy_from_slice(&(p.data.len() as u32).to_le_bytes());
            head[4..6].copy_from_slice(&p.width.to_le_bytes());
            head[6..8].copy_from_slice(&p.height.to_le_bytes());
            head[8] = if p.key { KEY } else { 0 };
            send.write_all(&head).await?;
            send.write_chunk(p.data.into()).await?;
        }
        anyhow::Ok(())
    };
    let answers = async {
        let mut b = [0; 1];
        loop {
            recv.read_exact(&mut b).await?;
            match b[0] {
                SEEN => {
                    let before = waiting.fetch_update(Relaxed, Relaxed, |n| Some(n.saturating_sub(1))).unwrap_or(0);
                    watched.on_seen(before.saturating_sub(1));
                }
                KEY_WANTED => watched.on_key_wanted(),
                _ => {}
            }
        }
    };
    tokio::select! { r = pictures => r, r = answers => r }
}

impl Inner {
    fn end_watching(&self, id: &str) {
        if let Some(w) = self.screens.0.lock().remove(id) {
            w.stop.cancel();
            // Otherwise the stream says so when it is done.
            if !w.open.swap(true, Relaxed) {
                self.runtime.spawn_blocking(move || w.viewer.on_end());
            }
        }
    }

    /// Whoever is gone shows nothing more, also if it never began.
    pub(crate) fn end_screens_of(&self, peer: &str) {
        let ids: Vec<_> =
            self.screens.0.lock().iter().filter(|(_, w)| w.peer == peer).map(|(id, _)| id.clone()).collect();
        for id in ids {
            self.end_watching(&id);
        }
    }

    /// Another device has opened a stream for pictures.
    pub(crate) async fn receive_screen(&self, peer: String, mut send: quinn::SendStream, mut recv: quinn::RecvStream) {
        let Ok(h) = read_frame::<Header>(&mut recv).await else { return };
        let w = self.screens.0.lock().get(&h.id).filter(|w| w.peer == peer).cloned();
        let Some(w) = w.filter(|w| !w.open.swap(true, Relaxed)) else {
            tracing::warn!("refusing a screen that nobody asked for");
            return;
        };
        let r = tokio::select! {
            r = receive_pictures(&w, &mut send, &mut recv) => r,
            _ = w.stop.cancelled() => Ok(()),
        };
        if let Err(e) = r {
            tracing::debug!("the screen has ended: {e:#}");
        }
        self.screens.0.lock().remove(&h.id);
        let _ = send.reset(0u32.into());
        let _ = recv.stop(0u32.into());
        let _ = tokio::task::spawn_blocking(move || w.viewer.on_end()).await;
    }
}

async fn receive_pictures(
    w: &Watching,
    send: &mut quinn::SendStream,
    recv: &mut quinn::RecvStream,
) -> Result<()> {
    let send = tokio::sync::Mutex::new(send);
    let wishes = async {
        loop {
            w.key_wanted.notified().await;
            send.lock().await.write_all(&[KEY_WANTED]).await?;
        }
    };
    let pictures = async {
        loop {
            let mut head = [0; 9];
            recv.read_exact(&mut head).await?;
            let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
            if len > MAX_PICTURE {
                bail!("a picture of {len} bytes");
            }
            let mut data = vec![0; len];
            recv.read_exact(&mut data).await?;
            let picture = Picture {
                width: u16::from_le_bytes([head[4], head[5]]),
                height: u16::from_le_bytes([head[6], head[7]]),
                key: head[8] & KEY != 0,
                data,
            };
            let v = w.viewer.clone();
            let good = tokio::task::spawn_blocking(move || v.on_picture(picture)).await?;
            send.lock().await.write_all(if good { &[SEEN] } else { &[SEEN, KEY_WANTED] }).await?;
        }
    };
    tokio::select! { r = pictures => r, r = wishes => r }
}
