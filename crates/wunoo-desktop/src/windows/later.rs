//! What Wunoo cannot do on Windows yet. Each of these has the same names as its part for Linux. If
//! somebody asks for it, they are told; what works by itself elsewhere just does not happen.

#![allow(dead_code, reason = "they have all that their parts for Linux have")]

/// What other devices delete here.
pub mod bin {
    use std::path::{Path, PathBuf};

    use anyhow::{Result, bail};

    /// Nothing is deleted if it cannot come back.
    pub fn put(_: &Path) -> Result<PathBuf> {
        bail!("nothing goes to the bin of Windows from elsewhere yet")
    }

    pub fn take_back(_: &Path, _: &Path) -> Result<()> {
        bail!("nothing comes out of the bin of Windows yet")
    }
}

/// Devices at the edge of the screen while something is dragged.
pub mod drag {
    use anyhow::{Result, bail};
    use slint::winit_030::winit::window::WindowAttributes;

    use super::super::screen::Area;
    use crate::goods::Goods;

    pub enum News {
        Begun { goods: Goods, at: (i32, i32), rooms: Vec<Area> },
        At(i32, i32),
        Dropped(Place, Goods),
        Over,
    }

    pub type Place = usize;

    pub enum Drags {}

    impl Drags {
        pub fn new(_: impl Fn(News) + Send + 'static) -> Result<Self> {
            bail!("not on Windows yet")
        }

        pub fn places(&self, _: Vec<(Place, Area)>, _: Vec<u32>) {
            match *self {}
        }
    }

    pub fn apart(a: WindowAttributes) -> WindowAttributes {
        a
    }
}

/// What plays on other devices, among the players of this computer.
pub mod elsewhere {
    use std::path::PathBuf;

    use tokio::sync::mpsc::UnboundedSender;

    use crate::app::{Input, LocalPlayer};

    pub struct Elsewhere;

