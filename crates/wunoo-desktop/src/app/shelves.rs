//! The folders of other devices among those of this computer, see `linux/mount.rs`: of the ones
//! that somebody has chosen here, for as long as they are there, and of those on which somebody has
//! opened a file just now.

use std::collections::BTreeSet;

use tokio::sync::oneshot;

use super::*;
use crate::linux::mount::Mount;

/// Most devices that are lost are back after a moment, and whoever has a file open there goes on.
const LOST: Duration = Duration::from_secs(60);
/// Folders that are only there because of a file go away once nobody has had one open for so long.
/// Whoever saves a copy of all that is in the user's own folder would save them, too.
const UNUSED: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub(super) struct Shelves {
    /// Devices that let others look through their files, as they said last.
    lend: HashSet<String>,
    all: HashMap<String, Shelf>,
    /// It did not work with these, and would not at once.
    failed: HashSet<String>,
    /// Files were opened there, so they are here for now, even if nobody has chosen that.
    used: HashSet<String>,
    /// Opens as soon as it can.
    wanted: Option<Wanted>,
    asleep: bool,
    count: u64,
}

struct Wanted {
    on: String,
    path: String,
    file: bool,
}

struct Shelf {
    n: u64,
    /// None until it is there.
    mount: Option<Mount>,
    /// Since when that device is away.
    lost: Option<Instant>,
}

pub enum News {
    /// It is there now, or cannot be.
    There(String, u64, Result<Mount>),
    /// Somebody else has taken it away, such as the file manager.
    Gone(String, u64),
    /// A device may have been away for long now.
    Lost,
    /// Maybe nobody has a file open there any more.
    Unused(String, u64),
    /// This computer goes to sleep once that is dealt with, or is awake again.
    Sleeps(bool, oneshot::Sender<()>),
}

/// Waits for programs, so nobody else should.
fn take_down(m: Option<Mount>) -> tokio::task::JoinHandle<()> {
    tokio::task::spawn_blocking(move || drop(m))
}

impl App {
    /// Puts up what should be there now, and takes down what should not.
    pub(super) fn keep_shelves(&mut self) {
        let s = &self.shelves;
        let chosen = |id: &str| (self.settings.shelves.contains(id) || s.used.contains(id)) && !s.asleep;
        let here = |id: &str| self.online().any(|p| p.id == id);
        let over = |id: &str, f: &Shelf| !chosen(id) || (here(id) && !s.lend.contains(id)) || f.lost.is_some_and(|l| l.elapsed() >= LOST);
        let over: Vec<String> = s.all.iter().filter(|(id, f)| over(id, f)).map(|(id, _)| id.clone()).collect();
        let new = |id: &&String| chosen(id) && here(id) && s.lend.contains(*id) && !s.all.contains_key(*id) && !s.failed.contains(*id);
        let new: BTreeSet<String> = self.settings.shelves.iter().chain(&s.used).filter(new).cloned().collect();
        for id in over {
            take_down(self.shelves.all.remove(&id).and_then(|f| f.mount));
            self.shelves.used.remove(&id);
        }
        for id in new {
            self.put_up(id);
        }
    }

    fn put_up(&mut self, id: String) {
        let Some(p) = self.peers.iter().find(|p| p.id == id) else { return };
        // What file managers know it by.
        let sign = match p.kind {
            DeviceKind::Phone => "phone",
            DeviceKind::Tablet => "tablet",
            DeviceKind::Laptop => "laptop",
            DeviceKind::Desktop => "computer",
        };
        self.shelves.count += 1;
        let (n, name, node, tx) = (self.shelves.count, p.name.clone(), self.node.clone(), self.tx.clone());
        self.shelves.all.insert(id.clone(), Shelf { n, mount: None, lost: None });
        tokio::task::spawn_blocking(move || {
            let (peer, news) = (id.clone(), tx.clone());
            let gone = move || drop(news.send(Input::Shelves(News::Gone(peer, n))));
            let m = shelves_dir().and_then(|within| Mount::new(node, &id, &name, sign, &within, gone));
            let _ = tx.send(Input::Shelves(News::There(id, n, m)));
        });
    }

