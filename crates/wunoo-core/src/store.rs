//! Paired devices, on disk.

use std::{collections::BTreeMap, net::SocketAddr, path::PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::{
    identity::{DeviceId, write_private},
    proto::DeviceKind,
};

const MAX_ADDRS: usize = 6;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TrustedPeer {
    pub name: String,
    pub kind: DeviceKind,
    pub os: String,
    /// Where it was last reachable, most recent first.
    pub addrs: Vec<SocketAddr>,
}

impl TrustedPeer {
    /// Returns whether anything changed.
    pub fn remember(&mut self, addr: SocketAddr) -> bool {
        if self.addrs.first() == Some(&addr) {
            return false;
        }
        self.addrs.retain(|a| *a != addr);
        self.addrs.insert(0, addr);
        self.addrs.truncate(MAX_ADDRS);
        true
    }
}

pub struct Store {
    path: PathBuf,
    pub peers: BTreeMap<DeviceId, TrustedPeer>,
}

impl Store {
    pub fn load(path: PathBuf) -> Result<Self> {
        let peers = match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { path, peers })
    }

    pub fn save(&self) {
        let r = serde_json::to_vec_pretty(&self.peers)
            .map_err(Into::into)
            .and_then(|b| write_private(&self.path, &b));
        if let Err(e) = r {
            tracing::error!("could not save paired devices: {e:#}");
        }
    }
}