    pub type Now<'a> = (&'a str, &'a str, Option<&'a LocalPlayer>);

    impl Elsewhere {
        pub fn new(_: UnboundedSender<Input>, _: PathBuf) -> Self {
            Self
        }

        pub async fn sync(&mut self, _: &[Now<'_>]) {}
    }
}

/// Calls of a phone that are talked through on this computer.
pub mod handsfree {
    use anyhow::{Result, bail};
    use tokio::sync::watch;

    const NOT_YET: &str = "Calls cannot be talked through on a computer with Windows yet. You can answer them here and talk on the phone";

    pub async fn missing(_: &str) -> Option<String> {
        Some(NOT_YET.into())
    }

    pub fn open_settings(_: bool) -> Result<()> {
        Ok(super::super::programs::open("ms-settings:bluetooth")?)
    }

    pub async fn leave(_: &str, _: bool, _: bool) {}

    /// By Bluetooth it never is there. So the network has to do.
    pub async fn is_gone(_: &str) -> bool {
        true
    }

    pub async fn answers(_: &str) -> bool {
        false
    }

    pub async fn watch(_: impl Fn() -> bool) -> Result<()> {
        std::future::pending().await
    }

    pub async fn stay_near(_: watch::Receiver<Vec<String>>) {}

    pub async fn talk(_: &str, here: bool) -> Result<()> {
        if here {
            bail!("{NOT_YET}");
        }
        Ok(())
    }
}

/// Microphones of other devices for the programs here.
pub mod microphone {
    use std::sync::Arc;

    use anyhow::{Result, bail};
    use wunoo_core::Ear;

    pub enum News {
        Wanted(Option<String>),
        Gone,
    }

    pub enum Microphone {}

    impl Microphone {
        pub fn new(_: &str, _: &str, _: impl Fn(News) + Send + Sync + 'static) -> Result<Self> {
            bail!("Programs on Windows cannot use the microphone of another device yet")
        }

        pub fn plays(&self, _: Option<Arc<Ear>>) {
            match *self {}
        }

        pub fn about(&self) -> Option<String> {
            match *self {}
        }
    }
}

/// The folders of other devices among those of this computer.
pub mod mount {
    use std::{path::Path, sync::Arc, time::Duration};

    use anyhow::{Result, bail};
    use wunoo_core::Node;

    pub struct Device {
        pub id: String,
        pub name: String,
        pub sign: &'static str,
        pub changes: bool,
        pub top: String,
    }

    pub enum Mount {}

    impl Mount {
        pub fn new(_: Arc<Node>, _: Device, _: &Path, _: impl FnOnce() + Send + 'static) -> Result<Self> {
            bail!("Folders of other devices cannot be in the Explorer of Windows yet. You can look through them in Wunoo")
        }

        pub fn path(&self) -> &Path {
            match *self {}
        }

        pub fn unused(&self) -> Duration {
            match *self {}
        }
    }
}

/// Devices without a network, by Bluetooth.
pub mod near {
    use anyhow::{Result, bail};
    use wunoo_core::store::InBluetooth;

    use super::super::session::System;

    pub type Address = [u8; 6];
    pub type Stream = tokio::io::DuplexStream;
    pub struct Known;

    pub async fn known(_: &System) -> Result<Vec<Known>> {
        Ok(vec![])
    }

    pub async fn me(_: &System) -> Result<InBluetooth> {
        bail!("not on Windows yet")
    }

    pub fn pick(_: &[Known], _: &str, _: Option<&InBluetooth>, _: &[InBluetooth], _: bool) -> Vec<Address> {
        vec![]
    }

    pub async fn open(_: &System, _: impl Fn(Stream) + Send + Sync + 'static) -> Result<()> {
        bail!("not on Windows yet")
    }

    pub fn not_open(_: &anyhow::Error) -> bool {
        true
    }

    pub async fn dial(_: Address) -> Result<Stream> {
        bail!("not on Windows yet")
    }
}

/// Files that were copied on another device.
pub mod paste {
    use std::{path::PathBuf, sync::Arc};

    use anyhow::{Result, bail};
    use wunoo_core::Node;

    #[derive(Clone, PartialEq)]
    pub struct There {
        pub peer: String,
        pub device: String,
        pub id: String,
    }

    pub struct Pasted;

    impl Pasted {
        pub fn new(_: Arc<Node>, _: PathBuf) -> Arc<Self> {
            Arc::new(Self)
        }

        pub fn files(self: &Arc<Self>, _: &There) -> Result<Vec<PathBuf>> {
            bail!("Files that were copied on another device cannot be pasted on Windows yet")
        }

        pub fn sleeps(&self, _: bool) {}
    }
}

/// Two fingers on a touchpad.
pub mod pinch {
    use anyhow::{Result, bail};

    pub fn watch(_: u32, _: impl Fn(f32, f32, f32) + Send + 'static) -> Result<()> {
        bail!("not on Windows yet")
    }
}

/// What a desktop with Wayland has to allow. Windows asks for nothing like that.
pub mod portal {
    use anyhow::{Result, bail};

    #[derive(Clone, Copy)]
    pub struct Monitor {
        pub node: u32,
        pub size: (i32, i32),
    }

    pub struct Allowed {
        pub monitor: Option<Monitor>,
        pub hands: bool,
    }

    impl Allowed {
        pub fn only_seen(&self) -> Option<&'static str> {
            None
        }

        pub async fn pipe(&self) -> Result<()> {
            bail!("there is no such thing on Windows")
        }

        pub fn over(&self) -> impl Future<Output = Result<()>> + Send + use<> {
            std::future::pending()
        }
    }

    #[derive(Debug)]
    pub struct Refused;

    impl std::fmt::Display for Refused {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("it was refused")
        }
    }

    impl std::error::Error for Refused {}

    pub fn is_needed() -> bool {
        false
    }

    pub fn asks_for_screen() -> bool {
        false
    }

    pub fn is_gnome() -> bool {
        false
    }

    pub async fn screen(_: bool) -> Result<Allowed> {
        bail!("there is no such thing on Windows")
    }
}

/// What the Wi-Fi radio of this computer does.
pub mod radio {
    use std::io;

    use anyhow::{Result, bail};

