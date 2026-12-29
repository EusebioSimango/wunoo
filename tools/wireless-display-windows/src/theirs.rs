//! The first way: Windows is the display, and gives its picture and sound to this program.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use windows::{
    ApplicationModel::Core::{CoreApplication, CoreApplicationView},
    Foundation::TypedEventHandler,
    Media::{
        Core::MediaSource,
        Miracast::{
            MiracastReceiver, MiracastReceiverApplySettingsStatus, MiracastReceiverAuthorizationMethod, MiracastReceiverConnection,
            MiracastReceiverDisconnectReason, MiracastReceiverSession, MiracastReceiverSessionStartStatus, MiracastReceiverSettings,
        },
    },
    core::HSTRING,
};

use crate::{
    report::{ask, is_so, lock, say, soon, typed, wait, write},
    window::Window,
};

const NAME: &str = "Wunoo test";

#[derive(Default)]
struct Came {
    connection: Option<MiracastReceiverConnection>,
    source: Option<MediaSource>,
    over: bool,
}

/// Puts back what was set before.
struct Before(MiracastReceiver, Option<MiracastReceiverSettings>);

impl Drop for Before {
    fn drop(&mut self) {
        if let Some(s) = &self.1 {
            let r = soon("put back the settings", self.0.DisconnectAllAndApplySettingsAsync(s), 15);
            write(&format!("1: put back the settings: {:?}", r.map(|r| r.Status())));
        }
    }
}

/// Windows takes no settings from a program while its own "Projecting to this PC" is on.
/// `asks`: somebody is there to switch it off.
fn take(r: &MiracastReceiver, s: &MiracastReceiverSettings, asks: bool) -> Result<bool> {
    let mut again = asks;
    loop {
        let a = soon("take the settings", r.DisconnectAllAndApplySettingsAsync(s), 30)?;
        let status = a.Status()?;
        write(&format!("1: settings: {status:?} (0 is taken, 3 is refused), {:?}", a.ExtendedError()));
        if status == MiracastReceiverApplySettingsStatus::MiracastNotSupported {
            bail!("Windows says that this computer cannot be a wireless display. Is the Wi-Fi on?");
        }
        if status != MiracastReceiverApplySettingsStatus::AccessDenied || !again {
            return Ok(status == MiracastReceiverApplySettingsStatus::Success);
        }
        again = false;
        say("");
        say("Windows itself is set to be a display, and then it lets no program change that.");
        say("Its settings open now, at 'Projecting to this PC'. Please:");
        say("  1. Remember what the first choice there says, to put it back after the test.");
        say("  2. Change it to 'Always off'.");
        let open = std::process::Command::new("explorer").arg("ms-settings:project").spawn();
        write(&format!("1: opened the settings: {}", open.is_ok()));
        ask("Then come back here and press Enter.");
        // Windows needs a moment to stop being one.
        std::thread::sleep(Duration::from_secs(3));
    }
}

