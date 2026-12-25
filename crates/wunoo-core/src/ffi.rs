//! Free functions for the mobile apps. The rest of the API is exported where it is
//! defined.

use crate::{handoff, proto::{Handoff, Player}};

/// Blocking; may use the network. Call from a background thread.
#[uniffi::export]
fn handoff_from_player(player: Player) -> Option<Handoff> {
    handoff::from_player(&player)
}

/// A handoff for a link, without a player behind it.
#[uniffi::export]
fn handoff_from_link(url: String, title: String) -> Option<Handoff> {
    handoff::is_safe_to_open(&url).then(|| Handoff {
        id: handoff::new_id(),
        url: handoff::clean(&url),
        title,
        ..Default::default()
    })
}

#[uniffi::export]
fn link_at_position(item: Handoff) -> String {
    handoff::link_at_position(&item)
}

#[uniffi::export]
fn link_carries_position(url: String) -> bool {
    handoff::link_carries_position(&url)
}

#[uniffi::export]
fn is_safe_to_open(url: String) -> bool {
    handoff::is_safe_to_open(&url)
}

/// Sends log messages to logcat.
#[uniffi::export]
fn enable_logging(debug: bool) {
    #[cfg(target_os = "android")]
    {
        use tracing_subscriber::{EnvFilter, prelude::*};
        let level = if debug { "wunoo_core=debug" } else { "wunoo_core=info" };
        if let Ok(layer) = tracing_android::layer("wunoo") {
            let _ = tracing_subscriber::registry().with(EnvFilter::new(level)).with(layer).try_init();
        }
    }
    let _ = debug;
}
