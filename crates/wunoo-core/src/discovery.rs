//! Finding devices on the local network with mDNS / DNS-SD.
//!
//! Discovery is a hint, never a requirement: paired devices are also dialled at
//! their last known addresses, because many routers drop multicast.

use std::net::SocketAddr;

use anyhow::Result;
use mdns_sd::{IfKind, IfPredicate, ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::{identity::{DeviceId, validate_id}, net::is_virtual_interface, proto::DeviceKind};

const SERVICE: &str = "_wunoo._udp.local.";

#[derive(Debug, Clone)]
pub struct Found {
    pub id: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    pub addrs: Vec<SocketAddr>,
}

pub struct Discovery {
    daemon: ServiceDaemon,
    fullname: String,
    eager: bool,
}

/// So often it looks whether this device has other addresses, in seconds: while somebody is missing, and while nobody is.
/// The systems tell of most changes themselves, and each look wakes the processor several times.
const LOOKS: (u32, u32) = (5, 60);

fn kind_str(k: DeviceKind) -> &'static str {
    match k {
        DeviceKind::Phone => "phone",
        DeviceKind::Tablet => "tablet",
        DeviceKind::Laptop => "laptop",
        DeviceKind::Desktop => "desktop",
    }
}

pub(crate) fn parse_kind(s: &str) -> DeviceKind {
    match s {
        "phone" => DeviceKind::Phone,
        "tablet" => DeviceKind::Tablet,
        "laptop" => DeviceKind::Laptop,
        _ => DeviceKind::Desktop,
    }
}

impl Discovery {
    pub fn start(
        id: &str,
        name: &str,
        kind: DeviceKind,
        port: u16,
        on_found: impl Fn(Found) + Send + 'static,
        on_lost: impl Fn(String) + Send + 'static,
    ) -> Result<Self> {
        let daemon = ServiceDaemon::new()?;
        daemon.disable_interface(IfKind::Predicate(IfPredicate::new(|i| {
            // What goes to this device itself only comes back, and wakes it.
            i.is_loopback() || is_virtual_interface(&i.name)
        })))?;
        let label = &id[..20];
        let host = format!("wunoo-{label}.local.");
        let k = kind_str(kind);
        let props = [("id", id), ("n", name), ("k", k), ("v", "1")];
        let info = ServiceInfo::new(SERVICE, label, &host, "", port, &props[..])?.enable_addr_auto();
        let fullname = info.get_fullname().to_string();
        daemon.register(info)?;

        let events = daemon.browse(SERVICE)?;
        let me = id.to_string();
        std::thread::Builder::new().name("wunoo-discovery".into()).spawn(move || {
            while let Ok(e) = events.recv() {
                match e {
                    ServiceEvent::ServiceResolved(s) => {
                        let Some(id) = s.get_property_val_str("id") else { continue };
                        if id == me || validate_id(id).is_err() {
                            continue;
                        }
                        let mut addrs: Vec<SocketAddr> = s
                            .get_addresses()
                            .iter()
                            .map(|a| a.to_ip_addr())
                            // Link-local IPv6 needs a scope that does not survive here.
                            .filter(|a| !matches!(a, std::net::IpAddr::V6(v) if (v.segments()[0] & 0xffc0) == 0xfe80))
                            .map(|a| (a, s.get_port()).into())
                            .collect();
                        addrs.sort_by_key(|a| a.is_ipv6());
                        on_found(Found {
                            id: id.to_string(),
                            name: s.get_property_val_str("n").unwrap_or("Unnamed device").to_string(),
                            kind: parse_kind(s.get_property_val_str("k").unwrap_or_default()),
                            addrs,
                        });
                    }
                    ServiceEvent::ServiceRemoved(_, full) => {
                        on_lost(full.split('.').next().unwrap_or_default().to_string())
                    }
                    _ => {}
                }
            }
        })?;
        daemon.set_ip_check_interval(LOOKS.0)?;
        Ok(Self { daemon, fullname, eager: true })
    }

    pub fn pace(&mut self, eager: bool) {
        if eager != self.eager && self.daemon.set_ip_check_interval(if eager { LOOKS.0 } else { LOOKS.1 }).is_ok() {
            tracing::debug!("looks around {}", if eager { "often" } else { "at times" });
            self.eager = eager;
        }
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        // Say goodbye so others drop us immediately instead of after the TTL.
        if let Ok(r) = self.daemon.unregister(&self.fullname) {
            let _ = r.recv_timeout(std::time::Duration::from_millis(300));
        }
        let _ = self.daemon.shutdown();
    }
}
