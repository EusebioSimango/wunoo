//! The camera of a phone for the programs of this computer: in a call in the browser it is one of
//! those that can be chosen. Windows 11 has a way for that. It needs a part that Windows itself loads
//! (`wunoo-camera`), in a place where only an administrator can change anything. So somebody has to
//! agree once.
//!
//! That part opens a pipe while somebody looks, so a phone is only asked for its camera when
//! somebody needs it.

use std::{
    fs::File,
    io::{self, Write},
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::PathBuf,
    sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use parking_lot::{Condvar, Mutex};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0},
        Media::MediaFoundation::*,
        Security::{
            Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW, PIPE_ACCESS_OUTBOUND},
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx},
            Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE},
            Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RRF_RT_REG_QWORD, RRF_RT_REG_SZ, RegCloseKey, RegDeleteTreeW, RegEnumKeyW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW},
            Threading::{GetExitCodeProcess, WaitForSingleObject},
        },
        UI::{Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW}, WindowsAndMessaging::SW_HIDE},
    },
    core::{HSTRING, PCWSTR, Ref, implement, w},
};
use wunoo_core::{Viewer, say};

use super::wide;
pub use crate::webcam::Card;
use crate::webcam::{AGAIN, HIGH, LINE, NAME, Stage, WIDE};

#[path = "../../../wunoo-camera/src/wire.rs"]
mod wire;

const _: () = assert!(wire::PICTURE == LINE * HIGH && wire::WIDE == WIDE && wire::HIGH == HIGH);

const FILE: &str = "wunoo-camera.dll";

/// The camera, for as long as this lives. Without it no program finds it.
pub struct Webcam {
    stage: Arc<Stage>,
    line: Arc<Line>,
}

/// From the one who makes the pictures to those who take them.
struct Line {
    /// How many there were, and the last one.
    now: Mutex<(u64, Arc<Vec<u8>>)>,
    new: Condvar,
    looks: AtomicUsize,
    over: AtomicBool,
}

impl Webcam {
    /// `None` if this computer has no such camera, see [`set_up`]. `news` is told which program
    /// looks when the first one begins to, with an empty name if that cannot be known, and of
    /// none when the last one is done.
    pub fn open(news: impl Fn(Option<String>) + Send + 'static) -> Result<Option<Self>> {
        if find().is_none() {
            return Ok(None);
        }
        let line = Arc::new(Line { now: Mutex::new((0, Arc::default())), new: Condvar::new(), looks: 0.into(), over: false.into() });
        let to = line.clone();
        let stage = Stage::new(move |p| {
            let mut now = to.now.lock();
            *now = (now.0 + 1, Arc::new(p.to_vec()));
            to.new.notify_all();
            Ok(())
        })?;
        let (tx, rx) = std::sync::mpsc::channel();
        let (l, s) = (line.clone(), stage.clone());
        thread::Builder::new().name("webcam".into()).spawn(move || {
            // SAFETY: once in this thread.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let made = pipe(true).and_then(|p| Ok((p, Shown::new()?)));
            let (pipe, _shown) = match made {
                Ok(m) => m,
                Err(e) => return drop(tx.send(Err(e))),
            };
            tracing::info!("programs can choose \"{NAME}\"");
            let _ = tx.send(Ok(()));
            serve(&l, &s, pipe, news);
        })?;
        rx.recv().context("the camera has ended")??;
        Ok(Some(Self { stage, line }))
    }

    pub fn say(&self, card: Card) {
        self.stage.say(card);
    }

    /// See [`Stage::feed`].
    pub fn feed(&self, begun: impl Fn() + Send + Sync + 'static, over: impl Fn() + Send + Sync + 'static, still: impl Fn(bool) + Send + Sync + 'static) -> Arc<dyn Viewer> {
        self.stage.feed(begun, over, still)
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        self.line.over.store(true, Relaxed);
        self.line.new.notify_all();
        // Whoever waits for the next one gets this.
        let _ = File::open(wire::PIPE);
    }
}

/// The camera as Windows knows it. It is gone with this, also if Wunoo ends in any other way.
struct Shown(IMFVirtualCamera);

