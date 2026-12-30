//! Free functions for the mobile apps. The rest of the API is exported where it is
//! defined.

use std::{
    collections::HashMap,
    os::{
        fd::{FromRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::Path,
};

use anyhow::Context;
use socket2::Socket;

use crate::{
    folders::{self, Look},
    handoff,
    node::{FileSource, Node, WunooError},
    store::InBluetooth,
    proto::{Handoff, Player},
    words,
};

#[uniffi::export]
impl Node {
    /// What that device has said about how Bluetooth knows it.
    pub fn in_bluetooth(&self, peer: &str) -> Option<InBluetooth> {
        self.called_in_bluetooth(peer)
    }

    /// See [`Node::through`]. `fd` is one end of a pair of sockets, and belongs to this node from now
    /// on. It is closed once it has ended, or is of no more use.
    pub fn link(&self, fd: i32, to: Option<String>) -> Result<(), WunooError> {
        // SAFETY: whoever calls this gives it away.
        let by = unsafe { Socket::from_raw_fd(fd) };
        let by = (|| {
            // What waits here is late there.
            by.set_send_buffer_size(8 * 1024)?;
            by.set_nonblocking(true)?;
            std::io::Result::Ok(UnixStream::from(OwnedFd::from(by)))
        })()
        .context("a pair of sockets")?;
        let me = self.inner().clone();
        self.runtime().spawn(async move {
            let end = match tokio::net::UnixStream::from_std(by) {
                Ok(by) => me.through(by, to).await,
                Err(e) => Err(e.into()),
            };
            tracing::debug!("a link by Bluetooth ended: {end:?}");
        });
        Ok(())
    }
}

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

/// See [`crate::colours::all`].
#[uniffi::export]
fn colours(here: Option<u32>, there: Option<u32>, dark: bool) -> crate::colours::Colours {
    crate::colours::all(here, there, dark)
}

/// What a cover makes of a card, and that at its foot.
#[uniffi::export]
fn card_colours(tint: u32) -> Vec<u32> {
    let (card, low) = crate::colours::card(tint);
    vec![card, low]
}

/// See [`crate::wishes::wishes`].
#[uniffi::export]
fn wishes(typed: String, around: crate::wishes::Around) -> Vec<crate::wishes::Wish> {
    crate::wishes::wishes(&typed, &around)
}

/// See [`crate::wishes::name_in`].
#[uniffi::export]
fn name_in(typed: String) -> Option<String> {
    crate::wishes::name_in(&typed)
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

/// Says everything from now on in the language that comes nearest to `locale`, and which one that is.
#[uniffi::export]
fn speak(locale: &str) -> String {
    words::speak(locale).into()
}

/// All that there is in a language, by what it is in English.
#[uniffi::export]
fn words_of(language: &str) -> HashMap<String, String> {
    words::words(language)
}