    pub(super) fn on_shelves(&mut self, news: News) {
        match news {
            News::There(id, n, m) => {
                let Some(f) = self.shelves.all.get_mut(&id).filter(|f| f.n == n) else {
                    // Nobody wants it any more.
                    take_down(m.ok());
                    return;
                };
                let error = match m {
                    Ok(m) => {
                        f.mount = Some(m);
                        None
                    }
                    Err(e) => Some(e),
                };
                let wanted = self.shelves.wanted.take_if(|w| w.on == id);
                if error.is_some() {
                    self.shelves.all.remove(&id);
                    self.shelves.used.remove(&id);
                    self.shelves.failed.insert(id.clone());
                } else if self.shelves.used.contains(&id) {
                    self.later(UNUSED, News::Unused(id.clone(), n));
                }
                match (error, wanted) {
                    (None, Some(w)) => self.open_shelf(&id, &w.path),
                    (Some(e), w) => {
                        tracing::warn!("the folders of {} are not here: {e:#}", self.name_of(&id));
                        match w {
                            // Then as a copy.
                            Some(w) if w.file => {
                                if let Ok(name) = self.fetch(&id, w.path) {
                                    self.fetching.push((id, name, Instant::now()));
                                }
                            }
                            Some(_) => self.toast(capital(&format!("{e:#}"))),
                            None => {}
                        }
                    }
                    (None, None) => {}
                }
            }
            News::Gone(id, n) => {
                if self.shelves.all.get(&id).is_some_and(|f| f.n == n) {
                    // Whoever did that does not want to have it there.
                    self.no_shelf(&id);
                }
            }
            // It is looked after each time whether something is to be done.
            News::Lost => {}
            News::Unused(id, n) => {
                let Some(m) = self.shelves.all.get(&id).filter(|f| f.n == n).and_then(|f| f.mount.as_ref()) else { return };
                match UNUSED.checked_sub(m.unused()) {
                    Some(rest) if !rest.is_zero() => self.later(rest, News::Unused(id, n)),
                    _ => drop(self.shelves.used.remove(&id)),
                }
            }
            News::Sleeps(on, done) => {
                self.shelves.asleep = on;
                let down: Vec<_> = if on { self.shelves.all.drain().map(|(_, f)| take_down(f.mount)).collect() } else { vec![] };
                self.shelves.failed.clear();
                tokio::spawn(async move {
                    for d in down {
                        let _ = d.await;
                    }
                    let _ = done.send(());
                });
            }
        }
    }

    pub(super) fn on_shares(&mut self, peer: String, files: bool) {
        if files {
            self.shelves.lend.insert(peer);
        } else {
            self.shelves.lend.remove(&peer);
        }
    }

    pub(super) fn shelf_back(&mut self, peer: &str) {
        self.shelves.failed.remove(peer);
        if let Some(f) = self.shelves.all.get_mut(peer) {
            f.lost = None;
        }
    }

    pub(super) fn shelf_lost(&mut self, peer: &str) {
        let Some(f) = self.shelves.all.get_mut(peer) else { return };
        f.lost = Some(Instant::now());
        self.later(LOST, News::Lost);
    }

    fn later(&self, after: Duration, news: News) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after + Duration::from_millis(100)).await;
            let _ = tx.send(Input::Shelves(news));
        });
    }

    /// Opens a folder of that device in the file manager, where all of them stay from now on.
    pub(super) fn show_shelf(&mut self, on: &str, path: &str) -> Result<()> {
        let name = self.name_of(on);
        if !self.online().any(|p| p.id == on) {
            bail!("{name} is not reachable right now");
        }
        if !self.shelves.lend.contains(on) {
            // An older one says nothing about it.
            bail!("{name} does not let others look through its files, or needs a newer Wunoo for this");
        }
        self.shelves.failed.remove(on);
        if self.settings.shelves.insert(on.into()) {
            self.settings.save(&data_dir());
        }
        self.want(on, path, false);
        Ok(())
    }

    /// Opens a file of that device where it is. False if that cannot be.
    pub(super) fn open_there(&mut self, on: &str, path: &str) -> bool {
        let here = self.online().any(|p| p.id == on);
        if !here || !self.shelves.lend.contains(on) || self.shelves.failed.contains(on) {
            return false;
        }
        self.shelves.used.insert(on.into());
        self.toast(format!("Opening {}", path.rsplit('/').next().unwrap_or_default()));
        self.want(on, path, true);
        true
    }

    fn want(&mut self, on: &str, path: &str, file: bool) {
        if self.shelf(on).is_some() {
            self.open_shelf(on, path);
        } else {
            self.shelves.wanted = Some(Wanted { on: on.into(), path: path.into(), file });
        }
    }

    fn open_shelf(&self, on: &str, path: &str) {
        if let Some(at) = self.shelf(on) {
            open_file(&at.join(path).to_string_lossy());
        }
    }

    /// They are no longer to be there.
    pub(super) fn no_shelf(&mut self, on: &str) {
        self.shelves.wanted.take_if(|w| w.on == on);
        self.shelves.used.remove(on);
        if self.settings.shelves.remove(on) {
            self.settings.save(&data_dir());
        }
    }

    /// Where the folders of that device are on this computer.
    pub(super) fn shelf(&self, on: &str) -> Option<&Path> {
        self.shelves.all.get(on)?.mount.as_ref().map(Mount::path)
    }

    /// Whether they could be.
    pub(super) fn has_shelf(&self, on: &str) -> bool {
        self.shelves.lend.contains(on)
    }

    pub(super) async fn clear_shelves(&mut self) {
        for d in self.shelves.all.drain().map(|(_, f)| take_down(f.mount)).collect::<Vec<_>>() {
            let _ = d.await;
        }
    }
}

/// File managers show in their sidebars only what is in the user's own folder. A second instance
/// for development has one of its own.
fn shelves_dir() -> Result<PathBuf> {
    let within = match std::env::var_os("WUNOO_HOME") {
        Some(d) => Some(PathBuf::from(d)),
        None => dirs::home_dir(),
    };
    Ok(within.context("You have no folder of your own")?.join("Wunoo"))
}

/// What the other devices see of a file while they look through the folders here.
pub(super) struct Previews;
impl wunoo_core::Previewer for Previews {
    fn preview(&self, file: String, side: u32) -> Option<Vec<u8>> {
        small_picture(Path::new(&file), side)
    }
}
