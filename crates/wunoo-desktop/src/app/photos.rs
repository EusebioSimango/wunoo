//! New photos of a phone come here by themselves once somebody wants that, see `Msg::PhotosKeep`.
//! The phone knows which of them this computer has, so nothing is missed while the two are apart.

use std::collections::BTreeMap;

use super::*;
use crate::settings::pictures_dir;

/// Where new photos of the device called `name` go: a folder of its own.
fn folder_for(name: &str, others: &BTreeMap<String, PathBuf>) -> PathBuf {
    let name: String = name.chars().map(|c| if c == '/' || c.is_control() { ' ' } else { c }).collect();
    let name = name.trim().trim_start_matches('.');
    let name = if name.is_empty() { "Phone" } else { name };
    let nth = |n| pictures_dir().join(if n == 1 { name.to_string() } else { format!("{name} {n}") });
    (1..).map(nth).find(|d| !others.values().any(|o| o == d)).unwrap_or_default()
}

/// The one called `name`, if it is among those that were kept in `dir`.
fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    let name = Path::new(name).file_name()?;
    let months = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path());
    months.map(|m| m.join(name)).filter(|p| p.is_file()).max()
}

impl App {
    /// As it was chosen before.
    pub(super) fn go_on_keeping_photos(&self) {
        for (of, into) in &self.settings.keeps_photos {
            self.node.keep_photos(of.clone(), Some(into.clone()));
        }
    }

    /// Each time it is there: this may have changed while it was not.
    pub(super) fn say_if_photos_are_kept(&self, of: &str) {
        if self.is_phone(of) {
            self.node.send(of.into(), Msg::PhotosKeep { on: self.settings.keeps_photos.contains_key(of) });
        }
    }

    pub(super) fn keep_photos(&mut self, of: String, on: bool) {
        if !self.is_phone(&of) || on == self.settings.keeps_photos.contains_key(&of) {
            return;
        }
        if on {
            let into = folder_for(&self.name_of(&of), &self.settings.keeps_photos);
            self.node.keep_photos(of.clone(), Some(into.clone()));
            self.settings.keeps_photos.insert(of.clone(), into);
        } else {
            self.node.keep_photos(of.clone(), None);
            self.settings.keeps_photos.remove(&of);
            self.photos_coming.remove(&of);
        }
        self.settings.save(&settings::data_dir());
        self.say_if_photos_are_kept(&of);
    }

    /// One of the others was removed. Its photos stay, and if it comes back, they are known again.
    pub(super) fn keep_only_photos_of(&mut self, ours: &HashSet<String>) {
        if !self.settings.keeps_photos.keys().all(|p| ours.contains(p)) {
            self.settings.keeps_photos.retain(|p, _| ours.contains(p));
            self.settings.save(&settings::data_dir());
        }
    }

    /// Nobody waits for them, so nothing pops up, unless something is wrong.
    pub(super) fn on_new_photos(&mut self, u: TransferUpdate) {
        let coming = matches!(u.state, TransferState::Active | TransferState::Paused);
        if coming {
            self.photos_coming.insert(u.peer.clone(), u.file_count);
        } else {
            self.photos_coming.remove(&u.peer);
        }
        if let (TransferState::Failed, Some(why)) = (u.state, u.error) {
            self.toast(format!("New photos of {} are not here: {why}", self.name_of(&u.peer)));
        }
    }

    pub(super) fn show_kept_photos(&mut self, of: &str) {
        let Some(dir) = self.settings.keeps_photos.get(of) else { return };
        let _ = std::fs::create_dir_all(dir);
        open_file(&dir.display().to_string());
    }

    /// If this photo is here already, there is no need to get it.
    pub(super) fn kept_photo(&self, of: &str, name: &str) -> Option<PathBuf> {
        find(self.settings.keeps_photos.get(of)?, name)
    }

    /// The phones whose photos can be seen here, or are kept here.
    pub(super) fn keeps(&self) -> Vec<view::Keeps> {
        let shown = |id: &str| self.photos.get(id).is_some_and(|p| p.is_some());
        let mut all: Vec<_> = phones(&self.peers)
            .map(|p| (p, self.settings.keeps_photos.get(&p.id)))
            .filter(|(p, into)| into.is_some() || shown(&p.id))
            .map(|(p, into)| view::Keeps {
                id: p.id.clone(),
                name: p.name.clone(),
                folder: into.map(|d| d.display().to_string()),
                coming: self.photos_coming.get(&p.id).copied().unwrap_or_default(),
            })
            .collect();
        all.sort_by_key(|k| k.name.to_lowercase());
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_phone_has_a_folder_of_its_own() {
        let mut all = BTreeMap::new();
        let first = folder_for("Eva's phone", &all);
        assert_eq!(first.file_name().unwrap(), "Eva's phone");
        all.insert("1".to_string(), first);
        assert_eq!(folder_for("Eva's phone", &all).file_name().unwrap(), "Eva's phone 2");
        // Whatever it calls itself, it stays below the folder for pictures.
        for odd in ["../../etc", "a/../../b", "/", "..", ".hidden", "\n"] {
            let d = folder_for(odd, &all);
            assert_eq!(d.parent().unwrap(), pictures_dir(), "{odd:?}");
            assert!(!d.file_name().unwrap().to_string_lossy().starts_with('.'), "{odd:?}");
        }
    }

    #[test]
    fn one_that_is_here_is_found_by_its_name() {
        let dir = std::env::temp_dir().join(format!("wunoo-photos-{}", std::process::id()));
        for m in ["2026-11", "2026-12"] {
            std::fs::create_dir_all(dir.join(m)).unwrap();
        }
        let one = dir.join("2026-12/IMG_1.jpg");
        std::fs::write(&one, b"1").unwrap();
        assert_eq!(find(&dir, "IMG_1.jpg"), Some(one.clone()));
        assert_eq!(find(&dir, "IMG_2.jpg"), None);
        assert_eq!(find(&dir, "../2026-12/IMG_1.jpg"), Some(one));
        assert_eq!(find(&dir.join("nothing"), "IMG_1.jpg"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