impl Shown {
    fn new() -> Result<Self> {
        let class = HSTRING::from(format!("{{{:?}}}", windows::core::GUID::from_u128(wire::CLASS)));
        // SAFETY: the texts live until the end of the call.
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let c = MFCreateVirtualCamera(MFVirtualCameraType_SoftwareCameraSource, MFVirtualCameraLifetime_Session, MFVirtualCameraAccess_CurrentUser, &HSTRING::from(NAME), &class, None)
                .with_context(|| say!("Windows makes no such camera"))?;
            let me = Self(c);
            me.0.Start(None).with_context(|| say!("Windows does not begin with the camera"))?;
            Ok(me)
        }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        // SAFETY: plain calls.
        unsafe {
            let _ = self.0.Remove();
            let _ = self.0.Shutdown();
        }
    }
}

/// One end of the pipe. Only this user, and the service of Windows that has the cameras, may have the
/// other.
fn pipe(first: bool) -> Result<OwnedHandle> {
    let mut who = PSECURITY_DESCRIPTOR::default();
    // SAFETY: what Windows makes of the text is given back below, once the pipe is there.
    unsafe {
        let may = HSTRING::from(format!("D:P(A;;GA;;;SY)(A;;GR;;;LS)(A;;GA;;;{})", super::mount::user()?));
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&may, SDDL_REVISION_1, &mut who, None)?;
        let a = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: who.0, bInheritHandle: false.into() };
        let how = if first { PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE } else { PIPE_ACCESS_OUTBOUND };
        let h = CreateNamedPipeW(&HSTRING::from(wire::PIPE), how, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_REJECT_REMOTE_CLIENTS, 8, wire::PICTURE as u32, 0, 0, Some(&a));
        let e = io::Error::last_os_error();
        LocalFree(Some(HLOCAL(who.0)));
        if h.is_invalid() {
            return Err(e).context("another user of this computer has that camera");
        }
        Ok(OwnedHandle::from_raw_handle(h.0))
    }
}

/// Windows tells which programs have a camera running. It keeps one running itself for a while after the
/// last program has gone, and a phone is not to go on for that.
struct Programs {
    monitor: IMFSensorActivityMonitor,
    now: Arc<Mutex<Using>>,
}

/// The numbers of those that use this camera. None as long as Windows has not named any.
#[derive(Default)]
struct Using(Option<Vec<u32>>);

#[implement(IMFSensorActivitiesReportCallback)]
struct Tells {
    now: Arc<Mutex<Using>>,
    to: std::sync::mpsc::Sender<()>,
}

impl IMFSensorActivitiesReportCallback_Impl for Tells_Impl {
    fn OnActivitiesReport(&self, all: Ref<IMFSensorActivitiesReport>) -> windows::core::Result<()> {
        let all = all.ok()?;
        let mut use_it = vec![];
        // SAFETY: what is given lives until the end of this, and there is so much room.
        unsafe {
            for i in 0..all.GetCount()? {
                let r = all.GetActivityReport(i)?;
                let (mut name, mut n) = ([0u16; 256], 0);
                r.GetFriendlyName(&mut name, &mut n)?;
                // Windows adds to the name that no camera is behind it.
                if !String::from_utf16_lossy(&name[..(n as usize).min(name.len())]).starts_with(NAME) {
                    continue;
                }
                for i in 0..r.GetProcessCount()? {
                    let p = r.GetProcessActivity(i)?;
                    if p.GetStreamingState()?.as_bool() {
                        use_it.push(p.GetProcessId()?);
                    }
                }
            }
        }
        tracing::debug!(programs = use_it.len(), "Windows tells who uses the camera");
        let mut now = self.now.lock();
        if now.0.is_some() || !use_it.is_empty() {
            now.0 = Some(use_it);
            let _ = self.to.send(());
        }
        Ok(())
    }
}

impl Programs {
    fn new(to: std::sync::mpsc::Sender<()>) -> Result<Self> {
        let now = Arc::new(Mutex::new(Using::default()));
        let tells: IMFSensorActivitiesReportCallback = Tells { now: now.clone(), to }.into();
        // SAFETY: plain calls.
        unsafe {
            let monitor = MFCreateSensorActivityMonitor(&tells)?;
            monitor.Start()?;
            Ok(Self { monitor, now })
        }
    }

