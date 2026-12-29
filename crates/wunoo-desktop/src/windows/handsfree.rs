//! Calls of a phone that are talked through on this computer. `wunoo-calls` does it, a program of
//! its own next to this one, see `crates/wunoo-calls`.

use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::Stdio,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{Notify, watch},
    time::timeout,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0},
        System::Threading::{CREATE_NO_WINDOW, GetExitCodeProcess, WaitForSingleObject},
        UI::{
            Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_HIDE,
        },
    },
    core::{PCWSTR, w},
};
use wunoo_core::say;

use super::wide;
use crate::view::Needs;

/// The page asks every three seconds, and little of it changes so fast.
const FRESH: Duration = Duration::from_secs(8);
/// It looks for the phone, connects, and waits for the sound.
const COMES: Duration = Duration::from_secs(100);
const GOES: Duration = Duration::from_secs(8);

/// The call whose sound is here.
struct Live {
    phone: String,
    child: Child,
    say: ChildStdin,
}

static LIVE: tokio::sync::Mutex<Option<Live>> = tokio::sync::Mutex::const_new(None);
/// The phone that has its sound here, as long as that is so.
static HERE: Mutex<Option<String>> = Mutex::new(None);
static NEWS: Notify = Notify::const_new();
type Known = (String, Instant, Option<(String, Needs)>);
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

fn program() -> Result<PathBuf> {
    let at = std::env::current_exe()?.with_file_name("wunoo-calls.exe");
    if !at.exists() {
        bail!(say!("A part of Wunoo is missing here. Install it again to talk in calls on this computer"));
    }
    Ok(at)
}

fn start(what: &[&str]) -> Result<(Child, Lines<BufReader<ChildStdout>>)> {
    let mut c = Command::new(program()?);
    c.args(what).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    c.as_std_mut().creation_flags(CREATE_NO_WINDOW.0);
    let mut child = c.spawn().with_context(|| say!("Windows does not start the part of Wunoo for calls"))?;
    let (out, about) = (child.stdout.take().context("it says nothing")?, child.stderr.take());
    if let Some(a) = about {
        tokio::spawn(async move {
            let mut l = BufReader::new(a).lines();
            while let Ok(Some(l)) = l.next_line().await {
                tracing::debug!("calls: {l}");
            }
        });
    }
    Ok((child, BufReader::new(out).lines()))
}

/// The first line that it says.
async fn answer(l: &mut Lines<BufReader<ChildStdout>>, most: Duration) -> Result<String> {
    let line = timeout(most, l.next_line()).await.with_context(|| say!("Windows does not answer"))??;
    let line = line.with_context(|| say!("The part of Wunoo for calls has ended"))?;
    match line.strip_prefix("failed ") {
        Some(why) => bail!("{why}"),
        None => Ok(line),
    }
}

/// What is missing before calls on `phone` can be talked through here; `None` if nothing is.
pub async fn missing(phone: &str) -> Option<(String, Needs)> {
    if let Some(k) = KNOWN.lock().as_ref().filter(|k| k.0 == phone && k.1.elapsed() < FRESH) {
        return k.2.clone();
    }
    let ask = async {
        let (_child, mut l) = start(&["look", phone])?;
        answer(&mut l, Duration::from_secs(20)).await
    };
    let need = match ask.await {
        Ok(a) if a == "ready" => None,
        Ok(_) => Some((say!("Windows lets a program take calls once an administrator has agreed. It asks you one time"), Needs::Setup)),
        Err(e) => Some((format!("{e:#}"), Needs::Bluetooth)),
    };
    *KNOWN.lock() = Some((phone.into(), Instant::now(), need.clone()));
    need
}

/// An administrator has to agree, once. Windows asks for that itself.
pub async fn set_up() -> Result<()> {
    tokio::task::spawn_blocking(agree).await??;
    let (mut child, mut l) = start(&["register"])?;
    // It says something only if that failed.
    let said = timeout(Duration::from_secs(90), l.next_line()).await.with_context(|| say!("Windows does not answer"))??;
    if let Some(why) = said {
        bail!(say!("Windows did not set up calls: {}", why.trim_start_matches("failed ")));
    }
    let _ = child.wait().await;
    KNOWN.lock().take();
    Ok(())
}

fn agree() -> Result<()> {
    let exe = wide(program()?);
    let mut i = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: w!("trust"),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the texts live until the end of this, and the program that comes back is let go of.
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut i) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                bail!(say!("Calls stay on the phone, as Windows was not allowed to set them up here"));
            }
            return Err(e).with_context(|| say!("Windows does not ask for an administrator"));
        }
        let (waited, mut code) = (WaitForSingleObject(i.hProcess, 60_000), 1);
        let _ = GetExitCodeProcess(i.hProcess, &mut code);
        let _ = CloseHandle(i.hProcess);
        if waited != WAIT_OBJECT_0 || code != 0 {
            bail!(say!("Windows could not set up calls on this computer"));
        }
    }
    Ok(())
}

pub fn open_settings(sound: bool) -> Result<()> {
    Ok(super::programs::open(if sound { "ms-settings:sound" } else { "ms-settings:bluetooth" })?)
}

/// Phones send their sound here only while [`talk`] has asked for it, so there is nothing to stop.
pub async fn leave(_: &str, _: bool, _: bool) {}

pub async fn is_gone(phone: &str) -> bool {
    HERE.lock().as_deref() != Some(phone)
}

/// Wunoo asks no phone by Bluetooth whether it is there on Windows, so the network has to do.
pub async fn answers(_: &str) -> bool {
    false
}

/// Tells when the sound of a call has left.
pub async fn watch(tell: impl Fn() -> bool) -> Result<()> {
    // If Wunoo ended during a call, that phone would go on sending its calls here.
    if let Ok((mut c, _)) = start(&["leave"]) {
        let _ = timeout(Duration::from_secs(20), c.wait()).await;
    }
    while tell() {
        NEWS.notified().await;
    }
    Ok(())
}

pub async fn stay_near(_: watch::Receiver<Vec<String>>) {}

/// Brings the sound of the call on `phone` here, or gives it back.
pub async fn talk(phone: &str, here: bool) -> Result<()> {
    let mut live = LIVE.lock().await;
    if let Some(mut l) = live.take_if(|l| here || l.phone == phone) {
        HERE.lock().take();
        let _ = l.say.write_all(b"back\n").await;
        if timeout(GOES, l.child.wait()).await.is_err() {
            tracing::warn!("the part for calls does not end by itself");
            let _ = l.child.kill().await;
        }
    }
    if !here {
        return Ok(());
    }
    let (mut child, mut lines) = start(&["talk", phone])?;
    let say = child.stdin.take().context("it does not listen")?;
    answer(&mut lines, COMES).await?;
    *HERE.lock() = Some(phone.into());
    *live = Some(Live { phone: phone.into(), child, say });
    let of = phone.to_string();
    tokio::spawn(async move {
        // It ends, or says that the phone has taken the sound back.
        let end = lines.next_line().await;
        tracing::debug!("the sound of the call has left: {end:?}");
        if HERE.lock().take_if(|h| *h == of).is_some() {
            NEWS.notify_one();
        }
    });
    Ok(())
}
