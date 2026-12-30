//! How loud this computer is, through whichever tool the sound system brings.

use std::{fs, path::PathBuf, time::Duration};

use tokio::process::Command;
use wunoo_core::say;

use super::{microphone, pipewire};

const WPCTL: [&str; 2] = ["wpctl", "@DEFAULT_AUDIO_SINK@"];
const PACTL: [&str; 2] = ["pactl", "@DEFAULT_SINK@"];
/// Where PipeWire keeps the microphone that somebody has chosen for all programs.
const CHOSEN: [&str; 2] = ["0", "default.configured.audio.source"];

async fn run(tool: &str, args: &[&str]) -> Option<String> {
    let run = Command::new(tool).args(args).kill_on_drop(true).output();
    let out = tokio::time::timeout(Duration::from_secs(2), run).await.ok()?.ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn get() -> Option<u8> {
    if let Some(s) = run(WPCTL[0], &["get-volume", WPCTL[1]]).await {
        return from_wpctl(&s);
    }
    from_pactl(&run(PACTL[0], &["get-sink-volume", PACTL[1]]).await?)
}

pub async fn set(percent: u8) {
    let v = format!("{}%", percent.min(100));
    if run(WPCTL[0], &["set-volume", WPCTL[1], &v]).await.is_none() {
        run(PACTL[0], &["set-sink-volume", PACTL[1], &v]).await;
    }
}

/// Why nobody would hear the user talk here, if so.
pub async fn microphone_problem() -> Option<String> {
    // Without this tool there is no telling.
    run(WPCTL[0], &["get-volume", WPCTL[1]]).await?;
    let own = run(WPCTL[0], &["inspect", "@DEFAULT_AUDIO_SOURCE@"]).await.is_some_and(|s| microphone::is_ours(&s));
    let Some(s) = run(WPCTL[0], &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]).await.filter(|_| !own) else {
        return Some(say!("This computer has no microphone, so callers would not hear you"));
    };
    // One that is muted can be turned on during the call.
    (!s.contains("MUTED") && from_wpctl(&s) == Some(0))
        .then(|| say!("The microphone of this computer is at 0%, so callers would not hear you"))
}

pub async fn microphone_on() -> bool {
    run(WPCTL[0], &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]).await.is_none_or(|s| !s.contains("MUTED"))
}

/// Whether it worked.
pub async fn mute_microphone(on: bool) -> bool {
    run(WPCTL[0], &["set-mute", "@DEFAULT_AUDIO_SOURCE@", if on { "1" } else { "0" }]).await.is_some()
}

/// What was chosen before, should Wunoo not get to undo it. Empty if nothing was.
fn before() -> PathBuf {
    crate::settings::data_dir().join("chosen-microphone")
}

/// The microphone that was chosen for all programs, as PipeWire says it. Empty if none was.
async fn chosen() -> Option<String> {
    Some(value(&run("pw-metadata", &CHOSEN).await?).into())
}

async fn choose(what: &str) -> bool {
    let [of, key] = CHOSEN;
    let how: &[&str] = if what.is_empty() { &["-d", of, key] } else { &[of, key, what, "Spa:String:JSON"] };
    run("pw-metadata", how).await.is_some()
}

/// All programs that have not chosen a microphone themselves use the one of the device with this
/// `id` from now on. Whether that worked.
pub async fn use_microphone(id: &str) -> bool {
    let Some(was) = chosen().await.filter(|_| !pipewire::only_tried()) else { return false };
    if !microphone::is_ours(&was) && fs::write(before(), was).is_err() {
        return false;
    }
    choose(&format!("{{\"name\":\"{}\"}}", microphone::node(id))).await
}

/// They use the one they had before again, unless somebody has chosen another one since.
pub async fn usual_microphone() {
    let Ok(was) = fs::read_to_string(before()) else { return };
    let Some(now) = chosen().await.filter(|_| !pipewire::only_tried()) else { return };
    if !microphone::is_ours(&now) || choose(&was).await {
        let _ = fs::remove_file(before());
    }
}

/// Where PipeWire keeps the loudspeaker that somebody has chosen for all programs, and the one that
/// they use.
const LOUD: &str = "default.configured.audio.sink";
const LOUD_NOW: &str = "default.audio.sink";