    /// Whether somebody does, if Windows says so at all.
    fn any(&self) -> Option<bool> {
        self.now.lock().0.as_ref().map(|n| !n.is_empty())
    }
}

impl Drop for Programs {
    fn drop(&mut self) {
        // SAFETY: a plain call.
        let _ = unsafe { self.monitor.Stop() };
    }
}

/// Waits for whoever wants to look, until it is over.
fn serve(l: &Arc<Line>, stage: &Arc<Stage>, mut next: OwnedHandle, news: impl Fn(Option<String>)) {
    let (tx, rx) = std::sync::mpsc::channel();
    let programs = Programs::new(tx.clone()).inspect_err(|e| tracing::debug!("Windows does not tell who uses the camera: {e:#}")).ok();
    // It waits for the next one, while the other looks after those who are there.
    let me = l.clone();
    let waits = thread::Builder::new().name("webcam door".into()).spawn(move || {
        use std::os::windows::io::AsRawHandle;
        loop {
            // SAFETY: it is open.
            let r = unsafe { ConnectNamedPipe(HANDLE(next.as_raw_handle()), None) };
            if me.over.load(Relaxed) {
                return;
            }
            let there = r.is_ok() || r.is_err_and(|e| e.code() == ERROR_PIPE_CONNECTED.to_hresult());
            let new = match pipe(false) {
                Ok(p) => p,
                Err(e) => return tracing::warn!("nobody else can look at the camera: {e:#}"),
            };
            let one = std::mem::replace(&mut next, new);
            if there {
                let (me, tx) = (me.clone(), tx.clone());
                me.looks.fetch_add(1, Relaxed);
                let _ = tx.send(());
                let gives = thread::Builder::new().name("webcam pictures".into()).spawn(move || {
                    let r = give(&me, File::from(one));
                    tracing::debug!("one no longer looks at the camera: {r:?}");
                    me.looks.fetch_sub(1, Relaxed);
                    let _ = tx.send(());
                });
                if gives.is_err() {
                    return;
                }
            }
        }
    });
    if let Err(e) = waits {
        return tracing::warn!("nobody can look at the camera: {e}");
    }
    let mut seen = false;
    while !l.over.load(Relaxed) {
        if seen {
            let _ = rx.recv_timeout(AGAIN);
        } else if rx.recv_timeout(Duration::from_secs(1)).is_err() {
            continue;
        }
        // Windows names them a little after the first picture. Until then, whoever takes any counts.
        let takes = l.looks.load(Relaxed) > 0;
        if let Some(p) = programs.as_ref().filter(|_| !takes) {
            p.now.lock().0 = None;
        }
        let before = std::mem::replace(&mut seen, takes && programs.as_ref().and_then(Programs::any).unwrap_or(true));
        stage.tick(seen);
        if seen != before {
            let who = seen.then(who);
            tracing::debug!(who, "looks at the camera for other programs");
            news(who);
        }
    }
}

fn give(l: &Line, mut to: File) -> io::Result<()> {
    to.write_all(&wire::HELLO)?;
    let mut had = 0;
    while !l.over.load(Relaxed) {
        let p = {
            let mut now = l.now.lock();
            while now.0 == had && !l.over.load(Relaxed) {
                // Then what is there comes once more, so that it is noticed if nobody looks any longer.
                if l.new.wait_for(&mut now, AGAIN * 2).timed_out() {
                    break;
                }
            }
            had = now.0;
            now.1.clone()
        };
        to.write_all(&p)?;
    }
    Ok(())
}

fn value(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (mut b, mut n) = ([0u16; 512], 1024u32);
    // SAFETY: there is so much room.
    let r = unsafe { RegGetValueW(root, &HSTRING::from(key), &HSTRING::from(name), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr().cast()), Some(&mut n)) };
    r.is_ok().then(|| String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]))
}

fn key() -> String {
    format!(r"Software\Classes\CLSID\{{{:?}}}", windows::core::GUID::from_u128(wire::CLASS))
}

/// The part that Windows loads, if somebody has agreed to that.
pub fn find() -> Option<PathBuf> {
    let at = PathBuf::from(value(HKEY_LOCAL_MACHINE, &format!(r"{}\InprocServer32", key()), "")?);
    at.is_file().then_some(at)
}

