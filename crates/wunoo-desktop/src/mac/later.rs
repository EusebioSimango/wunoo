//! What Wunoo can do on Linux and on Windows, but not on a Mac yet. If somebody asks for it, they are
//! told.

#![allow(dead_code, reason = "they have all that their parts for others have")]

/// A phone that needs nothing installed shows its screen here.
pub mod display {
    pub mod link {
        use anyhow::{Result, bail};

        pub enum News {
            Visible,
            Linking,
            Asks(String),
        }

        pub struct Link;

        impl Link {
            pub fn begin(_: impl Fn(News) + Send + Sync + 'static) -> Self {
                Self
            }

            pub fn answer(&self, _: bool) {}
        }

        pub async fn is_set_up() -> bool {
            false
        }

        pub async fn set_up() -> Result<()> {
            bail!("A Mac cannot be a wireless display for a phone yet")
        }
    }

    #[derive(Clone)]
    pub enum Way {}

    impl Way {
        pub fn key(&self, _: u8, _: bool) {
            match *self {}
        }

        pub fn no_keys(&self) {
            match *self {}
        }
    }
}

/// Something that is dragged to the edge of the screen.
pub mod drag {
    use anyhow::{Result, bail};
    use slint::winit_030::winit::window::WindowAttributes;

    use crate::{film::Area, goods::Goods};

    pub enum News {
        Begun { goods: Goods, at: (i32, i32), rooms: Vec<Area> },
        At(i32, i32),
        Dropped(Place, Goods),
        Over,
    }

    pub type Place = usize;

    pub fn apart(a: WindowAttributes) -> WindowAttributes {
        a
    }

    pub enum Drags {}

    impl Drags {
        pub fn new(_: impl Fn(News) + Send + 'static) -> Result<Self> {
            bail!("not on a Mac yet")
        }

        pub fn places(&self, _: Vec<(Place, Area)>, _: Vec<u32>) {
            match *self {}
        }
    }
}

/// Calls of a phone that are talked through on this computer.
pub mod handsfree {
    use anyhow::{Result, bail};
    use tokio::sync::watch;

    use crate::view::Needs;

    pub async fn missing(_: &str) -> Option<(String, Needs)> {
        Some(("A Mac cannot take over calls yet".into(), Needs::default()))
    }

    pub async fn set_up() -> Result<()> {
        bail!("A Mac cannot take over calls yet")
    }

    pub fn open_settings(_: bool) -> Result<()> {
        Ok(super::super::programs::open("x-apple.systempreferences:com.apple.BluetoothSettings")?)
    }

    pub async fn leave(_: &str, _: bool, _: bool) {}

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

    pub async fn talk(_: &str, _: bool) -> Result<()> {
        bail!("A Mac cannot take over calls yet")
    }
}
