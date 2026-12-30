//! What the desktop is to say with a message of its own.

#[derive(Default, Clone)]
pub struct Popup {
    /// Showing a popup with the same tag replaces the previous one.
    pub tag: String,
    pub title: String,
    pub body: String,
    /// (id, label); "default" is a click on the popup itself.
    pub actions: Vec<(String, String)>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "others want them as files, and they are nobody's business on the disk"))]
    pub icon: Option<Vec<u8>>,
    pub urgent: bool,
}