/// The program that looks, by the name of its file. Windows keeps in mind for each when it has last
/// begun and ended to use a camera. Empty if nobody can tell.
fn who() -> String {
    const ALL: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam\NonPackaged";
    let number = |key: &str, name: &str| {
        let (mut v, mut n) = (0u64, 8u32);
        // SAFETY: there is so much room.
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), RRF_RT_REG_QWORD, None, Some((&raw mut v).cast()), Some(&mut n)) };
        r.is_ok().then_some(v)
    };
    let looks = keys(ALL).into_iter().filter(|k| {
        let at = format!(r"{ALL}\{k}");
        number(&at, "LastUsedTimeStart").is_some_and(|t| t > 0) && number(&at, "LastUsedTimeStop") == Some(0)
    });
    // Wunoo itself may show another camera.
    let mut names = looks.filter_map(|k| Some(called(&k))).filter(|n| n != "Wunoo");
    names.next().unwrap_or_default()
}

/// What there is below that place of what Windows keeps for this user.
fn keys(at: &str) -> Vec<String> {
    let mut all = vec![];
    let mut k = HKEY::default();
    // SAFETY: there is so much room, and it is closed again.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(at), None, KEY_READ, &mut k).is_err() {
            return all;
        }
        let mut b = [0u16; 512];
        while all.len() < 1000 && RegEnumKeyW(k, all.len() as u32, Some(&mut b)).is_ok() {
            all.push(String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]));
        }
        let _ = RegCloseKey(k);
    }
    all
}

/// Windows writes the way to a program with # in it.
fn called(way: &str) -> String {
    let file = way.rsplit('#').next().unwrap_or(way);
    let name = file.strip_suffix(".exe").unwrap_or(file);
    match name.to_lowercase().as_str() {
        "msedge" => say!("Edge"),
        "ms-teams" | "teams" => say!("Teams"),
        "obs64" => "OBS".into(),
        "vlc" => "VLC".into(),
        _ => name.chars().take(1).flat_map(char::to_uppercase).chain(name.chars().skip(1)).collect(),
    }
}

/// Makes the camera known to Windows. That asks for an administrator.
pub async fn set_up() -> Result<()> {
    // SAFETY: a plain call.
    let can = tokio::task::spawn_blocking(|| unsafe { MFIsVirtualCameraTypeSupported(MFVirtualCameraType_SoftwareCameraSource) }).await?;
    if !can.is_ok_and(|c| c.as_bool()) {
        bail!(say!("This needs Windows 11"));
    }
    tokio::task::spawn_blocking(|| agree("on")).await??;
    if find().is_none() {
        bail!(say!("Windows does not know the camera yet. Restart the computer"));
    }
    Ok(())
}

/// As if it had never been there.
pub async fn take_away() -> Result<()> {
    tokio::task::spawn_blocking(|| agree("off")).await?
}

/// When Wunoo goes from this computer. Nothing of it stays where only an administrator can take it
/// away, if there is one at hand.
pub fn forget() {
    if find().is_some() && let Err(e) = agree("off") {
        eprintln!("The camera is still known to Windows: {e:#}");
    }
}

fn agree(what: &str) -> Result<()> {
    let (exe, what) = (wide(std::env::current_exe()?), HSTRING::from(format!("camera-for-all {what}")));
    let mut i = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(what.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the texts live until the end of this, and the program that comes back is let go of.
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut i) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                bail!(say!("Not set up, as nobody agreed"));
            }
            return Err(e).with_context(|| say!("Windows does not ask for an administrator"));
        }
        let (waited, mut code) = (WaitForSingleObject(i.hProcess, 60_000), 1);
        let _ = GetExitCodeProcess(i.hProcess, &mut code);
        let _ = CloseHandle(i.hProcess);
        if waited != WAIT_OBJECT_0 || code != 0 {
            bail!(say!("Windows could not set up the camera"));
        }
    }
    Ok(())
}

