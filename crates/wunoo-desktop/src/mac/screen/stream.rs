//! What a Mac hands out of its screen, and of what it plays. It does so with threads of its own, once the
//! user has allowed it in the settings.

use std::{sync::mpsc, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{AnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::ProtocolObject};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::*;
use wunoo_core::say;

/// Another program of the Mac answers.
const MOST: Duration = Duration::from_secs(10);

/// What came next.
pub type Came = Box<dyn Fn(&CMSampleBuffer) + Send + Sync>;

struct Own {
    came: Came,
    over: Box<dyn Fn(String) + Send + Sync>,
}

define_class!(
    // SAFETY: nothing of the class above it is changed.
    #[unsafe(super(NSObject))]
    #[ivars = Own]
    struct Takes;

    unsafe impl NSObjectProtocol for Takes {}

    unsafe impl SCStreamOutput for Takes {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn came(&self, _: &SCStream, what: &CMSampleBuffer, _: SCStreamOutputType) {
            (self.ivars().came)(what);
        }
    }

    unsafe impl SCStreamDelegate for Takes {
        #[unsafe(method(stream:didStopWithError:))]
        fn over(&self, _: &SCStream, why: &NSError) {
            (self.ivars().over)(why.localizedDescription().to_string());
        }
    }
);

/// It goes on until this is dropped.
pub struct Stream {
    stream: Retained<SCStream>,
    _takes: Retained<Takes>,
}
// SAFETY: any thread may end it.
unsafe impl Send for Stream {}

/// What came out of a thread of the Mac, which has given it away.
struct Given<T>(T);
// SAFETY: nobody else has it any more.
unsafe impl<T> Send for Given<T> {}

/// Whether the user lets Wunoo see the screen. If not, the Mac asks them.
fn may() -> Result<()> {
    if CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess() {
        return Ok(());
    }
    bail!(say!("That Mac has to allow it first: Wunoo in System Settings, Privacy & Security, Screen Recording"))
}

fn said(e: *mut NSError) -> Option<String> {
    // SAFETY: there is one, or nothing.
    unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string())
}

impl Stream {
    /// Of the monitor with this number.
    pub fn open(monitor: u32, how: &SCStreamConfiguration, kind: SCStreamOutputType, came: Came, over: impl Fn(String) + Send + Sync + 'static) -> Result<Self> {
        may()?;
        let (tx, rx) = mpsc::channel();
        let answer = RcBlock::new(move |all: *mut SCShareableContent, e: *mut NSError| {
            // SAFETY: there is one, or nothing.
            let _ = tx.send(Given(unsafe { Retained::retain(all) }.ok_or_else(|| said(e).unwrap_or_default())));
        });
        // SAFETY: any thread may ask, and any may be told.
        unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&answer) };
        let all = rx.recv_timeout(MOST).context("the Mac does not say what can be shown")?.0.map_err(|e| anyhow!("the Mac does not show it: {e}"))?;
        let takes = Takes::alloc().set_ivars(Own { came, over: Box::new(over) });
        // SAFETY: as the Mac wants it. The stream holds all that it is given.
        unsafe {
            let takes: Retained<Takes> = msg_send![super(takes), init];
            let on = all.displays().iter().find(|d| d.displayID() == monitor).context("this monitor is gone")?;
            let what = SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &on, &NSArray::new());
            let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &what, how, Some(ProtocolObject::from_ref(&*takes)));
            let queue = DispatchQueue::new("app.wunoo.screen", None);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*takes), kind, Some(&queue))
                .map_err(|e| anyhow!("the Mac does not hand it out: {}", e.localizedDescription()))?;
            let (tx, rx) = mpsc::channel();
            let begun = RcBlock::new(move |e: *mut NSError| drop(tx.send(said(e))));
            stream.startCaptureWithCompletionHandler(Some(&begun));
            if let Some(why) = rx.recv_timeout(MOST).context("the Mac does not begin with it")? {
                bail!("the Mac does not begin with it: {why}");
            }
            Ok(Self { stream, _takes: takes })
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: nobody has to know when that is done.
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}
