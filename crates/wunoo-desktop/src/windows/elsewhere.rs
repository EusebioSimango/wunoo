//! What plays on other devices, offered to Windows as if it played here. That puts it where Windows shows what is
//! playing, and under the media keys.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Result;
use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Media::{
        MediaPlaybackStatus, MediaPlaybackType, Playback::MediaPlayer, SystemMediaTransportControls as Controls,
        SystemMediaTransportControlsButton as Button, SystemMediaTransportControlsTimelineProperties as Times,
    },
    Security::Cryptography::CryptographicBuffer,
    Storage::Streams::{InMemoryRandomAccessStream, RandomAccessStreamReference},
    core::HSTRING,
};
use wunoo_core::MediaAction;

use crate::app::{Action, Input, LocalPlayer};

/// Something paused may be picked up again; something forgotten should not linger.
const LINGER: Duration = Duration::from_secs(600);

/// One player that plays nothing itself: Windows only wants to know whose keys they are.
struct Slot {
    player: MediaPlayer,
    controls: Controls,
    /// Which one the keys are for.
    is: Arc<Mutex<String>>,
    /// What Windows was told last.
    told: Option<LocalPlayer>,
    last_played: Instant,
}

pub struct Elsewhere {
    tx: UnboundedSender<Input>,
    slots: HashMap<String, Slot>,
}

/// A device, its name, and what it is about.
pub type Now<'a> = (&'a str, &'a str, Option<&'a LocalPlayer>);

impl Elsewhere {
    pub fn new(tx: UnboundedSender<Input>, _: PathBuf) -> Self {
        Self { tx, slots: HashMap::new() }
    }

