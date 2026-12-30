//! The bin.

use std::{fs, path::{Path, PathBuf}};

use anyhow::{Context, Result, anyhow, ensure};
use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFileManager, NSString, NSURL};

/// Puts a file or folder into it, and says where it is now. Nothing is deleted if it cannot come back.
pub fn put(file: &Path) -> Result<PathBuf> {
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(file.to_str().context("a strange name")?));
        let mut now = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut now))
            .map_err(|e| anyhow!("it cannot go to the bin: {}", e.localizedDescription()))?;
        Ok(now.and_then(|n| n.path()).context("the Mac does not say where it is now")?.to_string().into())
    })
}

/// Takes it out again, to this place, where nothing is.
pub fn take_back(binned: &Path, to: &Path) -> Result<()> {
    ensure!(to.symlink_metadata().is_err(), "something else is there by now");
    Ok(fs::rename(binned, to)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_deleted_comes_back() {
        let dir = std::env::temp_dir().join(format!("wunoo-bin-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("wunoo tries the bin.txt");
        fs::write(&f, "x").unwrap();
        let binned = put(&f).unwrap();
        assert!(!f.exists() && binned.exists(), "{}", binned.display());
        take_back(&binned, &f).unwrap();
        assert!(f.exists() && !binned.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
