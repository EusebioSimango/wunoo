//! Where the others lie, seen from this computer.

use serde::{Deserialize, Serialize};

/// Where a device lies, for whoever sits at this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

impl Side {
    const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Above, Self::Below];

    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
            Side::Above => "above",
            Side::Below => "below",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    pub fn opposite(self) -> Self {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Above => Side::Below,
            Side::Below => Side::Above,
        }
    }

    pub fn is_upright(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }

    /// Of a movement, how far it goes over this side, and how far along it.
    #[cfg_attr(windows, allow(dead_code, reason = "the mouse does not leave Windows yet"))]
    pub fn over(self, dx: f32, dy: f32) -> (f32, f32) {
        match self {
            Side::Left => (-dx, dy),
            Side::Right => (dx, dy),
            Side::Above => (-dy, dx),
            Side::Below => (dy, dx),
        }
    }
}
