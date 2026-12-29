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

/// Files that were copied on another device.
pub mod paste {
    use std::{path::PathBuf, sync::Arc};

    use wunoo_core::Node;

    /// Which files, and on which device.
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

        pub fn promise(self: &Arc<Self>, there: There) -> Files {
            Files(there)
        }

        pub fn sleeps(&self, _: bool) {}
    }

    pub struct Files(There);

    impl Files {
        pub fn cannot(&self) {
            tracing::info!("what was copied on {} cannot be pasted on a Mac yet", self.0.device);
        }
    }
}

/// Mouse and keyboard that go over to another device.
pub mod reach {
    use anyhow::{Result, bail};

    pub use crate::beside::{May, News, Visit};
    use crate::{film::Area, side::Side};

    pub enum Reach {}

    impl Reach {
        pub fn new(_: impl Fn(News) + Send + 'static) -> Result<Self> {
            bail!("not on a Mac yet")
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

    /// The whole desktop, and how large the monitor with the pointer is shown.
    pub fn desk() -> Result<(Area, (f32, f32))> {
        super::super::input::desk()
    }
}
