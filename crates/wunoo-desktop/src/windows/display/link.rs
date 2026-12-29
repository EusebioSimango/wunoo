//! How a phone finds this computer as a wireless display, and what becomes of it until it is gone.
//!
//! Windows takes care of the link, in its own way and with its own part of the Wi-Fi: the computer
//! stays in the network that it is in. All that is needed is that Windows is not such a display
//! itself, which it is while "Projecting to this PC" is on in its settings.

use std::{
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use windows::{
    ApplicationModel::Core::CoreApplicationView,
    Foundation::TypedEventHandler,
    Media::{
        Core::MediaSource,
        Miracast::{
            MiracastReceiver, MiracastReceiverApplySettingsStatus, MiracastReceiverAuthorizationMethod, MiracastReceiverConnection,
            MiracastReceiverConnectionCreatedEventArgs, MiracastReceiverDisconnectReason, MiracastReceiverMediaSourceCreatedEventArgs,
            MiracastReceiverSession, MiracastReceiverSessionStartStatus, MiracastReceiverSettings, MiracastReceiverWiFiStatus,
        },
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize},
    core::{HSTRING, Ref},
};
use wunoo_core::say;

use super::{
    hands::{self, Keys},
    plugged::Plugged,
    window::{Did, Window},
};
use crate::windows::soon;

/// What the phone lists it as.
const NAME: &str = "Wunoo";
/// So long after it is linked there has to be a picture.
const SHOWS: Duration = Duration::from_secs(40);
/// If the picture broke off because the phone has gone, Windows says that a moment later.
const SAYS: Duration = Duration::from_secs(3);
/// The phone opens the way for the mouse only after the picture. What is said before is lost.
const OPENS: Duration = Duration::from_secs(2);
/// A mouse that rested this long goes as far as it is told, however far that is.
const RESTS: Duration = Duration::from_millis(600);
/// Up to 125 times a second.
const BEAT: Duration = Duration::from_millis(8);

#[derive(Debug, PartialEq)]
pub enum News {
    /// Windows is a display itself. It is tried again and again, until that is changed.
    Taken,
    /// Phones can find it now.
    Visible,
    /// One wants to show its screen.
    Asks(String),
    /// It was agreed to, but there is no picture yet.
    Linking,
    /// It can be seen now.
    Linked,
    /// It is over, and why if something went wrong. All is as it was.
    Over(Option<String>),
}

pub(super) enum Do {
    Answer(bool),
    Raise,
    /// A phone is linked.
    Came(MiracastReceiverConnection, Option<Plugged>),
    Picture(MediaSource),
    /// It has gone.
    Gone,
    /// The player says that there is no more.
    Broken,
    /// The window was closed.
    Closed,
    End,
}

/// This computer is a display, or about to be one, until this is dropped.
pub struct Link(mpsc::Sender<Do>);

impl Link {
    pub fn begin(tell: impl Fn(News) + Send + Sync + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let own = tx.clone();
        let begun = thread::Builder::new().name("display".into()).spawn(move || {
            // SAFETY: once, at the beginning of a thread.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            let why = work(&own, &rx, &tell).inspect_err(|e| tracing::warn!("a wireless display: {e:#}")).err();
            tell(News::Over(why.map(|e| format!("{e:#}"))));
        });
        if let Err(e) = begun {
            tracing::warn!("no wireless display: {e}");
        }
        Self(tx)
    }

    pub fn answer(&self, yes: bool) {
        let _ = self.0.send(Do::Answer(yes));
    }

    /// The window is there already, maybe behind others.
    pub fn raise(&self) {
        let _ = self.0.send(Do::Raise);
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.0.send(Do::End);
    }
}

/// Nothing has to be set up on Windows.
pub async fn is_set_up() -> bool {
    true
}

pub async fn set_up() -> Result<()> {
    Ok(())
}

/// Puts back what was set before.
struct Before(MiracastReceiver, Option<MiracastReceiverSettings>);

impl Drop for Before {
    fn drop(&mut self) {
        if let Some(s) = &self.1 {
            let r = soon("put back the settings", self.0.DisconnectAllAndApplySettingsAsync(s), 15);
            if let Err(e) = r {
                tracing::info!("the wireless display keeps its settings: {e:#}");
            }
        }
    }
}

/// So that it ends whatever happens.
struct Open(MiracastReceiverSession);

impl Drop for Open {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

/// False if nobody wants it any more. Windows takes no settings from a program while it is a
/// display itself.
fn take(r: &MiracastReceiver, s: &MiracastReceiverSettings, rx: &mpsc::Receiver<Do>, tell: &impl Fn(News)) -> Result<bool> {
    let mut told = false;
    loop {
        let a = soon("take the settings", r.DisconnectAllAndApplySettingsAsync(s), 30)?;
        match a.Status()? {
            MiracastReceiverApplySettingsStatus::Success => return Ok(true),
            MiracastReceiverApplySettingsStatus::MiracastNotSupported => {
                bail!(say!("Windows says that this computer cannot be a wireless display. Is its Wi-Fi on?"))
            }
            MiracastReceiverApplySettingsStatus::AccessDenied => {
                if !std::mem::replace(&mut told, true) {
                    tell(News::Taken);
                }
            }
            e => bail!(say!("Windows does not let this computer be a wireless display ({}, {})", e.0, format!("{:?}", a.ExtendedError()))),
        }
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Do::End) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(false),
            _ => {}
        }
    }
}

