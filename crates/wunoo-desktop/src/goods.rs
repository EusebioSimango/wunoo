//! What somebody drags to another device.

use std::{fs::File, path::PathBuf, sync::Arc};

/// What is dragged.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(windows, allow(dead_code, reason = "nothing is dragged from Windows yet"))]
pub enum Goods {
    Files(Vec<PathBuf>),
    Page { url: String, title: String },
    Text(String),
    /// Something that becomes a file only when it is let go, such as a picture out of a page or
    /// what came with a mail.
    Promise,
    /// Then this is it.
    Made(Made),
}

/// A file that has no name on the disk, so nothing of it is left once it was sent.
#[derive(Debug, Clone)]
#[cfg_attr(windows, allow(dead_code, reason = "nothing is dragged from Windows yet"))]
pub struct Made {
    pub name: String,
    pub file: Arc<File>,
}

impl PartialEq for Made {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.file, &other.file)
    }
}
