//! Free functions for the mobile apps. The rest of the API is exported where it is
//! defined.

use std::path::Path;

use crate::{
    folders, handoff,
    node::{FileSource, WunooError},
    proto::{Entry, Handoff, Player},
};

/// Longer folders are cut off there.
#[uniffi::export]
fn longest_folder() -> u32 {
    folders::MAX_ENTRIES as u32
}

/// What is at `path` in the folder `root` that other devices may see.
#[uniffi::export]
fn list_folder(root: String, path: String) -> Result<Vec<Entry>, WunooError> {
    Ok(folders::list(Path::new(&root), &path)?)
}

#[uniffi::export]
fn pick_from_folder(root: String, path: String) -> Result<Vec<FileSource>, WunooError> {
    Ok(folders::pick(Path::new(&root), &path)?)
}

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
