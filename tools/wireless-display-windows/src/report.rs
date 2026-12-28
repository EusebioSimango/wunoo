//! What is said to whoever tries it, and what is written down for whoever builds it. Neither the
//! names of devices nor addresses are written.

use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};

struct Report {
    path: PathBuf,
    file: Mutex<Option<File>>,
    begun: Instant,
    lines: Mutex<mpsc::Receiver<String>>,
}

static REPORT: OnceLock<Report> = OnceLock::new();
const NAME: &str = "wunoo-dex-test.txt";

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn begin() {
    // Next to the program, where it is found, or wherever it may be.
    let beside = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join(NAME)));
    let (path, file) = [beside, Some(std::env::temp_dir().join(NAME))]
        .into_iter()
        .flatten()
        .find_map(|p| File::create(&p).ok().map(|f| (p, Some(f))))
        .unwrap_or_default();
    let (tx, lines) = mpsc::channel();
    thread::spawn(move || std::io::stdin().lines().map_while(Result::ok).try_for_each(|l| tx.send(l)));
    let _ = REPORT.set(Report { path, file: Mutex::new(file), begun: Instant::now(), lines: Mutex::new(lines) });
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        write(&format!("it broke: {p}"));
        before(p);
    }));
}

pub fn path() -> &'static Path {
    REPORT.get().map_or(Path::new(""), |r| &r.path)
}

/// Only into the file.
pub fn write(line: &str) {
    let Some(r) = REPORT.get() else { return };
    if let Some(f) = &mut *lock(&r.file) {
        // At once, as it is all that is left if the program ends early.
        let _ = f.write_all(format!("{:7.2} {line}\r\n", r.begun.elapsed().as_secs_f32()).as_bytes());
    }
}

pub fn say(line: &str) {
    println!("{line}");
    if !line.is_empty() {
        write(line);
    }
}

pub fn ask(what: &str) -> String {
    println!("{what}");
    // What was typed before the question is no answer to it.
    while typed().is_some() {}
    let answer = REPORT.get().and_then(|r| lock(&r.lines).recv().ok()).unwrap_or_default().trim().to_string();
    write(&format!("{what} -> {}", if answer.is_empty() { "Enter" } else { &answer }));
    answer
}

pub fn is_so(what: &str) -> bool {
    ask(&format!("{what} (y or n, then Enter)")).to_lowercase().starts_with('y')
}

/// Whether somebody has pressed Enter meanwhile.
pub fn typed() -> Option<String> {
    lock(&REPORT.get()?.lines).try_recv().ok()
}

/// Looks again and again until there is something, it takes too long, or somebody presses Enter.
pub fn wait<T>(most: Duration, mut look: impl FnMut() -> Option<T>) -> Option<T> {
    let begun = Instant::now();
    while begun.elapsed() < most {
        if let Some(t) = look() {
            return Some(t);
        }
        if typed().is_some() {
            write("nobody wanted to wait any longer");
            return None;
        }
        thread::sleep(Duration::from_millis(100));
    }
    write("nothing came in time");
    None
}

/// What Windows does meanwhile. It may never answer, and then nothing else would go on either.
pub fn soon<T: windows::core::RuntimeType + 'static>(what: &str, does: windows::core::Result<windows_future::IAsyncOperation<T>>, most: u64) -> anyhow::Result<T> {
    use anyhow::Context;
    let does = does.with_context(|| format!("Windows does not do this: {what}"))?;
    let begun = Instant::now();
    while does.Status()? == windows_future::AsyncStatus::Started {
        if begun.elapsed() > Duration::from_secs(most) {
            write(&format!("no answer: {what}"));
            let _ = does.Cancel();
            anyhow::bail!("Windows does not answer: {what}");
        }
        thread::sleep(Duration::from_millis(20));
    }
    does.GetResults().with_context(|| format!("Windows could not do this: {what}"))
}
