//! Previews of whatever a Mac can picture, as in the Finder.

use std::{path::Path, sync::mpsc, time::Duration};

use block2::RcBlock;
use objc2::{AnyThread, rc::autoreleasepool};
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSError, NSString, NSURL};
use objc2_quick_look_thumbnailing::{QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes, QLThumbnailGenerator, QLThumbnailRepresentation};

use super::programs;

/// Large videos on a slow disk take their time.
const MOST: Duration = Duration::from_secs(10);

/// A picture of what is in the file.
pub fn picture(file: &Path) -> Option<Vec<u8>> {
    let at = std::path::absolute(file).ok()?;
    let (tx, rx) = mpsc::channel();
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(at.to_str()?));
        let size = CGSize { width: 512.0, height: 512.0 };
        let kind = QLThumbnailGenerationRequestRepresentationTypes::Thumbnail;
        let said = RcBlock::new(move |p: *mut QLThumbnailRepresentation, _: *mut NSError| {
            // SAFETY: there is one, or nothing.
            let png = unsafe { p.as_ref() }.and_then(|p| {
                // SAFETY: only asks.
                let i = unsafe { p.CGImage() };
                programs::png(&objc2_app_kit::NSBitmapImageRep::initWithCGImage(objc2_app_kit::NSBitmapImageRep::alloc(), &i))
            });
            let _ = tx.send(png);
        });
        // SAFETY: a file, and a block that any thread may call.
        unsafe {
            let ask = QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(QLThumbnailGenerationRequest::alloc(), &url, size, 1.0, kind);
            QLThumbnailGenerator::sharedGenerator().generateBestRepresentationForRequest_completionHandler(&ask, &said);
        }
        Some(())
    })?;
    rx.recv_timeout(MOST).ok()?
}
