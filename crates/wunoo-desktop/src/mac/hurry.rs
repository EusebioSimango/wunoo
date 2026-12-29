//! What brings a screen over gets its turn first. A Mac lets programs doze that nobody looks at.

use objc2::{rc::Retained, runtime::{NSObjectProtocol, ProtocolObject}};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};

/// Lasts for as long as there is one of these.
pub struct Hurry(Retained<ProtocolObject<dyn NSObjectProtocol>>);
// SAFETY: it is only given back, which any thread may do.
unsafe impl Send for Hurry {}

impl Hurry {
    pub fn begin() -> Self {
        let how = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep | NSActivityOptions::LatencyCritical;
        Self(NSProcessInfo::processInfo().beginActivityWithOptions_reason(how, ns_string!("A screen is shown")))
    }
}

impl Drop for Hurry {
    fn drop(&mut self) {
        // SAFETY: it came from there.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}
