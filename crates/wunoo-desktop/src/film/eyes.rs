//! Makes pictures of the video that comes from other devices, with nothing but the processor.

use std::ffi::{CStr, c_void};

use anyhow::{Result, bail};
use openh264::{decoder::Decoder, formats::YUVSource};
use yuv::{YuvPlanarImage, YuvRange, YuvStandardMatrix};

/// A picture that can be shown: three planes in a row, and how long their lines are.
pub struct Shot {
    data: Vec<u8>,
    strides: [usize; 3],
    pub width: u32,
    pub height: u32,
    /// All there is to see is in the upper left quarter of it.
    pub half: bool,
}

impl Shot {
    /// How much of it there is to see.
    pub fn seen(&self) -> (u32, u32) {
        let part = if self.half { 2 } else { 1 };
        (self.width / part, self.height / part)
    }

    pub fn to_rgba(&self, to: &mut [u8]) -> Result<()> {
        let (width, height) = self.seen();
        let (y, colours) = self.data.split_at(self.strides[0] * self.height as usize);
        let (u, v) = colours.split_at(self.strides[1] * self.height.div_ceil(2) as usize);
        let rows = |part: &'_ [u8], stride: usize, rows: u32| part[..stride * rows as usize].to_vec();
        let (y, u, v) = (rows(y, self.strides[0], height), rows(u, self.strides[1], height.div_ceil(2)), rows(v, self.strides[2], height.div_ceil(2)));
        let i = YuvPlanarImage {
            y_plane: &y, y_stride: self.strides[0] as u32, u_plane: &u, u_stride: self.strides[1] as u32, v_plane: &v, v_stride: self.strides[2] as u32,
            width, height,
        };
        Ok(yuv::yuv420_to_rgba(&i, to, width * 4, YuvRange::Limited, YuvStandardMatrix::Bt709)?)
    }
}

/// Makes pictures of video, with what comes with Wunoo: H.264 only.
#[derive(Default)]
pub struct Eyes(Option<Decoder>);

impl Eyes {
    pub fn know_hevc() -> bool {
        false
    }

    /// `None` if it takes a key picture to go on. Otherwise whatever there is to see. `show` is
    /// false for one that only has to be known for the next.
    pub fn see(&mut self, p: &wunoo_core::Picture, show: bool) -> Option<Option<Shot>> {
        if p.hevc {
            return None;
        }
        if p.key && self.0.is_none() {
            self.0 = Decoder::new().inspect_err(|e| tracing::warn!("no way to see video: {e}")).ok();
        }
        let seen = match self.0.as_mut()?.decode(&p.data) {
            Ok(s) => s.filter(|_| show).map(|s| {
                let ((w, h), (y, u, v)) = (s.dimensions(), s.strides());
                let rows = h.div_ceil(2);
                Shot { data: [&s.y()[..y * h], &s.u()[..u * rows], &s.v()[..v * rows]].concat(), strides: [y, u, v], width: w as u32, height: h as u32, half: p.half }
            }),
            Err(e) => {
                tracing::debug!("cannot make sense of a picture: {e}");
                self.0 = None;
                return None;
            }
        };
        Some(seen)
    }
}

/// Would draw them with the graphics chip. Until then they are part of the window like all else.
pub struct Glass;

impl Glass {
    pub fn new(_: &dyn Fn(&CStr) -> *const c_void) -> Result<Self> {
        bail!("the graphics chip is not used for them on {} yet", crate::system::NAME)
    }

    pub fn draw(&mut self, _: Option<&Shot>, _: (u32, u32), _: bool) {}
}
