//! Previews of whatever Windows can picture, as in its file manager.

use std::path::Path;

use windows::Win32::{
    Foundation::SIZE,
    Graphics::Gdi::DeleteObject,
    UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY},
};

use super::{programs, wide};

/// A picture of what is in the file.
pub fn picture(file: &Path) -> Option<Vec<u8>> {
    // SAFETY: a name with its end. The picture is ours, and is taken away.
    unsafe {
        let of: IShellItemImageFactory = SHCreateItemFromParsingName(&wide(std::path::absolute(file).ok()?), None).ok()?;
        let b = of.GetImage(SIZE { cx: 512, cy: 512 }, SIIGBF_THUMBNAILONLY).ok()?;
        let p = programs::dots(b);
        let _ = DeleteObject(b.into());
        let mut png = std::io::Cursor::new(vec![]);
        p?.write_to(&mut png, image::ImageFormat::Png).ok()?;
        Some(png.into_inner())
    }
}
