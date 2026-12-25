//! Previews of videos, documents and whatever else this desktop can picture, made by the
//! same helpers as in its file manager. They announce themselves in `thumbnailers` folders.

use std::{
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

/// A broken file must not keep a helper busy forever.
const PATIENCE: Duration = Duration::from_secs(12);

/// A picture of what is in the file, as the helper made it.
pub fn picture(file: &Path) -> Option<Vec<u8>> {
    let kinds = kinds(file.extension()?.to_str()?);
    helpers().iter().filter_map(|h| exec_line(h, kinds)).find_map(|line| run(&line, file))
}

/// The names these kinds of files go by; helpers do not agree on all of them.
fn kinds(extension: &str) -> &'static [&'static str] {
    match extension.to_ascii_lowercase().as_str() {
        "mp4" | "m4v" => &["video/mp4", "video/x-m4v"],
        "mkv" => &["video/x-matroska", "application/x-matroska"],
        "webm" => &["video/webm"],
        "mov" => &["video/quicktime"],
        "3gp" => &["video/3gpp"],
        "avi" => &["video/x-msvideo", "video/avi"],
        "mp3" => &["audio/mpeg"],
        "m4a" => &["audio/mp4", "audio/x-m4a"],
        "flac" => &["audio/flac", "audio/x-flac"],
        "ogg" | "opus" => &["audio/ogg", "audio/x-vorbis+ogg", "audio/x-opus+ogg"],
        "pdf" => &["application/pdf"],
        "heic" | "heif" => &["image/heif", "image/heic"],
        "avif" => &["image/avif"],
        "dng" => &["image/x-adobe-dng"],
        _ => &[],
    }
}

fn helpers() -> Vec<String> {
    let dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty());
    let dirs = dirs.unwrap_or("/usr/local/share:/usr/share".into());
    let own = dirs::data_dir().into_iter();
    let mut found: Vec<_> = own
        .chain(dirs.split(':').map(PathBuf::from))
        .filter_map(|d| std::fs::read_dir(d.join("thumbnailers")).ok())
        .flat_map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "thumbnailer")))
        .collect();
    found.dedup();
    found.iter().filter_map(|p| std::fs::read_to_string(p).ok()).collect()
}

/// The command of a helper, if it takes one of these kinds.
fn exec_line(entry: &str, kinds: &[&str]) -> Option<String> {
    let value = |key: &str| entry.lines().find_map(|l| l.trim().strip_prefix(key)?.trim_start().strip_prefix('='));
    let takes = value("MimeType")?.split(';').any(|m| kinds.contains(&m.trim()));
    takes.then(|| value("Exec").map(|e| e.trim().to_string())).flatten()
}

fn arguments(line: &str, file: &Path, out: &Path) -> Vec<String> {
    let path = file.to_string_lossy();
    let uri: String = path
        .bytes()
        .map(|b| match b {
            b'/' | b'-' | b'.' | b'_' | b'~' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect();
    line.split_whitespace()
        .map(|w| match w.trim_matches('"') {
            "%u" => format!("file://{uri}"),
            "%i" => path.to_string(),
            "%o" => out.to_string_lossy().into_owned(),
            "%s" => "256".into(),
            w => w.replace("%%", "%"),
        })
        .collect()
}

fn run(line: &str, file: &Path) -> Option<Vec<u8>> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    // Ubuntu confines some of these helpers to files called just so. As others can write in
    // that folder too, the file has to be new and ours.
    let unique = format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let out = std::env::temp_dir().join(format!(".gnome_desktop_thumbnail.wunoo-{unique}"));
    let _ = std::fs::remove_file(&out);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&out).ok()?;
    let words = arguments(line, file, &out);
    let (program, args) = words.split_first()?;
    let null = Stdio::null;
    let child = Command::new(program).args(args).stdin(null()).stdout(null()).stderr(null()).spawn();
    let Ok(mut child) = child.inspect_err(|e| tracing::debug!("no {program}: {e}")) else {
        let _ = std::fs::remove_file(&out);
        return None;
    };
    let until = Instant::now() + PATIENCE;
    let done = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let bytes = std::fs::read(&out).ok();
    let _ = std::fs::remove_file(&out);
    bytes.filter(|b| done && !b.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOTEM: &str = "[Thumbnailer Entry]\nTryExec=/usr/bin/totem\nExec=/usr/bin/totem -s %s %u %o\nMimeType=video/mp4;video/webm;\n";

    #[test]
    fn a_helper_is_asked_for_what_it_takes() {
        assert_eq!(exec_line(TOTEM, kinds("MP4")).as_deref(), Some("/usr/bin/totem -s %s %u %o"));
        assert_eq!(exec_line(TOTEM, kinds("pdf")), None);
        assert_eq!(exec_line(TOTEM, kinds("exe")), None);
    }

    #[test]
    fn a_name_stays_one_argument() {
        let args = arguments("t -s %s %u %i %o", Path::new("/v/my trip; ção.mp4"), Path::new("/o.png"));
        let want = ["t", "-s", "256", "file:///v/my%20trip%3B%20%C3%A7%C3%A3o.mp4", "/v/my trip; ção.mp4", "/o.png"];
        assert_eq!(args, want);
    }
}