fn work(own: &mpsc::Sender<Do>, rx: &mpsc::Receiver<Do>, tell: &impl Fn(News)) -> Result<()> {
    let r = MiracastReceiver::new().with_context(|| say!("This Windows cannot be a wireless display"))?;
    if soon("its status", r.GetStatusAsync(), 15).is_ok_and(|s| s.WiFiStatus() == Ok(MiracastReceiverWiFiStatus::MiracastNotSupported)) {
        bail!(say!("The Wi-Fi of this computer cannot be a wireless display, or it is off"));
    }
    // Before all that uses it, so that it is dropped after that.
    let before = Before(r.clone(), soon("the settings", r.GetCurrentSettingsAsync(), 15).ok());
    let s = r.GetDefaultSettings().context("no settings")?;
    s.SetFriendlyName(&HSTRING::from(NAME))?;
    s.SetModelName(&HSTRING::from(NAME))?;
    s.SetModelNumber(&HSTRING::from(env!("CARGO_PKG_VERSION")))?;
    // Whoever sits here is asked, and that by Wunoo.
    s.SetAuthorizationMethod(MiracastReceiverAuthorizationMethod::None)?;
    s.SetRequireAuthorizationFromKnownTransmitters(false)?;
    if !take(&before.0, &s, rx, tell)? {
        return Ok(());
    }
    let window = Window::open(own.clone())?;
    // It wants to know the window of an app from the store. This is none, and it works without.
    let session = Open(soon("a session", r.CreateSessionAsync(None::<&CoreApplicationView>), 20)?);
    listen(&session.0, own)?;
    let a = soon("begin", session.0.StartAsync(), 30)?;
    if a.Status()? != MiracastReceiverSessionStartStatus::Success {
        let at = a.Status()?.0;
        bail!(say!("Windows does not begin to be a wireless display ({}, {})", at, format!("{:?}", a.ExtendedError())));
    }
    tell(News::Visible);
    let mut phone = Phone::default();
    let r = phone.serve(&window, rx, tell);
    // It is told first, or it would go on for a while.
    if let Some((c, _)) = &phone.link {
        let _ = c.Disconnect(MiracastReceiverDisconnectReason::Finished);
    }
    r
}

fn listen(s: &MiracastReceiverSession, tell: &mpsc::Sender<Do>) -> Result<()> {
    s.SetAllowConnectionTakeover(false)?;
    s.SetMaxSimultaneousConnections(1)?;
    let teller = || Arc::new(Mutex::new(tell.clone()));
    let t = teller();
    s.ConnectionCreated(&TypedEventHandler::new(move |_, a: Ref<MiracastReceiverConnectionCreatedEventArgs>| {
        let c = a.ok()?.Connection()?;
        // Now, as the phone asks soon what is here.
        let plugged = c.InputDevices().map_err(Into::into).and_then(|d| Plugged::new(&d));
        let plugged = plugged.inspect_err(|e| tracing::warn!("neither mouse nor keyboard for the phone: {e:#}")).ok();
        let _ = t.lock().send(Do::Came(c, plugged));
        Ok(())
    }))?;
    let t = teller();
    s.MediaSourceCreated(&TypedEventHandler::new(move |_, a: Ref<MiracastReceiverMediaSourceCreatedEventArgs>| {
        let _ = t.lock().send(Do::Picture(a.ok()?.MediaSource()?));
        Ok(())
    }))?;
    let t = teller();
    s.Disconnected(&TypedEventHandler::new(move |_, _| {
        let _ = t.lock().send(Do::Gone);
        Ok(())
    }))?;
    Ok(())
}

#[derive(Default)]
struct Phone {
    /// And what it is called.
    link: Option<(MiracastReceiverConnection, String)>,
    plugged: Option<Plugged>,
    agreed: bool,
    pictured: bool,
    seen: bool,
}

