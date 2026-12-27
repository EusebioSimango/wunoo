//! Two fingers on a touchpad that move apart or together. X11 tells of them, but not the library
//! that makes the windows.

use std::thread;

use anyhow::{Result, ensure};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xinput::{self, ConnectionExt as _, Fp1616, XIEventMask},
        xproto::{ChangeWindowAttributesAux, ConnectionExt as _, EventMask},
    },
};

/// The fingers are so many times as far apart after what is one click of the wheel elsewhere, as a
/// logarithm. The same as on the phone, see `Hands.kt`.
const CLICK: f32 = 0.14;
const ALL_MASTERS: u16 = 1;

/// Tells where in the `window` it is, in its dots, and how many clicks of a wheel with Ctrl it is
/// worth. More than 0 is closer. It ends with the window.
pub fn watch(window: u32, tell: impl Fn(f32, f32, f32) + Send + 'static) -> Result<()> {
    let (conn, _) = x11rb::connect(None)?;
    let v = conn.xinput_xi_query_version(2, 4)?.reply()?;
    ensure!((v.major_version, v.minor_version) >= (2, 4), "this display does not know them");
    let pinch = [xinput::GESTURE_PINCH_BEGIN_EVENT, xinput::GESTURE_PINCH_UPDATE_EVENT, xinput::GESTURE_PINCH_END_EVENT];
    let pinch: XIEventMask = pinch.iter().fold(0u32, |all, e| all | 1 << e).into();
    conn.xinput_xi_select_events(window, &[xinput::EventMask { deviceid: ALL_MASTERS, mask: vec![pinch] }])?.check()?;
    conn.change_window_attributes(window, &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY))?.check()?;
    thread::Builder::new().name("pinch".into()).spawn(move || {
        let mut was = 1.0;
        while let Ok(e) = conn.wait_for_event() {
            match e {
                Event::XinputGesturePinchBegin(_) => was = 1.0,
                Event::XinputGesturePinchUpdate(e) => {
                    let now = number(e.scale);
                    if now > 0.0 && now != was {
                        tell(number(e.event_x), number(e.event_y), (now / was).ln() / CLICK);
                        was = now;
                    }
                }
                Event::DestroyNotify(e) if e.window == window => break,
                _ => {}
            }
        }
    })?;
    Ok(())
}

fn number(n: Fp1616) -> f32 {
    n as f32 / 65536.0
}