/// What an administrator does for all users. The part goes to where programs of all users are: Windows
/// runs it for everybody, so nobody else may change it.
pub fn for_all(on: bool) -> Result<()> {
    let within = PathBuf::from(std::env::var_os("ProgramFiles").with_context(|| say!("Windows has no place for programs"))?).join("Wunoo camera");
    let to = within.join(FILE);
    if !on {
        // SAFETY: only a name.
        let r = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, &HSTRING::from(key())) };
        if r.is_err() && r != ERROR_FILE_NOT_FOUND {
            r.ok()?;
        }
        clear(&to);
        let _ = std::fs::remove_dir(&within);
        return Ok(());
    }
    let from = std::env::current_exe()?.with_file_name(FILE);
    std::fs::create_dir_all(&within)?;
    clear(&to);
    std::fs::copy(&from, &to).with_context(|| say!("{} is missing", from.display()))?;
    let set = |sub: &str, name: PCWSTR, v: &str| {
        let v: Vec<u16> = v.encode_utf16().chain([0]).collect();
        // SAFETY: the text is as long as said.
        unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, &HSTRING::from(format!("{}{sub}", key())), name, REG_SZ.0, Some(v.as_ptr().cast()), v.len() as u32 * 2) }.ok()
    };
    set("", PCWSTR::null(), NAME)?;
    set(r"\InprocServer32", PCWSTR::null(), &to.to_string_lossy())?;
    set(r"\InprocServer32", w!("ThreadingModel"), "Both")?;
    Ok(())
}

