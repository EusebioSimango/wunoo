//! Video made by the processor, for computers whose graphics chip makes none.

use anyhow::{Context, Result, bail};
use openh264::{
    OpenH264API,
    encoder::{Complexity, Encoder, EncoderConfig, FrameRate, QpRange, RateControlMode, TransferCharacteristics, UsageType, VuiConfig},
    formats::YUVSource,
};
use openh264_sys2 as sys;
use yuv::{BufferStoreMut, YuvConversionMode, YuvPlanarImageMut, YuvRange, YuvStandardMatrix};

/// Each picture is cut into this many strips, that become video at the same time.
const STRIPS: u32 = 4;

pub struct Plain {
    encoder: Encoder,
    /// How coarse it is set to be. `None` before the first picture.
    qp: Option<i32>,
}

/// A picture as video is made of it: how bright each dot is, and two colours for every four of them.
pub struct Planes {
    pub size: (usize, usize),
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    #[cfg_attr(target_os = "macos", allow(dead_code, reason = "a Mac does that with its graphics chip"))]
    small: Vec<u8>,
}

impl YUVSource for Planes {
    fn dimensions(&self) -> (usize, usize) {
        self.size
    }
    fn strides(&self) -> (usize, usize, usize) {
        (self.size.0, self.size.0 / 2, self.size.0 / 2)
    }
    fn y(&self) -> &[u8] {
        &self.y
    }
    fn u(&self) -> &[u8] {
        &self.u
    }
    fn v(&self) -> &[u8] {
        &self.v
    }
}

impl Planes {
    pub fn new((w, h): (u32, u32)) -> Self {
        let (w, h) = (w as usize, h as usize);
        Self { size: (w, h), y: vec![0; w * h], u: vec![0; w * h / 4], v: vec![0; w * h / 4], small: vec![] }
    }

    /// Shows this from now on: pixels of four bytes each, blue, green, red and one that does not
    /// count.
    #[cfg_attr(target_os = "macos", allow(dead_code, reason = "a Mac does that with its graphics chip"))]
    pub fn show(&mut self, bgrx: &[u8], from: (u32, u32)) -> Result<()> {
        let (w, h) = self.size;
        let from = (from.0 as usize, from.1 as usize);
        let from = if from == self.size {
            bgrx
        } else {
            shrink(bgrx, from, self.size, &mut self.small);
            &self.small
        };
        let mut to = YuvPlanarImageMut {
            y_plane: BufferStoreMut::Borrowed(&mut self.y),
            y_stride: w as u32,
            u_plane: BufferStoreMut::Borrowed(&mut self.u),
            u_stride: w as u32 / 2,
            v_plane: BufferStoreMut::Borrowed(&mut self.v),
            v_stride: w as u32 / 2,
            width: w as u32,
            height: h as u32,
        };
        yuv::bgra_to_yuv420(&mut to, from, w as u32 * 4, YuvRange::Limited, YuvStandardMatrix::Bt709, YuvConversionMode::Balanced)
            .context("cannot convert a picture")
    }
}

impl Plain {
    pub fn new() -> Result<Self> {
        let cfg = EncoderConfig::new()
            // How coarse each picture is gets told for each of them.
            .rate_control_mode(RateControlMode::Off)
            // The mode for screens makes smaller pictures, but takes more than twice as long.
            .usage_type(UsageType::CameraVideoRealTime)
            .complexity(Complexity::Low)
            .qp(QpRange::new(10, 51))
            .skip_frames(false)
            .adaptive_quantization(false)
            .background_detection(false)
            .scene_change_detect(false)
            .max_frame_rate(FrameRate::from_hz(60.0))
            .num_threads(STRIPS as u16)
            // Not for television, see `va`.
            .vui(VuiConfig::bt709().transfer_characteristics(TransferCharacteristics::Srgb));
        Ok(Self { encoder: Encoder::with_api_config(OpenH264API::from_source(), cfg)?, qp: None })
    }

    /// Video of a picture, which has to be sent: the next one follows on it. All are of the same
    /// size.
    pub fn make(&mut self, now: &Planes, key: bool, qp: i32) -> Result<Vec<u8>> {
        if self.qp.is_none() {
            // It takes a picture to get it ready for settings.
            self.encoder.encode(now)?;
        }
        let key = key || self.qp.is_none();
        if self.qp != Some(qp) {
            self.set(qp)?;
            self.qp = Some(qp);
        }
        if key {
            self.encoder.force_intra_frame();
        }
        Ok(self.encoder.encode(now)?.to_vec())
    }

