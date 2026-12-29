//! How a phone finds this computer as a wireless display, and is linked to it.
//!
//! For that the Wi-Fi of the computer has to say what it is, and only root may tell it to. So a
//! small program of its own does that, and nothing else: `wunoo-display`, in `src/helper`. It is set up
//! once, with the password. It puts back all it has changed once it hears nothing from here any
//! more, whatever happens to Wunoo.

use std::{net::Ipv4Addr, path::Path, process::Stdio};

use anyhow::{Context, Result, bail};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc::{UnboundedSender, unbounded_channel},
};
use wunoo_core::say;

include!("../../helper/words.rs");

/// Nobody but root can change it there.
pub const HELPER: &str = "/usr/lib/wunoo/wunoo-display";
pub const POLICY: &str = "/usr/share/polkit-1/actions/app.wunoo.display.policy";

#[derive(Debug, PartialEq)]
pub enum News {
    /// Phones can find it now.
    Visible,
    /// One wants to show its screen.
    Asks(String),
    Linking,
    Linked { phone: Ipv4Addr, own: Ipv4Addr },
    /// It is over, and why if something went wrong. All is as it was.
    Over(Option<String>),
}

/// This computer is a display, or about to be one, until this is dropped.
pub struct Link(UnboundedSender<bool>);

impl Link {
    pub fn begin(tell: impl Fn(News) + Send + Sync + 'static) -> Self {
        let (tx, mut answers) = unbounded_channel::<bool>();
        tokio::spawn(async move {
            let r = async {
                let mut c = Command::new("pkexec").arg(HELPER).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
                    .with_context(|| say!("This computer has no way to start it (pkexec)"))?;
                let (mut to, from) = (c.stdin.take().context("no way in")?, c.stdout.take().context("no way out")?);
                let mut lines = BufReader::new(from).lines();
                let mut why = None;
                let mut open = true;
                loop {
                    tokio::select! {
                        l = lines.next_line() => match l? {
                            Some(l) => match understand(&l) {
                                Some(News::Over(w)) => why = w,
                                Some(n) => tell(n),
                                None => tracing::info!("the wireless display: {l}"),
                            },
                            None => break,
                        },
                        a = answers.recv(), if open => match a {
                            Some(yes) => drop(to.write_all(if yes { b"yes\n" } else { b"no\n" }).await),
                            None => {
                                // It puts everything back now, and ends then.
                                let _ = to.write_all(b"stop\n").await;
                                open = false;
                            }
                        },
                    }
                }
                Ok::<_, anyhow::Error>(match c.wait().await?.code() {
                    Some(126 | 127) => Some(say!("This computer did not allow it")),
                    _ => why,
                })
            }.await;
            tell(News::Over(r.unwrap_or_else(|e| Some(format!("{e:#}")))));
        });
        Self(tx)
    }

    pub fn answer(&self, yes: bool) {
        let _ = self.0.send(yes);
    }
}

/// One line of what the helper says.
fn understand(line: &str) -> Option<News> {
    let (what, rest) = line.split_once(' ').unwrap_or((line, ""));
    Some(match what {
        "visible" => News::Visible,
        "asks" => News::Asks(rest.into()),
        "linking" => News::Linking,
        "linked" => {
            let (phone, own) = rest.split_once(' ')?;
            News::Linked { phone: phone.parse().ok()?, own: own.parse().ok()? }
        }
        "sorry" => News::Over(Some(rest.into())),
        _ => return None,
    })
}

/// Whether the helper is there, and the one that belongs to this Wunoo.
pub async fn is_set_up() -> bool {
    if !Path::new(POLICY).exists() {
        return false;
    }
    let out = Command::new(HELPER).arg("--version").stdin(Stdio::null()).output().await;
    out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == VERSION)
}

/// Lets the user of this computer start the helper without a password from now on. It takes one now.
pub async fn set_up() -> Result<()> {
    let from = std::env::current_exe()?.with_file_name("wunoo-display");
    if !from.exists() {
        bail!(say!("{} is missing. It belongs to Wunoo", from.display()));
    }
    let out = Command::new("pkexec").args(["/bin/sh", "-c", SET_UP, "sh"]).arg(&from).args([HELPER, POLICY, &policy()]).stdin(Stdio::null()).output().await
        .with_context(|| say!("This computer has no way to ask for an administrator's password (pkexec)"))?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(126 | 127) => bail!(say!("Not set up, as nobody agreed")),
        _ => bail!(say!("That did not work: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

const SET_UP: &str = r#"
set -e
install -D -o root -g root -m 755 "$1" "$2"
umask 022
printf '%s' "$4" > "$3"
"#;

/// Only for whoever sits at this computer. Everybody else needs a password.
pub fn policy() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE policyconfig PUBLIC "-//freedesktop//DTD PolicyKit Policy Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/PolicyKit/1/policyconfig.dtd">
<policyconfig>
  <vendor>Wunoo</vendor>
  <action id="app.wunoo.display">
    <description>Let phones use this computer as a wireless display</description>
    <message>Wunoo needs your password to be a wireless display</message>
    <icon_name>wunoo</icon_name>
    <defaults>
      <allow_any>auth_admin</allow_any>
      <allow_inactive>auth_admin</allow_inactive>
      <allow_active>yes</allow_active>
    </defaults>
    <annotate key="org.freedesktop.policykit.exec.path">{HELPER}</annotate>
  </action>
</policyconfig>
"#
    )
}




#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helper_is_understood() {
        assert_eq!(understand("visible"), Some(News::Visible));
        assert_eq!(understand("asks S21 Ultra of Ana"), Some(News::Asks("S21 Ultra of Ana".into())));
        assert_eq!(understand("linked 192.168.49.1 192.168.49.200"), Some(News::Linked { phone: [192, 168, 49, 1].into(), own: [192, 168, 49, 200].into() }));
        assert_eq!(understand("sorry The Wi-Fi is off"), Some(News::Over(Some("The Wi-Fi is off".into()))));
        assert_eq!(understand("linked nowhere"), None);
        assert_eq!(understand("something new"), None);
    }
}