    pub async fn sync(&mut self, devices: &[Now<'_>]) {
        self.slots.retain(|id, slot| {
            let now = devices.iter().find(|d| d.0 == id).and_then(|d| d.2);
            now.is_some_and(|p| p.player.playing || slot.last_played.elapsed() < LINGER)
        });
        for (id, name, player) in devices {
            let Some(p) = player else { continue };
            if !self.slots.contains_key(*id) {
                if !p.player.playing {
                    continue;
                }
                match Slot::new(id, &self.tx) {
                    Ok(slot) => drop(self.slots.insert(id.to_string(), slot)),
                    Err(e) => {
                        tracing::warn!("cannot show the player of {name}: {e:#}");
                        continue;
                    }
                }
            }
            let Some(slot) = self.slots.get_mut(*id) else { continue };
            if let Err(e) = slot.refresh(name, p).await {
                tracing::debug!("player of {name} not refreshed: {e:#}");
            }
        }
    }
}

fn span(ms: u64) -> TimeSpan {
    TimeSpan { Duration: ms as i64 * 10_000 }
}

impl Slot {
    fn new(device: &str, tx: &UnboundedSender<Input>) -> Result<Self> {
        let player = MediaPlayer::new()?;
        // It would say by itself that nothing plays.
        player.CommandManager()?.SetIsEnabled(false)?;
        let controls = player.SystemMediaTransportControls()?;
        let is = Arc::new(Mutex::new(String::new()));
        let act = |device: &str| {
            let (tx, device, is) = (Mutex::new(tx.clone()), device.to_string(), is.clone());
            move |action| {
                let _ = tx.lock().send(Input::Ui(Action::Media { on: Some(device.clone()), player: is.lock().clone(), action }));
            }
        };
        let (keys, places) = (act(device), act(device));
        controls.ButtonPressed(&TypedEventHandler::new(move |_, e: windows::core::Ref<'_, windows::Media::SystemMediaTransportControlsButtonPressedEventArgs>| {
            match e.ok()?.Button()? {
                Button::Play => keys(MediaAction::Play),
                Button::Pause | Button::Stop => keys(MediaAction::Pause),
                Button::Next => keys(MediaAction::Next),
                Button::Previous => keys(MediaAction::Previous),
                _ => {}
            }
            Ok(())
        }))?;
        controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(move |_, e: windows::core::Ref<'_, windows::Media::PlaybackPositionChangeRequestedEventArgs>| {
            let at = e.ok()?.RequestedPlaybackPosition()?.Duration;
            places(MediaAction::Seek { position_ms: at.max(0) as u64 / 10_000 });
            Ok(())
        }))?;
        // Nor does it show by itself what we do with it.
        controls.SetIsEnabled(true)?;
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        Ok(Self { player, controls, is, told: None, last_played: Instant::now() })
    }

    async fn refresh(&mut self, name: &str, p: &LocalPlayer) -> Result<()> {
        let now = &p.player;
        if now.playing {
            self.last_played = Instant::now();
        }
        self.is.lock().clone_from(&now.id);
        let was = self.told.replace(p.clone());
        let old = was.as_ref().map(|w| &w.player);
        let c = &self.controls;
        let about = |p: &wunoo_core::Player| (p.app.clone(), p.title.clone(), p.artist.clone());
        if old.map(about) != Some(about(now)) || old.map(|o| &o.art) != Some(&now.art) {
            let mut cover = None;
            if let Some(art) = &now.art {
                let s = InMemoryRandomAccessStream::new()?;
                let does = s.WriteAsync(&CryptographicBuffer::CreateFromByteArray(art)?)?;
                does.await?;
                s.Seek(0)?;
                cover = Some(s);
            }
            let d = c.DisplayUpdater()?;
            d.ClearAll()?;
            d.SetType(MediaPlaybackType::Music)?;
            let m = d.MusicProperties()?;
            m.SetTitle(&HSTRING::from(&now.title))?;
            m.SetArtist(&HSTRING::from(if now.artist.is_empty() { &now.app } else { &now.artist }))?;
            m.SetAlbumTitle(&HSTRING::from(format!("{} on {name}", now.app)))?;
            if let Some(s) = &cover {
                d.SetThumbnail(&RandomAccessStreamReference::CreateFromStream(s)?)?;
            }
            d.Update()?;
        }
        c.SetIsNextEnabled(now.can_next)?;
        c.SetIsPreviousEnabled(now.can_previous)?;
        let at = |p: &LocalPlayer| p.now().position_ms.unwrap_or(0);
        let turned = old.map(|o| o.playing) != Some(now.playing);
        if turned || old.map(|o| o.duration_ms) != Some(now.duration_ms) || was.as_ref().is_none_or(|w| at(w).abs_diff(at(p)) > 2000) {
            let t = Times::new()?;
            let long = now.duration_ms.unwrap_or(0);
            t.SetStartTime(span(0))?;
            t.SetEndTime(span(long))?;
            t.SetPosition(span(at(p).min(long)))?;
            // Where nobody can seek, there is only one place to go to.
            let (from, to) = if now.can_seek { (0, long) } else { (at(p).min(long), at(p).min(long)) };
            t.SetMinSeekTime(span(from))?;
            t.SetMaxSeekTime(span(to))?;
            c.UpdateTimelineProperties(&t)?;
        }
        if turned {
            c.SetPlaybackStatus(if now.playing { MediaPlaybackStatus::Playing } else { MediaPlaybackStatus::Paused })?;
        }
        Ok(())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let _ = self.controls.SetIsEnabled(false);
        let _ = self.player.Close();
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc::unbounded_channel;
    use windows::Media::Control::{GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager};
    use wunoo_core::Player;

    use super::*;

    /// As any other program sees it, and as the keys reach it.
    #[tokio::test]
    async fn windows_shows_what_plays_elsewhere() {
        let all = match async { Manager::RequestAsync()?.await }.await {
            Ok(m) => m,
            Err(e) => return println!("nobody can ask here: {e}"),
        };
        let mut p = LocalPlayer {
            player: Player {
                id: "spotify".into(), app: "Spotify".into(), title: "Slow tide".into(), artist: "Marta".into(), playing: true,
                position_ms: Some(83_000), duration_ms: Some(254_000), can_seek: true, can_next: true, ..Default::default()
            },
            art_url: None,
            at: Instant::now(),
        };
        let mut picture = std::io::Cursor::new(vec![]);
        image::RgbImage::from_pixel(64, 64, image::Rgb([200, 40, 40])).write_to(&mut picture, image::ImageFormat::Png).unwrap();
        p.player.art = Some(picture.into_inner());
        let (tx, mut told) = unbounded_channel();
        let mut e = Elsewhere::new(tx, PathBuf::new());
        e.sync(&[("a", "Ana's phone", Some(&p))]).await;
        if e.slots.is_empty() {
            return println!("this Windows has no players");
        }
        let title = |s: &Session| Some(s.TryGetMediaPropertiesAsync().ok()?.join().ok()?.Title().ok()?.to_string());
        let find = || all.GetSessions().unwrap().into_iter().find(|s| title(s).as_deref() == Some("Slow tide"));
        let mut one = None;
        for _ in 0..50 {
            one = find();
            if one.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let s = one.unwrap_or_else(|| {
            let all: Vec<_> = all.GetSessions().unwrap().into_iter().map(|s| (s.SourceAppUserModelId().map(|i| i.to_string()), title(&s))).collect();
            panic!("nobody sees it, only {all:?}")
        });
        let is = s.TryGetMediaPropertiesAsync().unwrap().await.unwrap();
        assert_eq!((is.Artist().unwrap(), is.AlbumTitle().unwrap()), ("Marta".into(), "Spotify on Ana's phone".into()));
        assert!(is.Thumbnail().is_ok(), "no cover");
        // Windows passes on the times on their own, and a little later.
        let ends = || s.GetTimelineProperties().unwrap().EndTime().unwrap().Duration;
        for _ in 0..50 {
            if ends() != 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(ends(), 254_000 * 10_000);
        println!("it comes from {}", s.SourceAppUserModelId().unwrap());

        // As a key or somebody in the flyout does it.
        assert!(s.TryPauseAsync().unwrap().await.unwrap());
        let next = tokio::time::timeout(Duration::from_secs(5), told.recv()).await.expect("the key does nothing").unwrap();
        assert!(matches!(next, Input::Ui(Action::Media { on: Some(on), player, action: MediaAction::Pause }) if on == "a" && player == "spotify"));

        // When it is gone there, it is gone here.
        e.sync(&[("a", "Ana's phone", None)]).await;
        for _ in 0..50 {
            if find().is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it stays");
    }
}