    /// What `openh264` has no setting for.
    fn set(&mut self, qp: i32) -> Result<()> {
        let mut p = sys::SEncParamExt::default();
        // SAFETY: the encoder is ready, and this option takes and gives such a structure.
        let r = unsafe {
            let raw = self.encoder.raw_api();
            let at = (&raw mut p).cast::<std::ffi::c_void>();
            let r = raw.get_option(sys::ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, at);
            let all = &mut *at.cast::<sys::SEncParamExt>();
            // One picture alone was not cut, so it had gone back to one thread.
            all.iMultipleThreadIdc = STRIPS as u16;
            // Smooths the edges of blocks, but not across strips, which could not go together.
            all.iLoopFilterDisableIdc = 2;
            let all = &mut all.sSpatialLayers[0];
            all.iDLayerQp = qp;
            all.sSliceArgument.uiSliceMode = sys::SM_FIXEDSLCNUM_SLICE;
            all.sSliceArgument.uiSliceNum = STRIPS;
            r | raw.set_option(sys::ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, at)
        };
        if r != 0 {
            bail!("the encoder did not take its settings: {r}");
        }
        Ok(())
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code, reason = "a Mac does that with its graphics chip"))]
/// Each pixel from the four nearest ones.
fn shrink(from: &[u8], (w, h): (usize, usize), (nw, nh): (usize, usize), to: &mut Vec<u8>) {
    to.resize(nw * nh * 4, 0);
    let place = |i: usize, n: usize, len: usize| {
        let p = ((i * 2 + 1) * len * 128 / n).saturating_sub(128);
        let a = (p / 256).min(len - 1);
        (a, (a + 1).min(len - 1), (p % 256) as u32)
    };
    let columns: Vec<_> = (0..nw).map(|x| place(x, nw, w)).collect();
    for (y, row) in to.chunks_exact_mut(nw * 4).enumerate() {
        let (a, b, fy) = place(y, nh, h);
        let (above, below) = (&from[a * w * 4..][..w * 4], &from[b * w * 4..][..w * 4]);
        for (px, (l, r, fx)) in row.chunks_exact_mut(4).zip(&columns) {
            for i in 0..3 {
                let mix = |line: &[u8]| line[l * 4 + i] as u32 * (256 - fx) + line[r * 4 + i] as u32 * fx;
                px[i] = ((mix(above) * (256 - fy) + mix(below) * fy) >> 16) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::image, *};

    fn slices(data: &[u8]) -> Vec<u8> {
        let kinds = openh264::nal_units(data).map(|n| n[n.iter().position(|b| *b == 1).unwrap() + 1] & 31);
        kinds.filter(|k| matches!(k, 1 | 5)).collect()
    }

    #[test]
    fn pictures_are_made_in_strips_and_as_coarse_as_told() {
        let (mut film, mut now) = (Plain::new().unwrap(), Planes::new((640, 480)));
        let page = |n: usize| image(640, 480, |x, y| [(x * (y / 16 + n)) as u8, (x / 5 * y) as u8, (x * y) as u8]);
        now.show(&page(1), (640, 480)).unwrap();
        let first = film.make(&now, true, 28).unwrap();
        assert_eq!(slices(&first), [5; STRIPS as usize]);
        let mut size = |n, qp| {
            now.show(&page(n), (640, 480)).unwrap();
            let p = film.make(&now, false, qp).unwrap();
            // Another setting is no reason to begin again.
            assert_eq!(slices(&p), [1; STRIPS as usize]);
            p.len()
        };
        let (fine, coarse, again) = (size(2, 28), size(3, 44), size(4, 28));
        assert!(coarse * 3 < fine && again > coarse * 3, "{fine} {coarse} {again}");
    }

    #[test]
    fn large_screens_shrink_evenly() {
        let mut to = vec![];
        shrink(&image(300, 200, |x, _| [(x * 255 / 299) as u8, 9, 200]), (300, 200), (200, 134), &mut to);
        assert_eq!(to.len(), 200 * 134 * 4);
        for x in 0..200 {
            let at = (77 * 200 + x) * 4;
            assert_eq!(to[at], 200);
            assert!(to[at + 2].abs_diff((x * 255 / 199) as u8) <= 2);
        }
    }
}
