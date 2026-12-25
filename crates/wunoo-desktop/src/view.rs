//! What the interface shows. Plain data, so the window, `wunoo status` and tests all
//! read the same thing.

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct View {
    pub device: Option<Device>,
    pub devices: Vec<Device>,
    pub nearby: Vec<Device>,
    /// Playing here, most relevant first.
    pub here: Vec<Media>,
    /// Playing on the selected device.
    pub there: Vec<Media>,
    pub chats: Vec<Chat>,
    pub alerts: Vec<Alert>,
    pub transfers: Vec<Transfer>,
    pub call: Option<Call>,
    pub contacts: Vec<ContactRow>,
    pub pairing: Pairing,
    pub toast: Option<String>,
    pub settings: SettingsView,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub online: bool,
    pub battery: Option<u8>,
    pub charging: bool,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Media {
    pub id: String,
    pub app: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub position_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub can_seek: bool,
    pub can_next: bool,
    pub can_previous: bool,
    #[serde(skip)]
    pub art: Option<std::sync::Arc<Vec<u8>>>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Line {
    pub sender: Option<String>,
    pub text: String,
    pub time_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Chat {
    pub id: String,
    /// The same conversation on the web, for history, photos and voice messages.
    pub web: Option<String>,
    pub app: String,
    pub title: String,
    pub lines: Vec<Line>,
    pub unread: bool,
    pub can_reply: bool,
    #[serde(skip)]
    pub icon: Option<std::sync::Arc<Vec<u8>>>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Alert {
    pub key: String,
    pub app: String,
    pub title: String,
    pub text: String,
    pub time_ms: u64,
    pub actions: Vec<(String, String)>,
    #[serde(skip)]
    pub icon: Option<std::sync::Arc<Vec<u8>>>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Transfer {
    pub id: String,
    pub title: String,
    pub outgoing: bool,
    /// waiting, active, paused, done, failed, cancelled
    pub state: String,
    pub progress: f32,
    pub detail: String,
    pub saved: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Call {
    pub ringing: bool,
    pub who: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ContactRow {
    pub name: String,
    pub number: String,
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Pairing {
    pub link: Option<String>,
    pub code: Option<String>,
    pub code_name: String,
    /// We said yes and wait for the other side.
    pub waiting: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct SettingsView {
    pub name: String,
    pub download_dir: String,
    pub sync_clipboard: bool,
    pub show_notifications: bool,
    pub pause_on_call: bool,
    pub browser_connected: bool,
}
