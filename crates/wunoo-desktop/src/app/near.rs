//! Devices that no network leads to are looked for by Bluetooth, for as long as they are away.

use std::collections::HashMap;

use tokio::{net::UnixStream, sync::{Mutex, watch}, task::JoinHandle};
use wunoo_core::store::InBluetooth;
use zbus::Connection;

use super::*;
use crate::system::{near, session};

/// The network gets a chance first, and whoever has gone only for a moment.
const FIRST: Duration = Duration::from_secs(3);
/// A radio that looks for somebody who is not there has little time for Wi-Fi meanwhile, as both
/// often share it. And whoever comes back with a phone looks at it, which is when it looks for this
/// computer by itself.
const MOST: Duration = Duration::from_secs(120);

/// One that is away.
#[derive(Clone, PartialEq)]
pub(super) struct Away {
    id: String,
    name: String,
    phone: bool,
}

/// As long as `away` can change.
pub(super) async fn look_for(node: Arc<Node>, mut away: watch::Receiver<Vec<Away>>) {
    let bus = loop {
        match session::system().await {
            Ok(b) => break b,
            Err(e) => tracing::debug!("no Bluetooth: {e}"),
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    };
    let (n, b) = (node.clone(), bus.clone());
    let door = tokio::spawn(async move {
        let came = move |s| drop(tokio::spawn(through(n.clone(), s, None)));
        if let Err(e) = near::open(&b, came).await {
            tracing::debug!("no other device can come by Bluetooth: {e:#}");
        }
    });
    let mut tasks: HashMap<String, JoinHandle<()>> = HashMap::new();
    // One at a time, or they would all take longer.
    let turn = Arc::new(Mutex::new(()));
    loop {
        let now = away.borrow_and_update().clone();
        tasks.retain(|id, task| {
            let stays = now.iter().any(|a| a.id == *id);
            if !stays {
                task.abort();
            }
            stays
        });
        for a in now {
            let one = || tokio::spawn(look_for_one(node.clone(), bus.clone(), turn.clone(), a.clone()));
            tasks.entry(a.id.clone()).or_insert_with(one);
        }
        if away.changed().await.is_err() {
            door.abort();
            return;
        }
    }
}

async fn look_for_one(node: Arc<Node>, bus: Connection, turn: Arc<Mutex<()>>, who: Away) {
    let mut wait = FIRST;
    loop {
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(MOST);
        let told = node.called_in_bluetooth(&who.id);
        let others: Vec<_> = node.peers().iter().filter(|p| p.id != who.id).filter_map(|p| node.called_in_bluetooth(&p.id)).collect();
        let known = near::known(&bus).await.unwrap_or_default();
        let maybe = near::pick(&known, &who.name, told.as_ref(), &others, who.phone);
        if maybe.is_empty() {
            // The two are not paired by Bluetooth, but may be soon.
            wait = MOST;
        }
        for to in maybe {
            let found = {
                let _turn = turn.lock().await;
                near::dial(to).await
            };
            match found {
                Ok(s) => {
                    // Once it is there, nobody has to look for it. What it came by goes on all the
                    // same. And if it is another one, that ends at once.
                    let by = tokio::spawn(through(node.clone(), s, Some(who.id.clone())));
                    let _ = by.await;
                }
                Err(e) => {
                    tracing::debug!("{} is not near: {e:#}", who.name);
                    if near::not_open(&e) {
                        wait = MOST;
                    }
                }
            }
        }
    }
}

async fn through(node: Arc<Node>, by: UnixStream, to: Option<String>) {
    let (since, out) = (Instant::now(), to.is_some());
    let end = node.through(by, to).await.map_or_else(|e| format!("{e:#}"), |()| "as it should".into());
    tracing::debug!(out, "a link by Bluetooth ended after {:?}: {end}", since.elapsed());
}

impl App {
    /// So that it finds this computer without a network, too.
    pub(super) fn say_how_bluetooth_knows_me(&self, peer: String) {
        let node = self.node.clone();
        tokio::spawn(async move {
            let me = async { near::me(&session::system().await?).await };
            if let Ok(InBluetooth { name, address }) = me.await {
                node.send(peer, Msg::InBluetooth { name, address });
            }
        });
    }

    pub(super) fn look_for_lost(&self) {
        let away: Vec<_> = self
            .paired()
            .filter(|p| !is_online(p))
            .map(|p| Away { id: p.id.clone(), name: p.name.clone(), phone: p.kind == DeviceKind::Phone })
            .collect();
        self.away.send_if_modified(|now| *now != away && { *now = away; true });
    }
}
