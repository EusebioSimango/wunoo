//! The second way: Windows says over Wi-Fi Direct that here is a display, and links the phone.
//! Whether it lets a program say so is what has to be found out.

use std::{
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    sync::{Arc, mpsc},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use windows::{
    Devices::{
        Enumeration::{DeviceInformation, DeviceInformationCustomPairing, DevicePairingKinds, DevicePairingProtectionLevel, DevicePairingRequestedEventArgs},
        WiFiDirect::{
            WiFiDirectAdvertisementListenStateDiscoverability, WiFiDirectAdvertisementPublisher, WiFiDirectAdvertisementPublisherStatus,
            WiFiDirectAdvertisementPublisherStatusChangedEventArgs, WiFiDirectConfigurationMethod, WiFiDirectConnectionListener,
            WiFiDirectConnectionParameters, WiFiDirectConnectionRequest, WiFiDirectConnectionRequestedEventArgs, WiFiDirectDevice,
            WiFiDirectInformationElement,
        },
    },
    Foundation::TypedEventHandler,
    Security::Cryptography::CryptographicBuffer,
    core::{Array, Ref},
};

use crate::{
    ours::{self, Seen},
    report::{is_so, say, soon, wait, write},
    window::Window,
};

/// The Wi-Fi Alliance, and of what it has, the wireless display.
const ALLIANCE: [u8; 3] = [0x50, 0x6f, 0x9a];
const DISPLAY: u8 = 10;
/// Belongs to nobody: such numbers are for whoever wants one.
const NOBODY: [u8; 3] = [0x02, 0x57, 0x55];
/// A display that is free, and listens at port 7236: the same that Wunoo says on Linux.
const ABOUT: [u8; 9] = [0, 0, 6, 0, 0x11, 0x1c, 0x44, 0x01, 0x2c];
/// Where the phone waits, unless it says something else.
const DOOR: u16 = 7236;
const PICTURES: u16 = 19000;

struct Offer {
    publisher: WiFiDirectAdvertisementPublisher,
    _listener: WiFiDirectConnectionListener,
    asks: mpsc::Receiver<WiFiDirectConnectionRequest>,
}

impl Drop for Offer {
    fn drop(&mut self) {
        let _ = self.publisher.Stop();
    }
}

impl Offer {
    /// `own`: with a network of its own from the beginning.
    /// `says`: whose word it adds about itself, if any, and which one.
    fn begin(own: bool, says: Option<([u8; 3], u8)>) -> Result<Self> {
        write(&format!("2: with a network of its own: {own}, says: {says:02x?}"));
        let (tx, asks) = mpsc::channel();
        let listener = WiFiDirectConnectionListener::new().context("Windows has no Wi-Fi Direct")?;
        listener
            .ConnectionRequested(&TypedEventHandler::new(move |_, a: Ref<WiFiDirectConnectionRequestedEventArgs>| {
                write("2: a phone asks");
                let _ = tx.send(a.ok()?.GetConnectionRequest()?);
                Ok(())
            }))
            .context("nobody can ask for a link")?;
        let publisher = WiFiDirectAdvertisementPublisher::new()?;
        publisher.StatusChanged(&TypedEventHandler::new(|_, a: Ref<WiFiDirectAdvertisementPublisherStatusChangedEventArgs>| {
            let a = a.ok()?;
            write(&format!("2: visible: {:?} (1 is yes, 3 is refused), {:?} (1 is no Wi-Fi, 2 is in use)", a.Status(), a.Error()));
            Ok(())
        }))?;
        let ad = publisher.Advertisement()?;
        ad.SetListenStateDiscoverability(WiFiDirectAdvertisementListenStateDiscoverability::Intensive)?;
        ad.SetIsAutonomousGroupOwnerEnabled(own)?;
        // A tap on the phone is enough then. Otherwise it asks for a number.
        write(&format!("2: by a tap: {:?}", ad.SupportedConfigurationMethods().and_then(|m| m.Append(WiFiDirectConfigurationMethod::PushButton))));
        if let Some((who, what)) = says {
            let e = WiFiDirectInformationElement::new()?;
            e.SetOui(&CryptographicBuffer::CreateFromByteArray(&who)?)?;
            e.SetOuiType(what)?;
            e.SetValue(&CryptographicBuffer::CreateFromByteArray(&ABOUT)?)?;
            ad.InformationElements()?.Append(&e).context("Windows does not let a program say that it is a display")?;
        }
        publisher.Start().context("Windows does not let a program say that it is a display")?;
        let status = wait(Duration::from_secs(8), || publisher.Status().ok().filter(|s| *s != WiFiDirectAdvertisementPublisherStatus::Created));
        write(&format!("2: status {status:?}, says {:?} things of its own", ad.InformationElements().and_then(|i| i.Size())));
        if status != Some(WiFiDirectAdvertisementPublisherStatus::Started) {
            bail!("Windows does not make this computer visible, or its Wi-Fi cannot do it ({status:?})");
        }
        Ok(Self { publisher, _listener: listener, asks })
    }
}

/// Whether it can be visible at all.
pub fn try_offer(own: bool) -> Result<()> {
    offer(own).map(drop)
}

/// If it is refused, it is good to know whether that is because of the display, or of whose word it
/// is, or of any word, or of the Wi-Fi.
fn offer(own: bool) -> Result<Offer> {
    Offer::begin(own, Some((ALLIANCE, DISPLAY))).inspect_err(|e| {
        write(&format!("2: refused: {e:#}"));
        write(&format!("2: something else of the alliance works: {}", Offer::begin(own, Some((ALLIANCE, 0x7f))).is_ok()));
        write(&format!("2: something of nobody works: {}", Offer::begin(own, Some((NOBODY, 1))).is_ok()));
        write(&format!("2: without saying anything it works: {}", Offer::begin(own, None).is_ok()));
    })
}

/// Whether it came as far as to a picture, or there is nothing more to try.
pub fn run(window: &Window, own: bool) -> Result<bool> {
    let offer = offer(own)?;
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    println!("On the Samsung, swipe down, hold DeX, and choose this computer: '{name}'.");
    println!("It may take a minute to be there. If it does not come, press Enter here.");
    let Some(asked) = wait(Duration::from_secs(180), || offer.asks.try_recv().ok()) else {
        is_so("Was this computer in the list of the phone?");
        return Ok(false);
    };
    say("The phone asks. This takes a moment.");
    let phone = asked.DeviceInformation()?;
    let door = door(&phone).inspect_err(|e| write(&format!("2: nothing is known of the phone: {e}"))).ok().flatten();
    write(&format!("2: the phone says that it can show itself: {}, at {door:?}", door.is_some()));
    let paired = pair(&phone)?;
    let r = linked(window, &phone, door.unwrap_or(DOOR));
    if paired {
        write(&format!("2: forgot the phone: {:?}", soon("forget the phone", phone.Pairing().and_then(|p| p.UnpairAsync()), 15).map(|r| r.Status())));
    }
    r
}

/// Where the phone waits, if it is one that can show itself.
fn door(phone: &DeviceInformation) -> windows::core::Result<Option<u16>> {
    for e in WiFiDirectInformationElement::CreateFromDeviceInformation(phone)? {
        let (mut oui, mut d) = (Array::new(), Array::new());
        CryptographicBuffer::CopyToByteArray(&e.Oui()?, &mut oui)?;
        if *oui != ALLIANCE || e.OuiType()? != DISPLAY {
            continue;
        }
        CryptographicBuffer::CopyToByteArray(&e.Value()?, &mut d)?;
        let mut d = &d[..];
        while let [kind, a, b, rest @ ..] = d {
            let long = usize::from(u16::from_be_bytes([*a, *b])).min(rest.len());
            if let (0, [_, _, a, b, ..]) = (kind, &rest[..long]) {
                return Ok(Some(u16::from_be_bytes([*a, *b])).filter(|p| *p != 0));
            }
            d = &rest[long..];
        }
    }
    Ok(None)
}

fn how() -> windows::core::Result<WiFiDirectConnectionParameters> {
    let p = WiFiDirectConnectionParameters::new()?;
    p.PreferenceOrderedConfigurationMethods()?.Append(WiFiDirectConfigurationMethod::PushButton)?;
    Ok(p)
}

/// Whether it was needed.
fn pair(phone: &DeviceInformation) -> Result<bool> {
    let p = phone.Pairing()?;
    write(&format!("2: paired before: {:?}, can be: {:?}", p.IsPaired(), p.CanPair()));
    if p.IsPaired()? {
        return Ok(false);
    }
    let custom = p.Custom()?;
    custom.PairingRequested(&TypedEventHandler::new(|_: Ref<DeviceInformationCustomPairing>, a: Ref<DevicePairingRequestedEventArgs>| {
        let a = a.ok()?;
        let kind = a.PairingKind()?;
        write(&format!("2: pairs by {kind:?}"));
        if kind == DevicePairingKinds::DisplayPin {
            println!("The phone wants this number: {}", a.Pin()?);
        }
        a.Accept()
    }))?;
    let kinds = DevicePairingKinds::ConfirmOnly | DevicePairingKinds::DisplayPin;
    let r = soon("pair", custom.PairWithProtectionLevelAndSettingsAsync(kinds, DevicePairingProtectionLevel::Default, &how()?), 90)?.Status()?;
    write(&format!("2: paired: {r:?} (0 is yes)"));
    // Some links are there without it. If not, the next step says so.
    Ok(r.0 == 0)
}

fn linked(window: &Window, phone: &DeviceInformation, door: u16) -> Result<bool> {
    let device = soon("link the phone", WiFiDirectDevice::FromIdAsync2(&phone.Id()?, &how()?), 60)?;
    write(&format!("2: linked: {:?} (1 is yes)", device.ConnectionStatus()));
    let _ = device.ConnectionStatusChanged(&TypedEventHandler::new(|d: Ref<WiFiDirectDevice>, _| {
        write(&format!("2: the link: {:?}", d.ok()?.ConnectionStatus()));
        Ok(())
    }));
    let Some((own, to)) = wait(Duration::from_secs(25), || addresses(&device)) else { bail!("The link to the phone has no address") };
    write(&format!("2: this computer is the host: {}", own.octets()[3] == 1));
    let from = UdpSocket::bind(SocketAddrV4::new(own, PICTURES)).context("Another program is a wireless display already")?;
    let seen = Arc::new(Seen::default());
    let showing = ours::Showing::begin(SocketAddrV4::new(to, door), from, window, seen.clone());
    let came = wait(Duration::from_secs(40), || showing.ended().map(Some).or_else(|| (seen.pictures() > 0).then_some(None)));
    write(&format!("2: {seen}"));
    match came {
        Some(None) => {}
        Some(Some(why)) => bail!("{why}"),
        None => bail!("The phone is linked, but no picture came"),
    }
    say("Now look at the window that this program has opened, and use it with mouse and keyboard.");
    say("There is no sound in this test: it only counts what comes.");
    is_so("Do you see DeX in that window?");
    is_so("Does DeX react to clicks in that window?");
    is_so("Do letters arrive in DeX when you click into the window and type?");
    is_so("Did it feel quick?");
    write(&format!("2: {seen}"));
    drop(showing);
    let _ = device.Close();
    Ok(true)
}

/// Its own and that of the phone.
fn addresses(device: &WiFiDirectDevice) -> Option<(Ipv4Addr, Ipv4Addr)> {
    let pairs = device.GetConnectionEndpointPairs().ok()?;
    pairs.into_iter().find_map(|p| {
        let v4 = |h: windows::core::Result<windows::Networking::HostName>| h.ok()?.CanonicalName().ok()?.to_string().parse::<Ipv4Addr>().ok();
        Some((v4(p.LocalHostName())?, v4(p.RemoteHostName())?))
    })
}
