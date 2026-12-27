//! Free functions for the mobile apps. The rest of the API is exported where it is
//! defined.

use std::path::Path;

use crate::{
    folders::{self, Look},
    handoff,
    node::{FileSource, WunooError},
    proto::{Handoff, Player},
};

/// What is at `path` in the folder `root` that other devices may see, or what is called
/// `find` below it.
#[uniffi::export]
fn look_in_folder(root: String, path: String, find: String) -> Result<Look, WunooError> {
    Ok(folders::look(Path::new(&root), &path, &find)?)
}

/// Where that file is, for a preview of it.
#[uniffi::export]
fn file_in_folder(root: String, path: String) -> Result<String, WunooError> {
    Ok(folders::file(Path::new(&root), &path)?.display().to_string())
}

#[uniffi::export]
fn has_preview(name: String) -> bool {
    folders::has_preview(&name)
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

/// The colour a cover lends to its card, as 0xRRGGBB. Three bytes for each pixel.
#[uniffi::export]
fn tint_of_cover(rgb: Vec<u8>) -> Option<u32> {
    crate::tint::of_cover(&rgb)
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

/// Where files that were copied on another device are there.
#[uniffi::export]
fn copied_place(id: String) -> String {
    crate::copied_place(&id)
}

/// Sends log messages to logcat.
#[uniffi::export]
fn enable_logging(debug: bool) {
    #[cfg(target_os = "android")]
    {
        use tracing_subscriber::{EnvFilter, prelude::*};
        // How fast screens get there is only known from real devices. Numbers, twice a second, and
        // those of each picture to find out why.
        let level = if debug { "wunoo_core=debug" } else { "wunoo_core=info,wunoo_core::screen::pace=debug" };
        if let Ok(layer) = tracing_android::layer("wunoo") {
            let _ = tracing_subscriber::registry().with(EnvFilter::new(level)).with(layer).try_init();
        }
    }
    let _ = debug;
}
