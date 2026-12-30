//! Phones that are paired by Bluetooth, and the sound of their calls.

use std::{
    io::{BufRead, Write, stdin, stdout},
    sync::mpsc::{Receiver, RecvTimeoutError, channel},
    thread::spawn,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use windows::{
    ApplicationModel::Calls::{
        PhoneCall, PhoneCallAudioDevice, PhoneCallManager, PhoneCallStatus, PhoneLine, PhoneLineTransport, PhoneLineTransportDevice, PhoneLineWatcher, PhoneLineWatcherEventArgs,
    },
    Devices::{
        Bluetooth::BluetoothAdapter,
        Enumeration::{DeviceAccessStatus, DeviceInformation},
        Radios::RadioState,
    },
    Foundation::{Metadata::ApiInformation, TypedEventHandler},
    core::{GUID, HSTRING, h},
};

use crate::{setup, wait::soon};

/// How often it looks where the sound is.
const LOOK: Duration = Duration::from_millis(400);
/// A phone that sleeps takes a while.
const PATIENCE: Duration = Duration::from_secs(16);
/// If Windows says nothing about the call by then, what it said about the phone has to do.
const BLIND: Duration = Duration::from_secs(8);
/// While the sound moves, it is on neither side for a moment.
const STEADY: Duration = Duration::from_secs(2);

struct Phone {
    name: String,
    id: HSTRING,
}

fn tell(what: &str) {
    println!("{what}");
    let _ = stdout().flush();
}

fn phones() -> Result<Vec<Phone>> {
    let ask = PhoneLineTransportDevice::GetDeviceSelectorForPhoneLineTransport(PhoneLineTransport::Bluetooth)?;
    let all = soon("which phones there are", DeviceInformation::FindAllAsyncAqsFilter(&ask), 10)?;
    all.into_iter().map(|d| Ok(Phone { name: d.Name()?.to_string(), id: d.Id()? })).collect()
}

/// The one called `name`, or the only one there is. People rename phones in one place and not in
/// the other.
fn pick(mut all: Vec<Phone>, name: &str) -> Result<Phone> {
    if let Some(i) = all.iter().position(|p| p.name.eq_ignore_ascii_case(name)) {
        return Ok(all.swap_remove(i));
    }
    match all.len() {
        1 => Ok(all.remove(0)),
        0 => bail!("Pair {name} with this computer in the Bluetooth settings first, just once"),
        _ => bail!("Several phones are paired by Bluetooth. Name the right one {name} in the Bluetooth settings"),
    }
}

fn find(name: &str) -> Result<Phone> {
    let radio = soon("Bluetooth", BluetoothAdapter::GetDefaultAsync(), 5).and_then(|a| soon("its radio", a.GetRadioAsync(), 5));
    match radio.and_then(|r| Ok(r.State()?)) {
        Err(e) => {
            eprintln!("no Bluetooth: {e:#}");
            bail!("This computer has no Bluetooth")
        }
        Ok(RadioState::On) => pick(phones()?, name),
        Ok(_) => bail!("Turn on Bluetooth on this computer first"),
    }
}

/// What is missing before calls on that phone can come here: "ready", "setup", or "failed" and why.
pub fn look(name: &str) -> Result<()> {
    find(name)?;
    tell(if setup::has_name() { "ready" } else { "setup" });
    Ok(())
}

/// Lets go of all phones. If this program ended without that, they would go on sending calls here.
pub fn leave() -> Result<()> {
    if !setup::has_name() {
        return Ok(());
    }
    for p in phones()? {
        let d = PhoneLineTransportDevice::FromId(&p.id)?;
        if d.IsRegistered()? {
            d.UnregisterApp()?;
            eprintln!("let go of {}", p.name);
        }
    }
    Ok(())
}

/// The calls that Windows knows of on one phone. Only since Windows 11 it says anything about them.
struct Calls {
    phone: HSTRING,
    lines: Receiver<GUID>,
    known: Vec<PhoneLine>,
    watcher: PhoneLineWatcher,
}

impl Calls {
    fn open(phone: &HSTRING) -> Result<Self> {
        if !ApiInformation::IsTypePresent(h!("Windows.ApplicationModel.Calls.PhoneCall"))? {
            bail!("this Windows says nothing about calls");
        }
        let store = soon("the lines", PhoneCallManager::RequestStoreAsync(), 5)?;
        let watcher = store.RequestLineWatcher()?;
        let (tx, lines) = channel();
        let news = move |_: windows::core::Ref<PhoneLineWatcher>, e: windows::core::Ref<PhoneLineWatcherEventArgs>| {
            if let Some(e) = e.as_ref() {
                let _ = tx.send(e.LineId()?);
            }
            Ok(())
        };
        watcher.LineAdded(&TypedEventHandler::new(news.clone()))?;
        watcher.LineUpdated(&TypedEventHandler::new(news))?;
        watcher.Start()?;
        Ok(Self { phone: phone.clone(), lines, known: vec![], watcher })
    }

    /// The one they talk in, or else any other.
    fn now(&mut self) -> Option<(PhoneCall, PhoneCallStatus)> {
        for id in self.lines.try_iter().collect::<Vec<_>>() {
            let line = soon("a line", PhoneLine::FromIdAsync(id), 3).ok().filter(|l| l.TransportDeviceId().is_ok_and(|i| i == self.phone));
            let Some(l) = line else { continue };
            if !self.known.iter().any(|k| k.Id().is_ok_and(|i| i == id)) {
                eprintln!("the phone has a line");
                self.known.push(l);
            }
        }
        let mut all = vec![];
        for l in &self.known {
            let Ok(r) = soon("the calls", l.GetAllActivePhoneCallsAsync(), 3) else { continue };
            let Ok(calls) = r.AllActivePhoneCalls() else { continue };
            all.extend(calls.into_iter().filter_map(|c| c.Status().ok().map(|s| (c, s))));
        }
        let i = all.iter().position(|c| c.1 == PhoneCallStatus::Talking).unwrap_or(0);
        (i < all.len()).then(|| all.swap_remove(i))
    }
}

impl Drop for Calls {
    fn drop(&mut self) {
        let _ = self.watcher.Stop();
    }
}

/// This program is the hands-free unit of that phone for as long as this is there.
struct Unit(PhoneLineTransportDevice);

impl Drop for Unit {
    fn drop(&mut self) {
        let end = self.0.UnregisterApp();
        eprintln!("let go of the phone: {end:?}");
    }
}

/// Whoever started this has had enough, or is no longer there.
fn enough(rx: &Receiver<()>, wait: Duration) -> bool {
    !matches!(rx.recv_timeout(wait), Err(RecvTimeoutError::Timeout))
}

/// Brings the sound here, says "here", and stays until somebody says "back". Says "over" if the
/// phone has taken it back.
pub fn talk(name: &str) -> Result<()> {
    if !setup::has_name() {
        bail!("Set up calls on this computer first");
    }
    let phone = find(name)?;
    let (tx, back) = channel();
    spawn(move || {
        let _ = stdin().lock().read_line(&mut String::new());
        let _ = tx.send(());
    });
    let d = PhoneLineTransportDevice::FromId(&phone.id).context("Windows does not know that phone any more")?;
    let access = soon("permission for calls", d.RequestAccessAsync(), 60)?;
    eprintln!("access: {access:?}, registered before: {:?}", d.IsRegistered());
    if access != DeviceAccessStatus::Allowed {
        bail!("Windows does not let Wunoo take calls. Allow it in its settings, under Privacy and Phone calls");
    }
    // Whatever was left from the last time.
    if d.IsRegistered()? {
        d.UnregisterApp()?;
    }
    d.RegisterApp().context("Windows does not let Wunoo take calls")?;
    let unit = Unit(d);
    if !unit.0.IsRegistered()? {
        bail!("Windows gives the calls of {name} to another program. If that is Phone Link, turn off calls there");
    }
    let mut calls = Calls::open(&phone.id).inspect_err(|e| eprintln!("{e:#}")).ok();
    let connected = soon("the way to the phone", unit.0.ConnectAsync(), 15).inspect_err(|e| eprintln!("{e:#}")).unwrap_or(false);
    eprintln!("connected: {connected}, sound: {:?}", unit.0.AudioRoutingStatus());

    let begun = Instant::now();
    let (mut here, mut asked, mut away) = (false, None::<Instant>, None::<Instant>);
    let mut before = None;
    while !enough(&back, LOOK) {
        let now = calls.as_mut().and_then(Calls::now);
        let state = now.as_ref().map(|(c, s)| (*s, c.AudioDevice().unwrap_or_default()));
        if state != before {
            eprintln!("after {:?}: {state:?}, sound: {:?}", begun.elapsed(), unit.0.AudioRoutingStatus());
            before = state;
        }
        let talks_there = matches!(state, Some((PhoneCallStatus::Talking, at)) if at != PhoneCallAudioDevice::LocalDevice);
        if !here {
            here = match state {
                Some((PhoneCallStatus::Talking, _)) => !talks_there,
                // The sound comes when it is answered.
                Some(_) => true,
                None => begun.elapsed() > BLIND && (connected || calls.as_ref().is_some_and(|c| !c.known.is_empty())),
            };
            if here {
                tell("here");
            } else if begun.elapsed() > PATIENCE {
                bail!("{name} did not answer by Bluetooth. Check that it is on there, and close by");
            }
        }
        // Not every phone sends it by itself.
        if talks_there && away.is_none() && asked.is_none_or(|t| t.elapsed() > STEADY) {
            asked = Some(Instant::now());
            if let Some((c, _)) = &now {
                let r = c.ChangeAudioDeviceAsync(PhoneCallAudioDevice::LocalDevice);
                eprintln!("asked for the sound: {:?}", soon("the sound", r, 5));
            }
        }
        // Whoever holds the phone has taken it back there.
        away = if here && talks_there { away.or(Some(Instant::now())) } else { None };
        if away.is_some_and(|t| t.elapsed() > STEADY) {
            tell("over");
            return Ok(());
        }
    }
    if let Some((c, PhoneCallStatus::Talking)) = calls.as_mut().and_then(Calls::now) {
        let r = c.ChangeAudioDeviceAsync(PhoneCallAudioDevice::RemoteDevice);
        eprintln!("gave the sound back: {:?}", soon("the sound", r, 3));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_phone_that_is_meant() {
        let phones = |names: &[&str]| names.iter().map(|n| Phone { name: n.to_string(), id: HSTRING::new() }).collect::<Vec<_>>();
        assert_eq!(pick(phones(&["Old", "Pixel 9"]), "pixel 9").unwrap().name, "Pixel 9");
        assert_eq!(pick(phones(&["Renamed"]), "Pixel 9").unwrap().name, "Renamed");
        assert!(pick(phones(&["Old", "Older"]), "Pixel 9").is_err());
        assert!(pick(phones(&[]), "Pixel 9").is_err());
    }
}
