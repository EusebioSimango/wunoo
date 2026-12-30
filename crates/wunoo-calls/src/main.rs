//! `wunoo-calls`: brings the sound of a call on a phone to a computer with Windows, and gives it
//! back. To the phone, the computer is a Bluetooth hands-free unit then, like a car.
//!
//! Windows lets only programs do that whose package says so. This one has a package that holds
//! nothing but its name, see `packaging/windows/calls`, so that Wunoo itself stays an ordinary
//! program. Wunoo starts it, reads what it says, a line each, and says "back" when it is enough.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod phone;
#[cfg(windows)]
mod setup;

#[cfg(windows)]
fn main() {
    let mut args = std::env::args().skip(1);
    let (what, name) = (args.next().unwrap_or_default(), args.next().unwrap_or_default());
    // SAFETY: only says something about this program.
    let _ = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() };
    let done = match what.as_str() {
        "look" => phone::look(&name),
        "talk" => phone::talk(&name),
        "leave" => phone::leave(),
        "trust" => setup::trust(),
        "register" => setup::register(),
        "forget" => setup::forget(),
        // Windows starts it with "ring" for every call. Wunoo knows of that already.
        _ => return,
    };
    if let Err(e) = done {
        println!("failed {e:#}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod wait {
    use std::{
        thread::sleep,
        time::{Duration, Instant},
    };

    use anyhow::{Context, Result, bail};
    use windows::core::RuntimeType;
    use windows_future::{AsyncStatus, IAsyncInfo, IAsyncOperation, IAsyncOperationWithProgress};

    fn over(what: &str, i: &IAsyncInfo, most: u64) -> Result<()> {
        let begun = Instant::now();
        while i.Status()? == AsyncStatus::Started {
            if begun.elapsed() > Duration::from_secs(most) {
                let _ = i.Cancel();
                bail!("Windows does not answer: {what}");
            }
            sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// What Windows does in its own time, but for so many seconds at most.
    pub fn soon<T: RuntimeType + 'static>(what: &str, does: windows::core::Result<IAsyncOperation<T>>, most: u64) -> Result<T> {
        use windows::core::Interface;
        let does = does.with_context(|| what.to_string())?;
        over(what, &does.cast()?, most)?;
        does.GetResults().with_context(|| what.to_string())
    }

    pub fn long<T: RuntimeType + 'static, P: RuntimeType + 'static>(what: &str, does: windows::core::Result<IAsyncOperationWithProgress<T, P>>, most: u64) -> Result<T> {
        use windows::core::Interface;
        let does = does.with_context(|| what.to_string())?;
        over(what, &does.cast()?, most)?;
        does.GetResults().with_context(|| what.to_string())
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This is for Windows. Elsewhere, Wunoo does it itself.");
}
