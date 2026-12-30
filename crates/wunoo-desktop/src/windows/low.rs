//! Turns all other programs down to next to nothing, and back again.
//!
//! What this computer plays on several devices is heard here later than programs play it, so what they
//! play themselves must not be heard. Silenced programs hand nothing over either. But the volume of a
//! program is a number that its sound is multiplied with, and that sound consists of numbers with a
//! point that floats. So it can be made ten thousand times quieter, which nobody hears under the same
//! at its full volume, and as much louder again without losing anything.
//!
//! Windows remembers the volume of each program, also if that one ends meanwhile, or Wunoo does. So it
//! is written down who is owed theirs, and they get it back as soon as they are there again.

use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use parking_lot::Mutex;
use windows::{
    Win32::{
        Media::Audio::{
            DEVICE_STATE_ACTIVE, IAudioSessionControl, IAudioSessionControl2, IAudioSessionManager2, IAudioSessionNotification, IAudioSessionNotification_Impl,
            IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eRender,
        },
        System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
    },
    core::{Interface, PWSTR, Ref, implement},
};

/// So much is left of the volume of each program.
pub const BY: f32 = 1e-4;
/// A volume below that is one of ours. Nobody can choose one so small by hand.
const OURS: f32 = BY * 1.01;
/// What was handed over so long before a program was seen may already be from it.
pub const HOLD: Duration = Duration::from_millis(40);
/// What is on its way when a program is turned down is over by then.
const SETTLES: Duration = Duration::from_millis(40);
/// If something is too loud, somebody has to look first who that is.
const LOOKS: Duration = Duration::from_millis(250);

struct Now {
    /// They are to be turned down.
    down: bool,
    /// Wakes up the one that sees to it, while there is one.
    wakes: Option<Sender<()>>,
    /// How often it has looked.
    looked: u64,
    /// In between, not all of them were turned down.
    unsure: Option<(Instant, Instant)>,
}

static NOW: Mutex<Now> = Mutex::new(Now { down: false, wakes: None, looked: 0, unsure: None });

/// All other programs are turned down for as long as this is there.
pub struct Low(());

impl Low {
    /// Comes back once they are.
    pub fn new() -> Self {
        turn(true);
        Self(())
    }
}

impl Drop for Low {
    fn drop(&mut self) {
        turn(false);
    }
}

/// Those that Wunoo did not get to give their volume back get it now, or once they are there. Also for
/// when Wunoo ends, as whatever still turns them down may not get to that.
pub fn give_back() {
    let down = NOW.lock().down;
    if down || !owed().is_empty() {
        turn(false);
    }
}

