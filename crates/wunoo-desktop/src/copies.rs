//! Pictures that were copied, on their way to the clipboards of the other devices and from them.

use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use image::{
    DynamicImage, ExtendedColorType::Rgba8, GenericImageView, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits, Rgba, RgbaImage,
    codecs::{jpeg::JpegEncoder, png::{CompressionType, FilterType, PngEncoder}},
};
use wunoo_core::MOST_COPIED;

/// Whatever is larger may lose a little, if that makes it much smaller.
const SHARP: usize = 2 << 20;
/// How large it is in small, at most.
const GLIMPSE: u32 = 256;
/// Nobody has a screen or a camera that makes more dots.
const MOST: u32 = 20_000;
/// Nor does anybody paste a file that is larger.
const MOST_READ: u64 = 100 << 20;

pub struct Packed {
    pub kind: &'static str,
    /// Less than it had, if it was too large.
    pub size: (u32, u32),
    pub bytes: Vec<u8>,
    pub glimpse: Vec<u8>,
}

/// On a screen most dots are like the one beside them, and in a photo hardly any is.
fn is_photo(p: &RgbaImage) -> bool {
    let all = p.as_raw().as_chunks::<4>().0;
    let same = all.windows(2).filter(|w| w[0] == w[1]).count();
    // Of an icon nothing should be lost, nor where one can see through it.
    all.len() > 256 * 256 && same * 5 < all.len() && all.iter().all(|d| d[3] == 255)
}

/// `dots`: four bytes for each.
pub fn pack(size: (u32, u32), dots: Vec<u8>) -> Result<Packed> {
    pack_within(MOST_COPIED, size, dots)
}

/// None if there is something else in that file.
pub fn pack_file(path: &Path) -> Result<Option<Packed>> {
    // It may be something that is no file, and never ends.
    let there = std::fs::metadata(path)?;
    if !there.is_file() || there.len() > MOST_READ {
        return Ok(None);
    }
    let (mut from, mut bytes) = (File::open(path)?, vec![]);
    from.by_ref().take(64).read_to_end(&mut bytes)?;
    let Ok(format) = image::guess_format(&bytes) else { return Ok(None) };
    from.take(MOST_READ).read_to_end(&mut bytes)?;
    let (size, dots) = unpack(&bytes)?;
    let kind = match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        _ => return pack(size, dots).map(Some),
    };
    if bytes.len() > SHARP {
        return pack(size, dots).map(Some);
    }
    // Every device knows it as it is.
    let all = RgbaImage::from_raw(size.0, size.1, dots).context("a picture without all of its dots")?;
    Ok(Some(Packed { kind, size, bytes, glimpse: glimpse(all.into())? }))
}

fn glimpse(p: DynamicImage) -> Result<Vec<u8>> {
    let small = if p.width().max(p.height()) > GLIMPSE { p.thumbnail(GLIMPSE, GLIMPSE) } else { p };
    pressed(&small, 70)
}

fn pack_within(most: usize, size: (u32, u32), dots: Vec<u8>) -> Result<Packed> {
    let all = RgbaImage::from_raw(size.0, size.1, dots).context("a picture without all of its dots")?;
    let photo = is_photo(&all);
    let (mut bytes, mut kind) = (vec![], "image/png");
    if !photo {
        // It takes a moment longer than it must, for all those who wait for it on a slow link.
        PngEncoder::new_with_quality(&mut bytes, CompressionType::Default, FilterType::Adaptive).write_image(&all, size.0, size.1, Rgba8)?;
    }
    let mut all = DynamicImage::from(all);
    if photo || bytes.len() > SHARP.min(most) {
        let p = pressed(&all, 92)?;
        // Or there is a photo somewhere in it. Text would not become smaller by that.
        if photo || p.len() < bytes.len() / 2 {
            (bytes, kind) = (p, "image/jpeg");
        }
    }
    // A smaller one is better than none.
    while bytes.len() > most && all.width().min(all.height()) > 1 {
        all = all.thumbnail(all.width() * 3 / 4, all.height() * 3 / 4);
        (bytes, kind) = (pressed(&all, 88)?, "image/jpeg");
    }
    Ok(Packed { kind, size: all.dimensions(), bytes, glimpse: glimpse(all)? })
}

/// On white, where one can see through it.
fn pressed(p: &DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let mut on = RgbaImage::from_pixel(p.width(), p.height(), Rgba([255; 4]));
    image::imageops::overlay(&mut on, p, 0, 0);
    let mut to = vec![];
    JpegEncoder::new_with_quality(&mut to, quality).encode_image(&DynamicImage::from(on).to_rgb8())?;
    Ok(to)
}

