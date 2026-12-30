//! Two ways to make devices trust each other.
//!
//! **Link** (normally a QR code). The link carries the shower's id, its addresses
//! and a one-time secret. The scanner refuses to talk to any other key, then sends
//! the secret, which proves it saw the screen. One scan, nothing to compare.
//!
//! **Code**. For devices without a camera. Both show six digits derived from both
//! keys and two random nonces. The initiator commits to its nonce before seeing the
//! other, so a man in the middle gets one blind guess in a million rather than being
//! able to search for keys whose codes collide.

use std::{net::SocketAddr, time::{Duration, Instant}};

use anyhow::{Context, Result, bail};
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::identity::{DeviceId, validate_id};

const LINK_LIFETIME: Duration = Duration::from_secs(10 * 60);
const MAX_WRONG_SECRETS: u32 = 5;

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    rand::rng().fill_bytes(&mut b);
    b
}

#[derive(Debug, Clone, PartialEq)]
pub struct PairLink {
    pub id: DeviceId,
    pub name: String,
    pub secret: String,
    pub addrs: Vec<SocketAddr>,
}

impl PairLink {
    pub fn to_uri(&self) -> String {
        let mut u = url::Url::parse("wunoo://pair").unwrap();
        {
            let mut q = u.query_pairs_mut();
            q.append_pair("id", &self.id).append_pair("s", &self.secret);
            for a in &self.addrs {
                q.append_pair("a", &a.to_string());
            }
            q.append_pair("n", &self.name);
        }
        u.into()
    }

    pub fn parse(s: &str) -> Result<Self> {
        let u = url::Url::parse(s.trim()).context("not a Wunoo link")?;
        if u.scheme() != "wunoo" || u.host_str() != Some("pair") {
            bail!("not a Wunoo link");
        }
        let mut l = PairLink {
            id: String::new(),
            name: String::new(),
            secret: String::new(),
            addrs: vec![],
        };
        for (k, v) in u.query_pairs() {
            match &*k {
                "id" => l.id = v.into(),
                "s" => l.secret = v.into(),
                "n" => l.name = v.into(),
                "a" => l.addrs.extend(v.parse::<SocketAddr>().ok()),
                _ => {}
            }
        }
        validate_id(&l.id)?;
        if l.secret.is_empty() {
            bail!("this link is incomplete");
        }
        Ok(l)
    }
}

/// The secret in the link currently on screen.
pub struct OpenLink {
    pub secret: String,
    created: Instant,
    wrong: u32,
}

impl OpenLink {
    pub fn new() -> Self {
        Self {
            secret: data_encoding::BASE32_NOPAD.encode(&random_bytes::<16>()).to_lowercase(),
            created: Instant::now(),
            wrong: 0,
        }
    }

    pub fn expired(&self) -> bool {
        self.created.elapsed() > LINK_LIFETIME || self.wrong >= MAX_WRONG_SECRETS
    }

    pub fn accepts(&mut self, secret: &str) -> bool {
        if self.expired() {
            return false;
        }
        let ok: bool = self.secret.as_bytes().ct_eq(secret.as_bytes()).into();
        if !ok {
            self.wrong += 1;
        }
        ok
    }
}

impl Default for OpenLink {
    fn default() -> Self {
        Self::new()
    }
}

/// State of a code comparison with one peer.
pub struct CodePairing {
    nonce: [u8; 32],
    /// Set on the responder: what the initiator committed to.
    commit: Option<Vec<u8>>,
    pub code: Option<String>,
    pub i_accept: bool,
    pub peer_accepts: bool,
}

impl CodePairing {
    pub fn initiate() -> (Self, Vec<u8>) {
        let nonce = random_bytes();
        (Self::with(nonce, None), commitment(&nonce))
    }

    pub fn respond(commit: Vec<u8>) -> (Self, Vec<u8>) {
        let nonce = random_bytes();
        (Self::with(nonce, Some(commit)), nonce.to_vec())
    }

    fn with(nonce: [u8; 32], commit: Option<Vec<u8>>) -> Self {
        Self { nonce, commit, code: None, i_accept: false, peer_accepts: false }
    }

    /// Initiator: got the responder's nonce. Returns our nonce to reveal.
    pub fn on_nonce(&mut self, me: &str, peer: &str, theirs: &[u8]) -> Result<Vec<u8>> {
        if self.commit.is_some() || self.code.is_some() {
            bail!("unexpected pairing message");
        }
        self.code = Some(code(me, peer, &self.nonce, theirs)?);
        Ok(self.nonce.to_vec())
    }

    /// Responder: got the initiator's nonce; it must match the commitment.
    pub fn on_reveal(&mut self, me: &str, peer: &str, theirs: &[u8]) -> Result<()> {
        let commit = self.commit.as_ref().context("unexpected pairing message")?;
        if self.code.is_some() || !bool::from(commit.ct_eq(&commitment(theirs))) {
            bail!("the other device broke the pairing protocol");
        }
        self.code = Some(code(peer, me, theirs, &self.nonce)?);
        Ok(())
    }

    pub fn complete(&self) -> bool {
        self.code.is_some() && self.i_accept && self.peer_accepts
    }
}

fn commitment(nonce: &[u8]) -> Vec<u8> {
    Sha256::new().chain_update(b"wunoo/pair/commit").chain_update(nonce).finalize().to_vec()
}

fn code(initiator: &str, responder: &str, n_i: &[u8], n_r: &[u8]) -> Result<String> {
    if n_i.len() != 32 || n_r.len() != 32 {
        bail!("bad nonce");
    }
    let h = Sha256::new()
        .chain_update(b"wunoo/pair/code")
        .chain_update(initiator)
        .chain_update(responder)
        .chain_update(n_i)
        .chain_update(n_r)
        .finalize();
    let n = u64::from_be_bytes(h[..8].try_into().unwrap()) % 1_000_000;
    Ok(format!("{n:06}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_see_the_same_code() {
        let (mut a, commit) = CodePairing::initiate();
        let (mut b, nb) = CodePairing::respond(commit);
        let na = a.on_nonce("aa", "bb", &nb).unwrap();
        b.on_reveal("bb", "aa", &na).unwrap();
        assert_eq!(a.code, b.code);
        assert_eq!(a.code.unwrap().len(), 6);
    }

    #[test]
    fn changing_the_nonce_after_committing_is_caught() {
        let (_, commit) = CodePairing::initiate();
        let (mut b, _) = CodePairing::respond(commit);
        assert!(b.on_reveal("bb", "aa", &[7; 32]).is_err());
    }

    #[test]
    fn link_round_trips_and_secret_locks_after_wrong_guesses() {
        let l = PairLink {
            id: "a".repeat(52),
            name: "Ana & Rui's PC".into(),
            secret: "s3".into(),
            addrs: vec!["10.0.0.2:1".parse().unwrap(), "[2001:db8::1]:2".parse().unwrap()],
        };
        assert_eq!(PairLink::parse(&l.to_uri()).unwrap(), l);
        assert!(PairLink::parse("https://example.com").is_err());

        let mut o = OpenLink::new();
        for _ in 0..MAX_WRONG_SECRETS {
            assert!(!o.accepts("guess"));
        }
        let s = o.secret.clone();
        assert!(!o.accepts(&s));
    }
}