/// Listens, if it can. The first is to be kept meanwhile. The last is the name on the phone.
fn listen(came: &Arc<Mutex<Came>>, asks: bool) -> Result<(Before, MiracastReceiverSession, String)> {
    let r = MiracastReceiver::new().context("Windows has no such thing")?;
    look(&r);
    let before = Before(r.clone(), soon("the settings", r.GetCurrentSettingsAsync(), 15).inspect_err(|e| write(&format!("1: no settings: {e:#}"))).ok());
    let s = r.GetDefaultSettings().context("no settings")?;
    s.SetFriendlyName(&HSTRING::from(NAME))?;
    s.SetModelName(&HSTRING::from("Wunoo"))?;
    s.SetModelNumber(&HSTRING::from("1"))?;
    // Somebody has to choose it on the phone, and only while this runs.
    s.SetAuthorizationMethod(MiracastReceiverAuthorizationMethod::None)?;
    s.SetRequireAuthorizationFromKnownTransmitters(false)?;
    let name = if take(&r, &s, asks)? {
        NAME.to_owned()
    } else {
        // What Windows had set before is what the phone gets to see.
        let own = soon("the settings", r.GetCurrentSettingsAsync(), 15).and_then(|s| Ok(s.FriendlyName()?.to_string())).unwrap_or_default();
        write(&format!("1: Windows did not take the settings, and has a name of its own: {}", !own.is_empty()));
        if own.is_empty() { std::env::var("COMPUTERNAME").unwrap_or_default() } else { own }
    };

    // It wants to know the window of an app from the store. This is none.
    let session = match soon("a session without a view", r.CreateSessionAsync(None::<&CoreApplicationView>), 20) {
        Ok(s) => s,
        Err(e) => {
            write(&format!("1: {e:?}"));
            let view = CoreApplication::MainView().context("no session without a view, and there is no view")?;
            soon("a session with a view", r.CreateSessionAsync(&view), 20)?
        }
    };
    session.SetAllowConnectionTakeover(true)?;
    session.SetMaxSimultaneousConnections(1)?;
    let c = came.clone();
    session.ConnectionCreated(&TypedEventHandler::new(move |_, a: windows::core::Ref<windows::Media::Miracast::MiracastReceiverConnectionCreatedEventArgs>| {
        let connection = a.ok()?.Connection()?;
        write(&format!("1: a phone is linked, with a number: {}", a.ok()?.Pin().is_ok_and(|p| !p.is_empty())));
        if let Ok(d) = connection.InputDevices() {
            write(&format!("1: keyboard: {:?}, controller: {:?}", d.Keyboard().and_then(|k| k.SetTransmitInput(true)), d.GameController().and_then(|k| k.SetTransmitInput(true))));
            if let Ok(k) = d.Keyboard() {
                let _ = k.Changed(&TypedEventHandler::new(|k: windows::core::Ref<windows::Media::Miracast::MiracastReceiverKeyboardDevice>, _| {
                    let k = k.ok()?;
                    write(&format!("1: the phone wants the keyboard: {:?}, gets it: {:?}", k.IsRequestedByTransmitter(), k.IsTransmittingInput()));
                    Ok(())
                }));
            }
        }
        lock(&c).connection = Some(connection);
        Ok(())
    }))?;
    let c = came.clone();
    session.MediaSourceCreated(&TypedEventHandler::new(move |_, a: windows::core::Ref<windows::Media::Miracast::MiracastReceiverMediaSourceCreatedEventArgs>| {
        write("1: there is a picture");
        lock(&c).source = Some(a.ok()?.MediaSource()?);
        Ok(())
    }))?;
    let c = came.clone();
    session.Disconnected(&TypedEventHandler::new(move |_, _| {
        write("1: the phone is gone");
        lock(&c).over = true;
        Ok(())
    }))?;
    let a = soon("begin", session.StartAsync(), 30)?;
    write(&format!("1: begun: {:?}, {:?}", a.Status(), a.ExtendedError()));
    if a.Status()? != MiracastReceiverSessionStartStatus::Success {
        bail!("Windows said {:?}, {:?}", a.Status()?, a.ExtendedError()?);
    }
    Ok((before, session, name))
}

fn look(r: &MiracastReceiver) {
    match soon("its status", r.GetStatusAsync(), 15) {
        Ok(s) => write(&format!(
            "1: Wi-Fi: {:?} (3 is good, 2 is so so, 1 is none), listens: {:?}, at most {:?}, known phones: {:?}",
            s.WiFiStatus(),
            s.ListeningStatus(),
            s.MaxSimultaneousConnections(),
            s.KnownTransmitters().and_then(|k| k.Size())
        )),
        Err(e) => write(&format!("1: says nothing about itself: {e:#}")),
    }
}

/// Whether it can listen at all.
pub fn try_listen() -> Result<()> {
    let (before, session, _) = listen(&Arc::default(), false)?;
    look(&before.0);
    session.Close()?;
    Ok(())
}

pub fn run(window: &Window) -> Result<()> {
    let came: Arc<Mutex<Came>> = Arc::default();
    let (before, session, name) = listen(&came, true)?;
    look(&before.0);
    // The name of a computer does not go into the report.
    println!("On the Samsung, swipe down, hold DeX, and choose '{name}' as the display.");
    say("It may take a minute to be there. If it does not come, press Enter here.");
    let source = wait(Duration::from_secs(240), || lock(&came).source.take());
    look(&before.0);
    let Some(source) = source else {
        println!("The name to look for was '{name}'.");
        is_so("Was that name in the list of the phone?");
        let _ = session.Close();
        bail!("No picture came");
    };
    window.show(source, (1920, 1080), None);
    say("Now look at the window that this program has opened, and use it with mouse and keyboard.");
    is_so("Do you see DeX in that window?");
    is_so("Do you hear the sound of the phone here, for example of a video?");
    is_so("Does a pointer move in DeX when you move your mouse over that window?");
    is_so("Do letters arrive in DeX when you click into the window and type?");
    is_so("Did it feel quick?");
    let c = lock(&came).connection.take();
    if let Some(c) = c {
        if let Ok(k) = c.InputDevices().and_then(|d| d.Keyboard()) {
            write(&format!("1: at the end, wants the keyboard: {:?}, gets it: {:?}", k.IsRequestedByTransmitter(), k.IsTransmittingInput()));
        }
        let _ = c.Disconnect(MiracastReceiverDisconnectReason::Finished);
    }
    session.Close()?;
    while typed().is_some() {}
    Ok(())
}
