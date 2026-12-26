//! What brings a screen over gets its turn first, also when this computer is busy with much else.

use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Duration,
};

use anyhow::Result;
use zbus::Connection;

/// The threads of the network, the one that takes pictures, the one that looks where the
/// pointer is and those for sound. The one of the windows is the first of all.
const THREADS: [&str; 4] = ["wunoo-net", "screen", "pointer", "sound"];
/// Those that play sound are as far ahead of the others.
const AHEAD: i32 = -11;
/// There are only 25 for all programs of a user, and sound needs some of them. Threads that are
/// started by one that is ahead are so, too, without asking.
const MOST: usize = 8;

static HURRIES: AtomicUsize = AtomicUsize::new(0);

/// Lasts for as long as there is one of these.
pub struct Hurry(());

impl Hurry {
    pub fn begin() -> Self {
        HURRIES.fetch_add(1, Relaxed);
        tokio::spawn(async {
            // Some threads begin a little later.
            for wait in [0, 200, 2000] {
                tokio::time::sleep(Duration::from_millis(wait)).await;
                if HURRIES.load(Relaxed) == 0 {
                    return;
                }
                if let Err(e) = ask(threads()).await {
                    tracing::debug!("pictures wait for their turn like all others: {e:#}");
                }
            }
        });
        Self(())
    }
}

impl Drop for Hurry {
    fn drop(&mut self) {
        if HURRIES.fetch_sub(1, Relaxed) == 1 {
            for t in threads() {
                // SAFETY: changes nothing but when it gets its turn. Going back needs nobody's yes.
                unsafe { libc::setpriority(libc::PRIO_PROCESS, t, 0) };
            }
        }
    }
}

/// All that this program has, with their names.
pub fn all() -> impl Iterator<Item = (u32, String)> {
    fs::read_dir("/proc/self/task").into_iter().flatten().flatten().filter_map(|d| {
        let name = fs::read_to_string(d.path().join("comm")).ok()?;
        Some((d.file_name().to_str()?.parse().ok()?, name.trim_end().to_string()))
    })
}

fn threads() -> Vec<u32> {
    all().filter(|(t, name)| *t == std::process::id() || THREADS.contains(&name.as_str())).map(|(t, _)| t).collect()
}

/// Nobody may simply go ahead, but there is a service that lets those who sit here do so.
pub async fn ask(threads: Vec<u32>) -> Result<()> {
    const NAME: &str = "org.freedesktop.RealtimeKit1";
    let bus = Connection::system().await?;
    // SAFETY: only looks.
    let behind = |t: &u32| unsafe { libc::getpriority(libc::PRIO_PROCESS, *t) } > AHEAD;
    let (behind, ahead): (Vec<_>, Vec<_>) = threads.into_iter().partition(behind);
    for t in behind.into_iter().take(MOST.saturating_sub(ahead.len())) {
        let to = (u64::from(t), AHEAD);
        bus.call_method(Some(NAME), "/org/freedesktop/RealtimeKit1", Some(NAME), "MakeThreadHighPriority", &to).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "needs somebody who sits at this computer"]
    async fn pictures_go_first_and_only_while_there_are_any() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let t = std::thread::Builder::new().name("screen".into()).spawn(move || rx.recv()).unwrap();
        let nice = || threads().into_iter().map(|t| unsafe { libc::getpriority(libc::PRIO_PROCESS, t) }).max();
        let before = nice();
        let (a, b) = (Hurry::begin(), Hurry::begin());
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!((threads().len(), nice()), (2, Some(AHEAD)));
        drop(a);
        assert_eq!(nice(), Some(AHEAD));
        drop(b);
        assert!(nice() >= Some(0), "{:?}, {before:?}", nice());
        drop(tx);
        let _ = t.join();
    }
}