impl Phone {
    /// Until it is over. The error is for whoever sits here.
    fn serve(&mut self, window: &Window, rx: &mpsc::Receiver<Do>, tell: &impl Fn(News)) -> Result<()> {
        // When it is over if nothing else happens until then, and why.
        let mut due = None::<(Instant, &str)>;
        loop {
            let next = match due {
                Some((at, why)) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Err(mpsc::RecvTimeoutError::Timeout) => bail!("{why}"),
                    r => r.map_err(|_| mpsc::RecvError),
                },
                None => rx.recv(),
            };
            match next {
                Err(_) | Ok(Do::End | Do::Closed | Do::Answer(false)) => return Ok(()),
                Ok(Do::Came(c, plugged)) => {
                    let name = c.Transmitter().and_then(|t| t.Name()).map(|n| n.to_string()).unwrap_or_default();
                    let name = if name.trim().is_empty() { say!("A phone") } else { name };
                    tracing::info!("a phone is linked, with mouse and keyboard: {}", plugged.is_some());
                    (self.link, self.plugged) = (Some((c, name.clone())), plugged);
                    due = Some((Instant::now() + SHOWS, "The phone is linked, but does not show anything"));
                    tell(News::Asks(name));
                }
                Ok(Do::Picture(s)) => {
                    // It goes on without being seen, as the phone would not wait for the answer.
                    window.show(s);
                    self.pictured = true;
                    due = None;
                }
                Ok(Do::Answer(true)) => {
                    self.agreed = true;
                    if !self.pictured {
                        tell(News::Linking);
                    }
                }
                Ok(Do::Raise) => window.raise(),
                // The phone has ended it, or is out of reach.
                Ok(Do::Gone) => return Ok(()),
                Ok(Do::Broken) => due = Some((Instant::now() + SAYS, "The picture of the phone broke off")),
            }
            if self.agreed && self.pictured && !std::mem::replace(&mut self.seen, true) {
                let name = self.link.as_ref().map_or(NAME, |l| &l.1);
                window.reveal(say!("{}, F11 fills the screen", name));
                if let Some(p) = self.plugged.take() {
                    let (tx, did) = mpsc::channel();
                    let wait = OPENS;
                    thread::Builder::new().name("pointer".into()).spawn(move || {
                        thread::sleep(wait);
                        if let Err(e) = hand_on(&p, &did) {
                            tracing::warn!("the phone does not take mouse and keyboard: {e:#}");
                        }
                    })?;
                    window.hands(tx);
                }
                tell(News::Linked);
            }
        }
    }
}

/// Tells the phone what is done in the window, until that is gone.
fn hand_on(to: &Plugged, did: &mpsc::Receiver<Did>) -> Result<()> {
    to.describe()?;
    // The phone needs a moment for its new devices. Then the pointer goes to where the window
    // takes it to be: the upper left corner.
    thread::sleep(RESTS);
    for _ in 0..3 {
        to.mouse.say(&hands::mouse(0, (-8000, -8000), 0, 0))?;
        thread::sleep(BEAT);
    }
    thread::sleep(RESTS);
    let (mut keys, mut buttons) = (Keys::default(), 0u8);
    let (mut sent, mut failed) = (0u32, 0u32);
    while let Ok(first) = did.recv() {
        let all = std::iter::once(first).chain(did.try_iter()).collect();
        for d in together(all) {
            let r = match d {
                Did::By(x, y) => to.mouse.say(&hands::mouse(buttons, (x, y), 0, 0)),
                Did::Button(n, down) => {
                    buttons = if down { buttons | 1 << n } else { buttons & !(1 << n) };
                    to.mouse.say(&hands::mouse(buttons, (0, 0), 0, 0))
                }
                Did::Wheel(up, right) => to.mouse.say(&hands::mouse(buttons, (0, 0), up as i8, right as i8)),
                Did::Key(k, down) => to.keyboard.say(&keys.key(k, down)),
                Did::Left => {
                    buttons = 0;
                    to.mouse.say(&hands::mouse(0, (0, 0), 0, 0)).and(to.keyboard.say(&keys.none()))
                }
            };
            sent += 1;
            if let Err(e) = r {
                if failed == 0 {
                    tracing::info!("the phone does not hear the mouse: {e}");
                }
                failed += 1;
            }
        }
        thread::sleep(BEAT);
    }
    tracing::info!("the phone was told {sent} things with mouse and keyboard, {failed} did not arrive");
    Ok(())
}

/// Moves that follow each other are one, and so are turns of the wheel.
fn together(all: Vec<Did>) -> Vec<Did> {
    let mut out: Vec<Did> = vec![];
    for d in all {
        match (out.last_mut(), d) {
            (Some(Did::By(x, y)), Did::By(dx, dy)) => (*x, *y) = (*x + dx, *y + dy),
            (Some(Did::Wheel(x, y)), Did::Wheel(dx, dy)) => (*x, *y) = (*x + dx, *y + dy),
            _ => out.push(d),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_moves_are_one_but_stay_in_their_order() {
        let all = vec![Did::By(1, 2), Did::By(3, -1), Did::Button(0, true), Did::By(5, 5), Did::Button(0, false), Did::Wheel(1.0, 0.0), Did::Wheel(1.0, 0.0)];
        assert_eq!(together(all), [Did::By(4, 1), Did::Button(0, true), Did::By(5, 5), Did::Button(0, false), Did::Wheel(2.0, 0.0)]);
    }
}