fn turn(down: bool) {
    let before = {
        let mut n = NOW.lock();
        (n.down, n.unsure) = (down, None);
        if n.wakes.as_ref().is_none_or(|w| w.send(()).is_err()) {
            let (tx, rx) = mpsc::channel();
            n.wakes = Some(tx.clone());
            if let Err(e) = thread::Builder::new().name("volumes".into()).spawn(move || run(tx, &rx)) {
                tracing::warn!("nobody turns programs down: {e}");
                n.wakes = None;
                return;
            }
        }
        n.looked
    };
    // One that was just looking may not have seen what was wanted.
    let begun = Instant::now();
    while NOW.lock().looked < before + 2 && begun.elapsed() < Duration::from_secs(2) {
        if let Some(w) = &NOW.lock().wakes {
            let _ = w.send(());
        } else {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Whether what was handed over then is as quiet as it should be.
pub fn is_low(then: Instant) -> bool {
    !NOW.lock().unsure.is_some_and(|(from, to)| (from..=to).contains(&then))
}

/// That was too loud for a program that is turned down.
pub fn is_loud(then: Instant) {
    let mut n = NOW.lock();
    let from = n.unsure.filter(|u| u.1 >= then).map_or(then, |u| u.0);
    n.unsure = Some((from, then + LOOKS));
    if let Some(w) = &n.wakes {
        let _ = w.send(());
    }
}

/// Tells as soon as another program is about to play something.
#[implement(IAudioSessionNotification)]
struct Comes(Sender<()>);

impl IAudioSessionNotification_Impl for Comes_Impl {
    fn OnSessionCreated(&self, _: Ref<'_, IAudioSessionControl>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// The programs on one loudspeaker.
struct On {
    all: IAudioSessionManager2,
    tells: IAudioSessionNotification,
}

impl Drop for On {
    fn drop(&mut self) {
        // SAFETY: it was given to it.
        let _ = unsafe { self.all.UnregisterSessionNotification(&self.tells) };
    }
}

fn run(tx: Sender<()>, rx: &Receiver<()>) {
    let (mut on, mut owes) = (HashMap::new(), owed());
    loop {
        let down = NOW.lock().down;
        if let Err(e) = look(&mut on, &mut owes, down, &tx) {
            tracing::debug!("the volumes of programs: {e:#}");
        }
        {
            let mut n = NOW.lock();
            n.looked += 1;
            if !down && !n.down && owes.is_empty() {
                n.wakes = None;
                return;
            }
        }
        // Windows tells of new ones. This is for those that somebody has turned up by hand.
        let _ = rx.recv_timeout(Duration::from_secs(if down { 1 } else { 30 }));
        while rx.try_recv().is_ok() {}
    }
}

fn look(on: &mut HashMap<String, On>, owes: &mut BTreeSet<String>, down: bool, tx: &Sender<()>) -> Result<()> {
    // SAFETY: as Windows wants it. All threads may use these.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let loud = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut there = vec![];
        for i in 0..loud.GetCount()? {
            let d = loud.Item(i)?;
            let id = text(d.GetId()?);
            if !on.contains_key(&id) {
                let all: IAudioSessionManager2 = d.Activate(CLSCTX_ALL, None)?;
                let tells: IAudioSessionNotification = Comes(tx.clone()).into();
                all.RegisterSessionNotification(&tells)?;
                on.insert(id.clone(), On { all, tells });
            }
            there.push(id);
        }
        on.retain(|id, _| there.contains(id));
        for o in on.values() {
            // It only tells of new ones to those that have asked for all.
            let some = o.all.GetSessionEnumerator()?;
            for i in 0..some.GetCount()? {
                let Ok(s) = some.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                if let Err(e) = one(&s, owes, down) {
                    tracing::debug!("a program keeps its volume: {e:#}");
                }
            }
        }
    }
    Ok(())
}

fn one(s: &IAudioSessionControl2, owes: &mut BTreeSet<String>, down: bool) -> Result<()> {
    // SAFETY: as above, and with numbers from 0 to 1.
    unsafe {
        if s.GetProcessId().unwrap_or(0) == std::process::id() {
            return Ok(());
        }
        let v: ISimpleAudioVolume = s.cast()?;
        let now = v.GetMasterVolume()?;
        let is_down = now <= OURS;
        if down && !is_down {
            let begun = Instant::now();
            if owes.insert(text(s.GetSessionIdentifier()?)) {
                write(owes);
            }
            v.SetMasterVolume(now * BY, std::ptr::null())?;
            let mut n = NOW.lock();
            let from = begun.checked_sub(HOLD).unwrap_or(begun);
            let from = n.unsure.filter(|u| u.1 >= from).map_or(from, |u| u.0.min(from));
            n.unsure = Some((from, Instant::now() + SETTLES));
        } else if !down {
            // Such a small number says itself what it was before.
            if is_down && now > 0.0 {
                v.SetMasterVolume((now / BY).min(1.0), std::ptr::null())?;
            }
            if !owes.is_empty() && owes.remove(&text(s.GetSessionIdentifier()?)) {
                write(owes);
            }
        }
    }
    Ok(())
}

/// # Safety
/// It is one that Windows has given away.
unsafe fn text(p: PWSTR) -> String {
    // SAFETY: as above.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0.cast_const().cast()));
        s
    }
}

fn file() -> PathBuf {
    crate::settings::data_dir().join("turned-down")
}

fn owed() -> BTreeSet<String> {
    fs::read_to_string(file()).unwrap_or_default().lines().map(str::to_string).collect()
}

fn write(owes: &BTreeSet<String>) {
    let _ = file().parent().map(fs::create_dir_all);
    let r = if owes.is_empty() { fs::remove_file(file()) } else { fs::write(file(), owes.iter().map(|o| format!("{o}\n")).collect::<String>()) };
    if let Err(e) = r {
        tracing::warn!("cannot remember whose volume was changed: {e}");
    }
}

/// How loud each program but this one is.
#[cfg(test)]
pub fn volumes() -> Vec<f32> {
    // SAFETY: only asks.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        let m: IAudioSessionManager2 = all.GetDefaultAudioEndpoint(eRender, windows::Win32::Media::Audio::eConsole).unwrap().Activate(CLSCTX_ALL, None).unwrap();
        let all = m.GetSessionEnumerator().unwrap();
        let all = (0..all.GetCount().unwrap()).filter_map(|i| all.GetSession(i).ok()?.cast::<IAudioSessionControl2>().ok());
        all.filter(|s| s.GetProcessId().unwrap_or(0) != std::process::id()).filter_map(|s| s.cast::<ISimpleAudioVolume>().ok()?.GetMasterVolume().ok()).collect()
    }
}
