//! "Send with Wunoo", in the menu of the Finder and in that for services of each program that has files. The
//! Mac knows of it from the app's `Info.plist`, and starts Wunoo for it if need be.

use std::path::PathBuf;

use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send, rc::Retained};
use objc2_app_kit::{NSApplication, NSPasteboard};
use objc2_foundation::{NSObject, NSString, NSURL};
use tokio::sync::mpsc::UnboundedSender;

use crate::app::{Action, Input};

pub const SEND: &str = "Send with Wunoo";

define_class!(
    // SAFETY: nothing of the class above it is changed.
    #[unsafe(super(NSObject))]
    #[ivars = UnboundedSender<Input>]
    struct Serves;

    impl Serves {
        /// Its name, and what it is given, are as the Mac wants them for `send` in `Info.plist`.
        #[unsafe(method(send:userData:error:))]
        fn send(&self, what: &NSPasteboard, _: Option<&NSString>, _: *mut *mut NSString) {
            let paths = files(what);
            tracing::debug!("{} files are given to send", paths.len());
            if !paths.is_empty() {
                let _ = self.ivars().send(Input::Ui(Action::SendPaths { paths, to: None }));
            }
        }
    }
);

fn files(on: &NSPasteboard) -> Vec<PathBuf> {
    let kind = NSString::from_str("public.file-url");
    let path = |i: Retained<objc2_app_kit::NSPasteboardItem>| {
        // It may name the file by a number, and not by where it is.
        let url = NSURL::URLWithString(&*i.stringForType(&kind)?)?.filePathURL()?;
        Some(PathBuf::from(url.path()?.to_string()))
    };
    on.pasteboardItems().map(|all| all.iter().filter_map(path).collect()).unwrap_or_default()
}

fn made(tx: UnboundedSender<Input>) -> Retained<Serves> {
    let s = Serves::alloc().set_ivars(tx);
    // SAFETY: as every object begins.
    unsafe { msg_send![super(s), init] }
}

/// From now on it is there for as long as Wunoo runs.
pub fn offer(m: MainThreadMarker, tx: UnboundedSender<Input>) {
    let s = made(tx);
    // SAFETY: it has the method that the Mac calls.
    unsafe { NSApplication::sharedApplication(m).setServicesProvider(Some(&s)) };
    // The Mac does not keep it.
    std::mem::forget(s);
}

#[cfg(test)]
mod tests {
    use objc2::runtime::ProtocolObject;
    use objc2_foundation::NSArray;
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;

    #[test]
    fn files_of_the_finder_are_sent() {
        let dir = std::env::temp_dir().join(format!("wunoo-serves-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let all = ["one, ä.txt", "two.txt"].map(|n| dir.join(n));
        for f in &all {
            std::fs::write(f, "x").unwrap();
        }
        let (tx, mut rx) = unbounded_channel();
        let s = made(tx);
        let board = NSPasteboard::pasteboardWithUniqueName();
        let give = || {
            let none: Option<&NSString> = None;
            // SAFETY: as the Mac calls it.
            unsafe { msg_send![&*s, send: &*board, userData: none, error: std::ptr::null_mut::<*mut NSString>()] }
        };
        let () = give();
        assert!(rx.try_recv().is_err());
        let urls = all.each_ref().map(|f| NSURL::fileURLWithPath(&NSString::from_str(f.to_str().unwrap())));
        // The second as the Finder does it.
        let urls = [ProtocolObject::from_retained(urls[0].clone()), ProtocolObject::from_retained(urls[1].fileReferenceURL().unwrap())];
        board.clearContents();
        assert!(board.writeObjects(&NSArray::from_retained_slice(&urls)));
        let () = give();
        let Ok(Input::Ui(Action::SendPaths { paths, to: None })) = rx.try_recv() else { panic!("nothing is sent") };
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().zip(&all).all(|(a, b)| std::fs::canonicalize(a).unwrap() == std::fs::canonicalize(b).unwrap()), "{paths:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