/// How wide and high it is, and its dots.
pub fn unpack(bytes: &[u8]) -> Result<((u32, u32), Vec<u8>)> {
    let mut r = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(MOST), Some(MOST));
    r.limits(limits);
    let mut d = r.into_decoder()?;
    // Phones lay a photo on its side, and say how to turn it.
    let turned = d.orientation()?;
    let mut p = DynamicImage::from_decoder(d)?;
    p.apply_orientation(turned);
    let size = p.dimensions();
    ensure!(size.0 > 0 && size.1 > 0, "an empty picture");
    Ok((size, p.into_rgba8().into_raw()))
}

/// As PNG, which all programs here can paste. Whatever is no picture does not get that far.
pub fn as_png(bytes: Vec<u8>) -> Result<Vec<u8>> {
    let (size, dots) = unpack(&bytes)?;
    if image::guess_format(&bytes)? == ImageFormat::Png { Ok(bytes) } else { png(size, &dots) }
}

/// It stays here, so it is made as fast as possible, and may be large.
pub fn png(size: (u32, u32), dots: &[u8]) -> Result<Vec<u8>> {
    let mut to = vec![];
    PngEncoder::new_with_quality(&mut to, CompressionType::Fast, FilterType::Adaptive).write_image(dots, size.0, size.1, Rgba8)?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_screen_shows_stays_as_it_is_and_a_photo_becomes_small() {
        // Lines, as text has them.
        let screen: Vec<u8> = (0..1200 * 800).flat_map(|i| if i % 7 == 0 { [20, 30, 40, 255] } else { [250, 250, 250, 255] }).collect();
        let p = pack((1200, 800), screen.clone()).unwrap();
        assert_eq!(p.kind, "image/png");
        assert!(p.bytes.len() < 200_000 && p.glimpse.len() < 30_000, "{} {}", p.bytes.len(), p.glimpse.len());
        assert_eq!(unpack(&p.bytes).unwrap(), ((1200, 800), screen));
        assert_eq!(unpack(&p.glimpse).unwrap().0, (256, 171));

        // No dot like the one beside it, but none far from it either.
        let photo: Vec<u8> = (0..1600u32 * 1200).flat_map(|i| {
            let (x, y, n) = (i % 1600, i / 1600, (i.wrapping_mul(2_654_435_761) >> 28) as u8);
            [(x / 8) as u8 + n, (y / 6) as u8 + n, 90 + n, 255]
        }).collect();
        let p = pack((1600, 1200), photo).unwrap();
        assert_eq!(p.kind, "image/jpeg");
        assert_eq!(unpack(&p.bytes).unwrap().0, (1600, 1200));
        assert!(pack((10, 10), vec![0; 12]).is_err() && unpack(b"no picture").is_err());
    }

    #[test]
    fn a_file_with_a_picture_goes_as_it_is() {
        let folder = std::env::temp_dir().join(format!("wunoo-copies-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let f = folder.join(name);
            std::fs::write(&f, bytes).unwrap();
            f
        };
        let dots: Vec<u8> = (0..300 * 200).flat_map(|i| [(i / 300) as u8, (i % 300) as u8, 90, 255]).collect();
        let shot = png((300, 200), &dots).unwrap();
        // Whatever its name says.
        let p = pack_file(&file("shot.txt", &shot)).unwrap().unwrap();
        assert_eq!((p.kind, p.size, p.bytes == shot), ("image/png", (300, 200), true));
        assert_eq!(unpack(&p.glimpse).unwrap().0, (256, 171));
        let mut bmp = Cursor::new(vec![]);
        RgbaImage::from_raw(300, 200, dots).unwrap().write_to(&mut bmp, ImageFormat::Bmp).unwrap();
        assert_ne!(pack_file(&file("old.bmp", bmp.get_ref())).unwrap().unwrap().kind, "image/bmp");
        // Something else, nothing, a folder, and what only looks like one.
        assert!(pack_file(&file("letter.png", b"Dear all")).unwrap().is_none());
        assert!(pack_file(&file("empty.png", b"")).unwrap().is_none() && pack_file(&folder).unwrap().is_none());
        assert!(pack_file(&file("half.png", &shot[..300])).is_err() && pack_file(&folder.join("none")).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_is_too_large_becomes_smaller_and_does_not_stay_here() {
        // Nothing but noise, which no way of packing makes much smaller.
        let mut n = 1u32;
        let noise: Vec<u8> = (0..800 * 600).flat_map(|_| {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            [(n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, 255]
        }).collect();
        let p = pack_within(150_000, (800, 600), noise).unwrap();
        assert!(p.bytes.len() <= 150_000 && p.size.0 < 800 && p.size.0 > 200, "{} {:?}", p.bytes.len(), p.size);
        assert_eq!(unpack(&p.bytes).unwrap().0, p.size);
    }
}
