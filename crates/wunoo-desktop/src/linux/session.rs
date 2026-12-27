//! Locks this computer, sends it to sleep and turns it off, when another device asks for it, and
//! keeps it from locking itself while its screen is seen elsewhere.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use tokio::sync::{mpsc::UnboundedSender, oneshot};
use zbus::{Connection, proxy, zvariant::{OwnedFd, OwnedObjectPath}};

use crate::app::{Input, shelves::News};

#[proxy(interface = "org.freedesktop.login1.Manager", default_service = "org.freedesktop.login1", default_path = "/org/freedesktop/login1")]
trait Manager {
    fn can_suspend(&self) -> zbus::Result<String>;
    fn suspend(&self, interactive: bool) -> zbus::Result<()>;
    fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> zbus::Result<OwnedFd>;
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

#[proxy(interface = "org.freedesktop.login1.User", default_service = "org.freedesktop.login1", default_path = "/org/freedesktop/login1/user/self")]
trait User {
    /// The session at the screen, not one from afar.
    #[zbus(property)]
    fn display(&self) -> zbus::Result<(String, OwnedObjectPath)>;
}

#[proxy(interface = "org.freedesktop.login1.Session", default_service = "org.freedesktop.login1")]
trait Session {
    fn lock(&self) -> zbus::Result<()>;
    fn unlock(&self) -> zbus::Result<()>;
    #[zbus(property)]
    fn locked_hint(&self) -> zbus::Result<bool>;
}

/// GNOME has this, and what descends from it: Cinnamon, MATE, Budgie.
#[proxy(interface = "org.gnome.SessionManager", default_service = "org.gnome.SessionManager", default_path = "/org/gnome/SessionManager")]
trait Desktop {
    fn can_shutdown(&self) -> zbus::Result<bool>;
    fn shutdown(&self) -> zbus::Result<()>;
}

#[proxy(interface = "org.freedesktop.ScreenSaver", default_service = "org.freedesktop.ScreenSaver", default_path = "/org/freedesktop/ScreenSaver")]
trait ScreenSaver {
    fn inhibit(&self, app: &str, why: &str) -> zbus::Result<u32>;
    fn un_inhibit(&self, cookie: u32) -> zbus::Result<()>;
}

/// The screen stays on and open for as long as there is one of these.
pub struct Awake(#[allow(dead_code)] oneshot::Sender<()>);

impl Awake {
    pub fn begin(why: String) -> Self {
        let (end, over) = oneshot::channel();
        tokio::spawn(async move {
            let hold = async {
                let bus = Connection::session().await?;
                let s = ScreenSaverProxy::new(&bus).await?;
                let cookie = s.inhibit("Wunoo", &why).await?;
                // Whoever holds the other end lets it go.
                let _ = over.await;
                s.un_inhibit(cookie).await
            };
            if let Err(e) = hold.await {
                tracing::debug!("the screen may lock while it is seen elsewhere: {e}");
            }
        });
        Self(end)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct State {
    pub locked: bool,
    pub may_sleep: bool,
    pub may_end: bool,
}

/// How long a desktop may take to do as it is told.
const PATIENCE: Duration = Duration::from_secs(3);

/// Where one asks about it. A second instance for development must not lock or suspend the
/// computer it is tried on, so it needs a bus of its own for this.
async fn system() -> Result<Connection> {
    if std::env::var_os("WUNOO_HOME").is_some() && std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS").is_none() {
        bail!("this is only a second instance");
    }
    Ok(Connection::system().await?)
}

async fn session(bus: &Connection) -> Result<SessionProxy<'static>> {
    let (id, path) = UserProxy::new(bus).await?.display().await?;
    if id.is_empty() {
        bail!("nobody is at the screen");
    }
    Ok(SessionProxy::builder(bus).path(path)?.build().await?)
}

/// Tells what can be done here, now and whenever that changes.
pub async fn watch(tx: UnboundedSender<Input>) -> Result<()> {
    let bus = system().await?;
    let s = session(&bus).await?;
    let may_sleep = ManagerProxy::new(&bus).await?.can_suspend().await.is_ok_and(|a| a == "yes");
    let may_end = match Connection::session().await {
        // Not only started to answer this.
        Ok(b) => match DesktopProxy::new(&b).await {
            Ok(d) => d.can_shutdown().await.unwrap_or(false),
            Err(_) => false,
        },
        Err(_) => false,
    };
    let mut changes = s.receive_locked_hint_changed().await;
    let mut last = None;
    loop {
        let now = State { locked: s.locked_hint().await?, may_sleep, may_end };
        if last != Some(now) && tx.send(Input::Session(now)).is_err() {
            return Ok(());
        }
        last = Some(now);
        changes.next().await.context("logind is gone")?;
    }
}

/// Tells before this computer goes to sleep, and when it is awake again.
pub async fn sleeps(tx: UnboundedSender<Input>) -> Result<()> {
    let bus = system().await?;
    let m = ManagerProxy::new(&bus).await?;
    let mut all = m.receive_prepare_for_sleep().await?;
    let tell = async |on| {
        let (done, is_done) = oneshot::channel();
        let _ = tx.send(Input::Shelves(News::Sleeps(on, done)));
        let _ = tokio::time::timeout(PATIENCE, is_done).await;
    };
    let mut next = async || -> Result<bool> { Ok(all.next().await.context("logind is gone")?.args()?.start) };
    while !tx.is_closed() {
        // It waits for as long as somebody has this, but not for more than some seconds.
        let wait = m.inhibit("sleep", "Wunoo", "Takes the folders of other devices away first", "delay").await?;
        while !next().await? {}
        tell(true).await;
        drop(wait);
        while next().await? {}
        tell(false).await;
    }
    Ok(())
}

/// Locks it, or lets whoever is there go on.
pub async fn lock(on: bool) -> Result<()> {
    let bus = system().await?;
    let s = session(&bus).await?;
    if on { s.lock().await? } else { s.unlock().await? }
    let done = async {
        while s.locked_hint().await.is_ok_and(|l| l != on) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    if tokio::time::timeout(PATIENCE, done).await.is_err() {
        // Some desktops do not listen, and others do not say that they did it.
        bail!("was told to {}, but does not say that it did", if on { "lock" } else { "unlock" });
    }
    Ok(())
}

pub async fn sleep() -> Result<()> {
    let bus = system().await?;
    ManagerProxy::new(&bus).await?.suspend(false).await.context("does not go to sleep")
}

/// The desktop shows that it is about to end, and open programs may still say no.
pub async fn end() -> Result<()> {
    let bus = Connection::session().await?;
    let d = DesktopProxy::new(&bus).await?;
    // It only answers once that is decided, or at once if it does not work.
    match tokio::time::timeout(Duration::from_secs(1), d.shutdown()).await {
        Ok(r) => r.context("does not turn off"),
        Err(_) => Ok(()),
    }
}