fn metadata(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("pw-metadata").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What was chosen before, should Wunoo not get to undo it.
fn loud_before() -> PathBuf {
    crate::settings::data_dir().join("chosen-loudspeaker")
}

/// The loudspeaker that programs use, by the name that PipeWire knows it by. `None` without one, or
/// with another sound system.
pub fn loudspeaker() -> Option<String> {
    if pipewire::only_tried() {
        return None;
    }
    let s = metadata(&["0", LOUD_NOW])?;
    let v: serde_json::Value = serde_json::from_str(value(&s)).ok()?;
    v.get("name")?.as_str().filter(|n| !n.is_empty() && *n != super::together::NODE).map(Into::into)
}

/// All programs that have not chosen one themselves use this one from now on. Whether that worked.
pub fn use_loudspeaker(node: &str) -> bool {
    let Some(was) = metadata(&["0", LOUD]).map(|s| value(&s).to_string()).filter(|_| !pipewire::only_tried()) else { return false };
    if !was.contains(super::together::NODE) && fs::write(loud_before(), was).is_err() {
        return false;
    }
    metadata(&["0", LOUD, &format!("{{\"name\":\"{node}\"}}"), "Spa:String:JSON"]).is_some()
}

/// They use the one they had before again, unless somebody has chosen another one since.
pub fn usual_loudspeaker() {
    let Ok(was) = fs::read_to_string(loud_before()) else { return };
    let Some(now) = metadata(&["0", LOUD]).filter(|_| !pipewire::only_tried()) else { return };
    let ours = value(&now).contains(super::together::NODE);
    let how: &[&str] = if was.is_empty() { &["-d", "0", LOUD] } else { &["0", LOUD, &was, "Spa:String:JSON"] };
    if !ours || metadata(how).is_some() {
        let _ = fs::remove_file(loud_before());
    }
}

/// A loudspeaker that Wunoo has silenced, by its number.
pub struct Silenced(String);

/// Remembers that, should Wunoo not get to undo it.
fn mark() -> PathBuf {
    crate::settings::data_dir().join("silenced")
}

fn now(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(WPCTL[0]).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Nothing is heard from this computer any more, but others still can hear what it plays. `None`
/// if it was silent already, or if they could not, as with other sound systems than PipeWire.
pub fn silence() -> Option<Silenced> {
    if now(&["get-volume", WPCTL[1]])?.contains("MUTED") {
        return None;
    }
    // Another one may be the default by the time this is undone.
    let id = number(&now(&["inspect", WPCTL[1]])?)?;
    let _ = fs::write(mark(), "");
    now(&["set-mute", &id, "1"])?;
    Some(Silenced(id))
}

impl Silenced {
    pub fn undo(self) {
        now(&["set-mute", &self.0, "0"]);
        let _ = fs::remove_file(mark());
    }
}

/// If it ended without that last time.
pub fn undo_silence() {
    if fs::remove_file(mark()).is_ok() {
        now(&["set-mute", WPCTL[1], "0"]);
    }
}

/// `id 52, type PipeWire:Interface:Node`
fn number(s: &str) -> Option<String> {
    let n = s.trim_start().strip_prefix("id ")?.split(',').next()?.trim();
    n.parse::<u32>().is_ok().then(|| n.into())
}

/// `update: id:0 key:'default.configured.audio.source' value:'{"name":"tone"}' type:'Spa:String:JSON'`
fn value(s: &str) -> &str {
    s.split_once(" value:'").and_then(|(_, v)| v.split_once("' type:")).map_or("", |(v, _)| v)
}

/// `Volume: 0.39` or `Volume: 0.39 [MUTED]`
fn from_wpctl(s: &str) -> Option<u8> {
    let v: f32 = s.split_whitespace().nth(1)?.parse().ok()?;
    Some(if s.contains("MUTED") { 0 } else { (v * 100.0).round().clamp(0.0, 100.0) as u8 })
}

/// `Volume: front-left: 25559 /  39% / -24.55 dB, ...`
fn from_pactl(s: &str) -> Option<u8> {
    let v: u32 = s.split('/').nth(1)?.trim().strip_suffix('%')?.parse().ok()?;
    Some(v.min(100) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_tools() {
        assert_eq!(from_wpctl("Volume: 0.39\n"), Some(39));
        assert_eq!(from_wpctl("Volume: 1.20"), Some(100));
        assert_eq!(from_wpctl("Volume: 0.39 [MUTED]"), Some(0));
        assert_eq!(from_pactl("Volume: front-left: 25559 /  39% / -24.55 dB,   front-right: 1 / 40% / 0 dB"), Some(39));
        assert_eq!(from_pactl("nonsense"), None);
        assert_eq!(number("id 52, type PipeWire:Interface:Node\n    alsa.card = \"0\"\n").as_deref(), Some("52"));
        assert_eq!(number("Object '@DEFAULT_AUDIO_SINK@' not found"), None);
        let said = "Found \"default\" metadata 36\nupdate: id:0 key:'default.configured.audio.source' value:'{\"name\":\"tone\"}' type:'Spa:String:JSON'\n";
        assert_eq!(value(said), "{\"name\":\"tone\"}");
        assert_eq!(value("Found \"default\" metadata 36\n"), "");
    }
}