    pub enum Who {
        Settings,
        Somebody,
    }

    /// Nobody asks about it any further if there is none.
    pub fn is_one(_: &str) -> bool {
        false
    }

    pub fn any() -> Option<String> {
        None
    }

    pub async fn searches(_: &str) -> bool {
        false
    }

    pub async fn watch(_: &str, _: impl Fn(Option<Who>) -> bool) -> Result<()> {
        Ok(())
    }

    pub async fn close_settings() -> Result<()> {
        Ok(())
    }

    pub fn may_sleep(_: &str) -> io::Result<bool> {
        Ok(false)
    }

    pub async fn stays_awake(_: &str) -> Result<bool> {
        bail!("nobody knows")
    }

    pub async fn keep_awake(_: &str, _: bool) -> Result<()> {
        bail!("this cannot be changed on Windows yet")
    }
}

/// One mouse for several computers.
pub mod reach {
    use std::sync::Arc;

    use anyhow::{Result, bail};
    use serde::Serialize;
    use wunoo_core::Hand;

    use super::super::screen::Area;
    use crate::side::Side;

    pub struct Visit {
        pub id: String,
        pub hand: Arc<Hand>,
        pub size: (f32, f32),
        pub fingers: bool,
    }

    pub enum News {
        Pushed(Side),
        Back(String),
        Stuck(Option<&'static str>),
        May(May),
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
    #[serde(rename_all = "lowercase")]
    pub enum May {
        Yes,
        Asks,
        Asking,
        No,
        Never,
    }

    pub enum Reach {}

    impl Reach {
        pub fn new(_: impl Fn(News) + Send + 'static) -> Result<Self> {
            bail!("The mouse cannot leave a computer with Windows yet")
        }

        pub fn sides(&self, _: Vec<Side>, _: Vec<Side>) {
            match *self {}
        }

        pub fn ask(&self) {
            match *self {}
        }

        pub fn go(&self, _: Visit) {
            match *self {}
        }

        pub fn size(&self, _: String, _: (f32, f32)) {
            match *self {}
        }

        pub fn back(&self, _: String) {
            match *self {}
        }
    }

    pub fn desk() -> Result<(Area, (f32, f32))> {
        bail!("A computer with Windows cannot be used with the mouse of another one yet")
    }
}

/// The sound of other devices here, and that of this computer there.
pub mod sound {
    use std::sync::Arc;

    use wunoo_core::{Ear, Voice};

    pub struct Going;
    pub struct Said;

    pub fn hear(_: Arc<Ear>, _: &str, failed: impl FnOnce(String) + Send + 'static) -> Going {
        failed("Screens of other devices cannot be heard on Windows yet".into());
        Going
    }

    pub fn say(_: Arc<Voice>, failed: impl FnOnce(String) + Send + 'static) -> Said {
        failed("a computer with Windows cannot be heard yet".into());
        Said
    }

    pub fn lend(v: Arc<Voice>, failed: impl FnOnce(String) + Send + 'static) -> Said {
        say(v, failed)
    }
}

/// The camera of a phone for the programs here.
pub mod webcam {
    use std::{path::PathBuf, sync::Arc};

    use anyhow::{Result, bail};
    use wunoo_core::Viewer;

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Card {
        Asks,
        Away,
        Over,
        Lost,
    }

    pub enum Webcam {}

    impl Webcam {
        pub fn open(_: impl Fn(Option<String>) + Send + 'static) -> Result<Option<Self>> {
            Ok(None)
        }

        pub fn say(&self, _: Card) {
            match *self {}
        }

        pub fn feed(&self, _: impl Fn() + Send + Sync + 'static, _: impl Fn() + Send + Sync + 'static, _: impl Fn(bool) + Send + Sync + 'static) -> Arc<dyn Viewer> {
            match *self {}
        }
    }

    pub fn find() -> Option<PathBuf> {
        None
    }

    pub async fn set_up() -> Result<()> {
        bail!("Programs on Windows cannot use the camera of a phone yet")
    }

    pub async fn take_away() -> Result<()> {
        Ok(())
    }
}