/// Windows may still have it open. Then it gets another name, and goes when the computer starts again.
fn clear(at: &std::path::Path) {
    if !at.exists() || std::fs::remove_file(at).is_ok() {
        return;
    }
    for i in 0..100 {
        let old = at.with_extension(format!("old{i}"));
        if !old.exists() && std::fs::rename(at, &old).is_ok() {
            // SAFETY: only a name.
            let _ = unsafe { MoveFileExW(&wide(&old), None, MOVEFILE_DELAY_UNTIL_REBOOT) };
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{ptr, sync::mpsc::channel, time::Instant};

    use openh264::{OpenH264API, encoder::{Encoder, EncoderConfig}, formats::YUVBuffer};
    use wunoo_core::Picture;

    use super::*;

    /// The camera, as any other program finds it.
    unsafe fn camera() -> Option<(IMFActivate, IMFMediaSource)> {
        unsafe {
            let mut a = None;
            MFCreateAttributes(&mut a, 1).unwrap();
            let a = a.unwrap();
            a.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID).unwrap();
            let (mut all, mut n) = (ptr::null_mut(), 0);
            MFEnumDeviceSources(&a, &mut all, &mut n).unwrap();
            // Each of them is let go of, and so is what is made of it, or Windows thinks that somebody needs it.
            let found: Vec<_> = (0..n as usize).filter_map(|i| all.add(i).read()).collect();
            windows::Win32::System::Com::CoTaskMemFree(Some(all.cast_const().cast()));
            for d in found {
                let mut b = [0; 200];
                d.GetString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut b, None).unwrap();
                let name = String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap()]);
                println!("there is a camera called {name}");
                // Windows says after it what it is, in its own language.
                if name.starts_with(NAME) {
                    // It may be going away at this moment.
                    let source = d.ActivateObject().inspect_err(|e| println!("but it is not to be had: {e}")).ok()?;
                    return Some((d, source));
                }
            }
            None
        }
    }

    unsafe fn read(from: &IMFSourceReader) -> Vec<u8> {
        loop {
            let (mut flags, mut s) = (0, None);
            unsafe {
                from.ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0, None, Some(&mut flags), None, Some(&mut s)).unwrap();
                assert_eq!(flags & MF_SOURCE_READERF_ERROR.0 as u32, 0);
                let Some(s) = s else { continue };
                let b = s.ConvertToContiguousBuffer().unwrap();
                let (mut p, mut n) = (ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n)).unwrap();
                let all = std::slice::from_raw_parts(p, n as usize).to_vec();
                b.Unlock().unwrap();
                return all;
            }
        }
    }

    /// Needs Windows 11, and `wunoo camera-for-all on` by an administrator before.
    #[test]
    #[ignore = "needs the camera"]
    fn other_programs_see_it() {
        let _ = tracing_subscriber::fmt().with_env_filter("wunoo=debug").with_test_writer().try_init();
        let looks = |n: usize| unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
            let (_, source) = camera().expect("no program finds it");
            let r = MFCreateSourceReaderFromMediaSource(&source, None).unwrap();
            (0..n).for_each(|_| drop(read(&r)));
        };
        // This is the other program, see below. It ends as programs do: at once.
        if std::env::var_os("WUNOO_LOOKS").is_some() {
            looks(30);
            std::process::exit(0);
        }
        let (tx, news) = channel();
        println!("it is at {:?}", find());
        let begin = Instant::now();
        let cam = Webcam::open(move |who| drop(tx.send(who))).unwrap().expect("nobody has agreed");
        println!("it is there after {:?}", begin.elapsed());
        assert!(news.recv_timeout(Duration::from_secs(1)).is_err(), "nobody looks yet");
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
            let (one, source) = camera().expect("no program finds it");
            let r = MFCreateSourceReaderFromMediaSource(&source, None).unwrap();
            let t = MFCreateMediaType().unwrap();
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).unwrap();
            r.SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &t).unwrap();
            let until = |what: &str, right: &dyn Fn(&[u8]) -> bool| {
                let (begin, mut n) = (Instant::now(), 0);
                loop {
                    let p = read(&r);
                    n += 1;
                    if right(&p) {
                        return println!("{what}: picture {n}, after {:?}", begin.elapsed());
                    }
                    assert!(begin.elapsed() < Duration::from_secs(8), "{what}: not there, {:?}", &p[..8]);
                }
            };
            // Its brightness stands in every second place there.
            let same = |p: &[u8], c: Card| p[..WIDE * HIGH].iter().zip(c.picture().as_chunks::<2>().0).all(|(a, b)| *a == b[0]);
            until("the first card", &|p| same(p, Card::Away));
            println!("looks: {:?}", news.recv_timeout(Duration::from_secs(5)).unwrap());
            cam.say(Card::Asks);
            until("the next card", &|p| same(p, Card::Asks));

            let (tx, told) = channel();
            let viewer = cam.feed(move || tx.send("begun").unwrap(), || (), |_| ());
            let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), EncoderConfig::new()).unwrap();
            for light in [60u8, 180] {
                let mut yuv = vec![light; WIDE * HIGH];
                yuv.resize(WIDE * HIGH * 3 / 2, 128);
                let data = encoder.encode(&YUVBuffer::from_vec(yuv, WIDE, HIGH)).unwrap().to_vec();
                assert!(viewer.on_picture(Picture { width: WIDE as u16, height: HIGH as u16, key: light == 60, hevc: false, half: false, data }, true));
                until("a picture of the phone", &|p| p[..WIDE * HIGH].iter().all(|l| l.abs_diff(light) < 4));
            }
            assert_eq!(told.try_recv(), Ok("begun"));
            let begin = Instant::now();
            (0..60).for_each(|_| drop(read(&r)));
            println!("60 pictures in {:?}", begin.elapsed());
            until("that the link broke", &|p| same(p, Card::Lost));
            drop(r);
            let _ = source.Shutdown();
            let _ = one.ShutdownObject();
        }
        let begin = Instant::now();
        println!("{:?} after {:?}, once this one has let go of it", news.recv_timeout(Duration::from_secs(10)), begin.elapsed());
        let begin = Instant::now();
        let me = std::env::current_exe().unwrap();
        let o = std::process::Command::new(me).args(["--ignored", "windows::webcam::tests::other_programs_see_it"]).env("WUNOO_LOOKS", "1").status().unwrap();
        assert!(o.success());
        println!("another program has looked for {:?}", begin.elapsed());
        let begin = Instant::now();
        let mut last = Some(String::new());
        while begin.elapsed() < Duration::from_secs(15) && last.is_some() {
            if let Ok(n) = news.recv_timeout(Duration::from_secs(1)) {
                println!("{n:?} after {:?}", begin.elapsed());
                last = n;
            }
        }
        assert_eq!(last, None, "it is not noticed that nobody looks any more");
        drop(cam);
        let begin = Instant::now();
        while unsafe { camera() }.is_some() {
            assert!(begin.elapsed() < Duration::from_secs(10), "it is still offered");
            thread::sleep(Duration::from_millis(200));
        }
    }
}
