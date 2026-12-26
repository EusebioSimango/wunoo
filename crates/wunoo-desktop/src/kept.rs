//! Pictures that somebody keeps of what a screen or a camera shows.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use image::{
    ExtendedColorType::{Rgb8, Rgba8},
    ImageEncoder,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
};

/// What was to be seen.
#[derive(Clone)]
pub struct Still {
    /// Of the window it was in.
    pub id: String,
    /// Whose screen it was, or whose camera.
    pub device: String,
    pub camera: bool,
    pub size: (u32, u32),
    /// Red, green, blue, and nothing to see through.
    pub dots: Arc<Vec<u8>>,
}

/// Fits into a sheet of paper, not more.
const MANY: u32 = 999;

impl Still {
    /// Writes it into `dir`, under the name of the device and `when`, and says where it is.
    pub fn write(&self, dir: &Path, when: &str) -> Result<PathBuf> {
        fs::create_dir_all(dir)?;
        let name: String = self.device.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).collect();
        let name = format!("{} {when}", name.trim().trim_start_matches('.'));
        // Letters stay as sharp as they are. In what a camera sees nobody notices, and it is much smaller.
        let end = if self.camera { "jpg" } else { "png" };
        let (path, mut file) = (1..=MANY)
            .find_map(|n| {
                let path = dir.join(if n == 1 { format!("{name}.{end}") } else { format!("{name} ({n}).{end}") });
                let file = fs::OpenOptions::new().write(true).create_new(true).open(&path);
                file.ok().map(|f| (path, f))
            })
            .with_context(|| format!("cannot write into {}", dir.display()))?;
        let bytes = self.encoded()?;
        if let Err(e) = file.write_all(&bytes) {
            let _ = fs::remove_file(&path);
            return Err(e).with_context(|| format!("cannot write into {}", dir.display()));
        }
        Ok(path)
    }

    fn encoded(&self) -> Result<Vec<u8>> {
        let ((w, h), mut to) = (self.size, vec![]);
        if self.camera {
            let dots: Vec<u8> = self.dots.chunks_exact(4).flat_map(|d| [d[0], d[1], d[2]]).collect();
            JpegEncoder::new_with_quality(&mut to, 93).write_image(&dots, w, h, Rgb8)?;
        } else {
            PngEncoder::new(&mut to).write_image(&self.dots, w, h, Rgba8)?;
        }
        Ok(to)
    }

    /// The same, no larger than `side`, and how large it is then.
    pub fn small(&self, side: u32) -> Option<image::RgbaImage> {
        let whole: image::ImageBuffer<image::Rgba<u8>, &[u8]> = image::ImageBuffer::from_raw(self.size.0, self.size.1, &self.dots[..])?;
        let k = (f64::from(side) / f64::from(self.size.0.max(self.size.1))).min(1.0);
        let to = |n: u32| ((f64::from(n) * k).round() as u32).max(1);
        Some(image::imageops::thumbnail(&whole, to(self.size.0), to(self.size.1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn still(camera: bool) -> Still {
        let dots = (0..60 * 40).flat_map(|i| [(i % 60 * 4) as u8, (i / 60 * 6) as u8, 90, 255]).collect();
        Still { id: "s".into(), device: "A/b: phone ".into(), camera, size: (60, 40), dots: Arc::new(dots) }
    }

    #[test]
    fn each_gets_a_name_of_its_own() {
        let dir = std::env::temp_dir().join(format!("wunoo-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (a, b) = (still(false).write(&dir, "now").unwrap(), still(false).write(&dir, "now").unwrap());
        assert_eq!(a.file_name().unwrap(), "A b  phone now.png");
        assert_eq!(b.file_name().unwrap(), "A b  phone now (2).png");
        // Nothing gets lost in one of a screen, and little in one of a camera.
        assert_eq!(image::open(&a).unwrap().to_rgba8().as_raw(), &*still(false).dots);
        let c = image::open(still(true).write(&dir, "now").unwrap()).unwrap().to_rgba8();
        assert!(c.as_raw().iter().zip(&*still(true).dots).all(|(a, b)| a.abs_diff(*b) < 12));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_small_one_keeps_its_shape() {
        assert_eq!(still(false).small(30).unwrap().dimensions(), (30, 20));
        assert_eq!(still(false).small(300).unwrap().dimensions(), (60, 40));
    }
}
