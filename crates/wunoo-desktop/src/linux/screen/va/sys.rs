//! The part of VA-API that is used here, as in its headers. Loaded when it is needed, so that
//! nothing has to be installed for the rest to work.

#![allow(non_snake_case)]

use std::{
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    mem::{offset_of, size_of},
};

use anyhow::{Result, bail};

use super::super::load::functions;

pub type Display = *mut c_void;
pub type Id = c_uint;
pub type Status = c_int;
pub const NONE: Id = !0;

pub type Say = Option<unsafe extern "C" fn(*mut c_void, *const c_char)>;

#[rustfmt::skip]
functions! {
    "libva.so.2" {
        vaSetInfoCallback(Display, Say, *mut c_void) -> Say;
        vaSetErrorCallback(Display, Say, *mut c_void) -> Say;
        vaInitialize(Display, *mut c_int, *mut c_int) -> Status;
        vaTerminate(Display) -> Status;
        vaErrorStr(Status) -> *const c_char;
        vaGetConfigAttributes(Display, c_int, c_int, *mut Attribute, c_int) -> Status;
        vaCreateConfig(Display, c_int, c_int, *mut Attribute, c_int, *mut Id) -> Status;
        vaDestroyConfig(Display, Id) -> Status;
        vaCreateSurfaces(Display, c_uint, c_uint, c_uint, *mut Id, c_uint, *mut SurfaceAttribute, c_uint) -> Status;
        vaDestroySurfaces(Display, *mut Id, c_int) -> Status;
        vaCreateContext(Display, Id, c_int, c_int, c_int, *mut Id, c_int, *mut Id) -> Status;
        vaDestroyContext(Display, Id) -> Status;
        vaCreateBuffer(Display, Id, c_int, c_uint, c_uint, *const c_void, *mut Id) -> Status;
        vaDestroyBuffer(Display, Id) -> Status;
        vaMapBuffer(Display, Id, *mut *mut c_void) -> Status;
        vaUnmapBuffer(Display, Id) -> Status;
        vaBeginPicture(Display, Id, Id) -> Status;
        vaRenderPicture(Display, Id, *mut Id, c_int) -> Status;
        vaEndPicture(Display, Id) -> Status;
        vaSyncSurface(Display, Id) -> Status;
        vaCopy(Display, *mut CopyObject, *mut CopyObject, c_uint) -> Status;
        vaCreateImage(Display, *mut ImageFormat, c_int, c_int, *mut Image) -> Status;
        vaDestroyImage(Display, Id) -> Status;
        vaPutImage(Display, Id, Id, c_int, c_int, c_uint, c_uint, c_int, c_int, c_uint, c_uint) -> Status;
        vaGetImage(Display, Id, c_int, c_int, c_uint, c_uint, Id) -> Status;
    }
    "libva-drm.so.2" {
        vaGetDisplayDRM(c_int) -> Display;
    }
}

impl Lib {
    pub fn check(&self, what: &'static str, s: Status) -> Result<()> {
        if s == 0 {
            return Ok(());
        }
        // SAFETY: a text that lasts for ever.
        let why = unsafe { CStr::from_ptr((self.vaErrorStr)(s)) }.to_string_lossy();
        bail!("{what}: {why}")
    }
}

/// Which surface to copy, and where to.
#[repr(C)]
pub struct CopyObject {
    kind: c_int,
    id: Id,
    reserved: [u32; 8],
}

impl CopyObject {
    pub fn surface(id: Id) -> Self {
        Self { kind: 0, id, reserved: [0; 8] }
    }
}

pub const PROFILE_NONE: c_int = -1;
pub const PROFILE_H264_HIGH: c_int = 7;
pub const PROFILE_HEVC_MAIN: c_int = 17;

pub const ENTRY_ENCODE: c_int = 6;
pub const ENTRY_ENCODE_LOW_POWER: c_int = 8;
pub const ENTRY_CONVERT: c_int = 10;

pub const ATTRIBUTE_FORMAT: c_int = 0;
pub const ATTRIBUTE_RATE_CONTROL: c_int = 5;
pub const ATTRIBUTE_HEADERS: c_int = 10;
/// How many [`Region`]s there may be: the lowest eight bits.
pub const ATTRIBUTE_REGIONS: c_int = 25;
pub const ATTRIBUTE_DIRECTION: c_int = 39;
pub const NOT_SUPPORTED: c_uint = 0x8000_0000;

pub const RATE_CONTROL_OFF: c_uint = 0x10;
pub const DIRECTION_BOTH: c_uint = 4;
pub const HEADERS_SEQUENCE: c_uint = 1;
pub const HEADERS_SLICE: c_uint = 4;

pub const FORMAT_YUV420: c_uint = 1;
pub const FORMAT_RGB32: c_uint = 0x20000;
pub const NV12: u32 = u32::from_le_bytes(*b"NV12");
pub const BGRX: u32 = u32::from_le_bytes(*b"BGRX");

pub const BUFFER_CODED: c_int = 21;
pub const BUFFER_SEQUENCE: c_int = 22;
pub const BUFFER_PICTURE: c_int = 23;
pub const BUFFER_SLICE: c_int = 24;
pub const BUFFER_HEADER: c_int = 25;
pub const BUFFER_HEADER_DATA: c_int = 26;
pub const BUFFER_MORE: c_int = 27;
pub const BUFFER_CONVERT: c_int = 41;

pub const HEADER_SEQUENCE: u32 = 1;
pub const HEADER_SLICE: u32 = 3;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Attribute {
    pub kind: c_int,
    pub value: c_uint,
}

pub const SURFACE_PIXELS: c_int = 1;
pub const SURFACE_MEMORY: c_int = 6;
pub const SURFACE_EXTERNAL: c_int = 7;
pub const MEMORY_DMABUF: usize = 0x4000_0000;

/// A tagged union in C: numbers and pointers begin at the same place.
#[repr(C)]
pub struct SurfaceAttribute {
    pub kind: c_int,
    pub flags: u32,
    pub value_kind: c_int,
    pub value: usize,
}

impl SurfaceAttribute {
    pub fn number(kind: c_int, v: usize) -> Self {
        Self { kind, flags: 2, value_kind: 1, value: v }
    }
    pub fn pointer<T>(kind: c_int, to: &T) -> Self {
        Self { kind, flags: 2, value_kind: 3, value: std::ptr::from_ref(to) as usize }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ImageFormat {
    pub fourcc: u32,
    pub byte_order: u32,
    pub bits_per_pixel: u32,
    pub depth: u32,
    pub masks: [u32; 4],
    pub reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Image {
    pub id: Id,
    pub format: ImageFormat,
    pub buf: Id,
    pub width: u16,
    pub height: u16,
    pub data_size: u32,
    pub num_planes: u32,
    pub pitches: [u32; 3],
    pub offsets: [u32; 3],
    pub palette: [u32; 3],
    pub reserved: [u32; 4],
}

#[repr(C)]
pub struct Segment {
    pub size: u32,
    pub bit_offset: u32,
    pub status: u32,
    pub reserved: u32,
    pub buf: *const u8,
    pub next: *const Segment,
    pub va_reserved: [u32; 4],
}

#[repr(C)]
pub struct Header {
    pub kind: u32,
    pub bit_length: u32,
    pub has_emulation_bytes: u8,
    pub reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Rectangle {
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
}

/// Part of a picture that is so much finer or coarser than the rest.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Region {
    pub area: Rectangle,
    pub qp_delta: i8,
}

/// Comes in a buffer for all kinds of things, with its kind in front.
#[repr(C, packed(4))]
pub struct Regions {
    kind: c_int,
    count: u32,
    limits: [i8; 4],
    all: *const Region,
    flags: u32,
    reserved: [u32; 5],
}

impl Regions {
    /// They have to be there until the buffer has been handed over.
    pub fn new(all: &[Region]) -> Self {
        Self { kind: 10, count: all.len() as u32, limits: [0; 4], all: all.as_ptr(), flags: 1, reserved: [0; 5] }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DmabufObject {
    pub fd: c_int,
    pub size: u32,
    pub modifier: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DmabufLayer {
    pub format: u32,
    pub num_planes: u32,
    pub object: [u32; 4],
    pub offset: [u32; 4],
    pub pitch: [u32; 4],
}

#[repr(C)]
#[derive(Default)]
pub struct Dmabuf {
    pub fourcc: u32,
    pub width: u32,
    pub height: u32,
    pub num_objects: u32,
    pub objects: [DmabufObject; 4],
    pub num_layers: u32,
    pub layers: [DmabufLayer; 4],
}

pub const COLOURS_BT709: c_int = 2;
pub const COLOURS_SRGB: c_int = 8;
pub const SCALE_WELL: u32 = 0x200;
pub const RANGE_REDUCED: u8 = 1;
pub const RANGE_FULL: u8 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Colours {
    pub chroma_location: u8,
    pub range: u8,
    pub primaries: u8,
    pub transfer: u8,
    pub matrix: u8,
    pub reserved: [u8; 3],
}

#[repr(C)]
pub struct Convert {
    pub surface: Id,
    pub surface_region: *const Rectangle,
    pub surface_colours: c_int,
    pub output_region: *const Rectangle,
    pub output_background: u32,
    pub output_colours: c_int,
    pub pipeline_flags: u32,
    pub filter_flags: u32,
    pub filters: *mut Id,
    pub num_filters: u32,
    pub forward: *mut Id,
    pub num_forward: u32,
    pub backward: *mut Id,
    pub num_backward: u32,
    pub rotation: u32,
    pub blend: *const c_void,
    pub mirror: u32,
    pub additional: *mut Id,
    pub num_additional: u32,
    pub input_flag: u32,
    pub output_flag: u32,
    pub input_properties: Colours,
    pub output_properties: Colours,
    pub mode: c_int,
    pub hdr: *const c_void,
    pub reserved: [u32; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PictureH264 {
    pub id: Id,
    pub frame_idx: u32,
    pub flags: u32,
    pub top: i32,
    pub bottom: i32,
    pub reserved: [u32; 4],
}

impl PictureH264 {
    pub const NONE: Self = Self { id: NONE, frame_idx: 0, flags: 1, top: 0, bottom: 0, reserved: [0; 4] };
    pub const SHORT_TERM: u32 = 8;
}

#[repr(C)]
pub struct SequenceH264 {
    pub seq_parameter_set_id: u8,
    pub level_idc: u8,
    pub intra_period: u32,
    pub intra_idr_period: u32,
    pub ip_period: u32,
    pub bits_per_second: u32,
    pub max_num_ref_frames: u32,
    pub picture_width_in_mbs: u16,
    pub picture_height_in_mbs: u16,
    pub seq_fields: u32,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub num_ref_frames_in_pic_order_cnt_cycle: u8,
    pub offset_for_non_ref_pic: i32,
    pub offset_for_top_to_bottom_field: i32,
    pub offset_for_ref_frame: [i32; 256],
    pub frame_cropping_flag: u8,
    pub frame_crop: [u32; 4],
    pub vui_parameters_present_flag: u8,
    pub vui_fields: u32,
    pub aspect_ratio_idc: u8,
    pub sar_width: u32,
    pub sar_height: u32,
    pub num_units_in_tick: u32,
    pub time_scale: u32,
    pub reserved: [u32; 4],
}

#[repr(C)]
pub struct PictureParametersH264 {
    pub curr_pic: PictureH264,
    pub reference_frames: [PictureH264; 16],
    pub coded_buf: Id,
    pub pic_parameter_set_id: u8,
    pub seq_parameter_set_id: u8,
    pub last_picture: u8,
    pub frame_num: u16,
    pub pic_init_qp: u8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub chroma_qp_index_offset: i8,
    pub second_chroma_qp_index_offset: i8,
    pub pic_fields: u32,
    pub reserved: [u32; 4],
}

#[repr(C)]
pub struct WeightsH264 {
    pub luma_flag: u8,
    pub luma_weight: [i16; 32],
    pub luma_offset: [i16; 32],
    pub chroma_flag: u8,
    pub chroma_weight: [[i16; 2]; 32],
    pub chroma_offset: [[i16; 2]; 32],
}

#[repr(C)]
pub struct SliceH264 {
    pub macroblock_address: u32,
    pub num_macroblocks: u32,
    pub macroblock_info: Id,
    pub slice_type: u8,
    pub pic_parameter_set_id: u8,
    pub idr_pic_id: u16,
    pub pic_order_cnt_lsb: u16,
    pub delta_pic_order_cnt_bottom: i32,
    pub delta_pic_order_cnt: [i32; 2],
    pub direct_spatial_mv_pred_flag: u8,
    pub num_ref_idx_active_override_flag: u8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub list0: [PictureH264; 32],
    pub list1: [PictureH264; 32],
    pub luma_log2_weight_denom: u8,
    pub chroma_log2_weight_denom: u8,
    pub weights: [WeightsH264; 2],
    pub cabac_init_idc: u8,
    pub slice_qp_delta: i8,
    pub disable_deblocking_filter_idc: u8,
    pub slice_alpha_c0_offset_div2: i8,
    pub slice_beta_offset_div2: i8,
    pub reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PictureHevc {
    pub id: Id,
    pub order: i32,
    pub flags: u32,
    pub reserved: [u32; 4],
}

impl PictureHevc {
    pub const NONE: Self = Self { id: NONE, order: 0, flags: 1, reserved: [0; 4] };
    pub const BEFORE: u32 = 0x10;
}

#[repr(C)]
pub struct SequenceHevc {
    pub general_profile_idc: u8,
    pub general_level_idc: u8,
    pub general_tier_flag: u8,
    pub intra_period: u32,
    pub intra_idr_period: u32,
    pub ip_period: u32,
    pub bits_per_second: u32,
    pub pic_width_in_luma_samples: u16,
    pub pic_height_in_luma_samples: u16,
    pub seq_fields: u32,
    pub log2_min_luma_coding_block_size_minus3: u8,
    pub log2_diff_max_min_luma_coding_block_size: u8,
    pub log2_min_transform_block_size_minus2: u8,
    pub log2_diff_max_min_transform_block_size: u8,
    pub max_transform_hierarchy_depth_inter: u8,
    pub max_transform_hierarchy_depth_intra: u8,
    pub pcm: [u32; 4],
    pub vui_parameters_present_flag: u8,
    pub vui_fields: u32,
    pub aspect_ratio_idc: u8,
    pub sar_width: u32,
    pub sar_height: u32,
    pub vui_num_units_in_tick: u32,
    pub vui_time_scale: u32,
    pub min_spatial_segmentation_idc: u16,
    pub max_bytes_per_pic_denom: u8,
    pub max_bits_per_min_cu_denom: u8,
    pub scc_fields: u32,
    pub reserved: [u32; 7],
}

#[repr(C)]
pub struct PictureParametersHevc {
    pub decoded_curr_pic: PictureHevc,
    pub reference_frames: [PictureHevc; 15],
    pub coded_buf: Id,
    pub collocated_ref_pic_index: u8,
    pub last_picture: u8,
    pub pic_init_qp: u8,
    pub diff_cu_qp_delta_depth: u8,
    pub pps_cb_qp_offset: i8,
    pub pps_cr_qp_offset: i8,
    pub num_tile_columns_minus1: u8,
    pub num_tile_rows_minus1: u8,
    pub column_width_minus1: [u8; 19],
    pub row_height_minus1: [u8; 21],
    pub log2_parallel_merge_level_minus2: u8,
    pub ctu_max_bitsize_allowed: u8,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub slice_pic_parameter_set_id: u8,
    pub nal_unit_type: u8,
    pub pic_fields: u32,
    pub hierarchical_level_plus1: u8,
    pub byte_reserved: u8,
    pub scc_fields: u16,
    pub reserved: [u32; 15],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct WeightsHevc {
    pub delta_luma_weight: [i8; 15],
    pub luma_offset: [i8; 15],
    pub delta_chroma_weight: [[i8; 2]; 15],
    pub chroma_offset: [[i8; 2]; 15],
}

#[repr(C)]
pub struct SliceHevc {
    pub slice_segment_address: u32,
    pub num_ctu_in_slice: u32,
    pub slice_type: u8,
    pub slice_pic_parameter_set_id: u8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub list0: [PictureHevc; 15],
    pub list1: [PictureHevc; 15],
    pub luma_log2_weight_denom: u8,
    pub delta_chroma_log2_weight_denom: i8,
    pub weights: [WeightsHevc; 2],
    pub max_num_merge_cand: u8,
    pub slice_qp_delta: i8,
    pub slice_cb_qp_offset: i8,
    pub slice_cr_qp_offset: i8,
    pub slice_beta_offset_div2: i8,
    pub slice_tc_offset_div2: i8,
    pub slice_fields: u32,
    pub pred_weight_table: [u32; 2],
    pub reserved: [u32; 6],
}

// What a C compiler says about the headers, on every machine with 64 bits.
#[cfg(target_pointer_width = "64")]
const _: () = {
    macro_rules! same {
        ($t:ty, $size:literal $(, $f:ident $at:literal)*) => {
            assert!(size_of::<$t>() == $size);
            $(assert!(offset_of!($t, $f) == $at);)*
        };
    }
    same!(Attribute, 8);
    same!(SurfaceAttribute, 24, value_kind 8, value 16);
    same!(ImageFormat, 48);
    same!(Image, 120, buf 52, width 56, data_size 60, pitches 68, offsets 80);
    same!(Segment, 48, buf 16, next 24);
    same!(Header, 28, has_emulation_bytes 8);
    same!(Rectangle, 8);
    same!(Region, 10, qp_delta 8);
    same!(Regions, 44, count 4, all 12, flags 20);
    same!(Dmabuf, 312, objects 16, num_layers 80, layers 84);
    same!(Colours, 8);
    same!(Convert, 224, surface_region 8, surface_colours 16, output_region 24, output_background 32, output_colours 36,
        pipeline_flags 40, filter_flags 44, filters 48, num_filters 56, rotation 92, blend 96, mirror 104, additional 112,
        input_flag 124, input_properties 132, output_properties 140, mode 148, hdr 152);
    same!(PictureH264, 36);
    same!(SequenceH264, 1132, intra_period 4, picture_width_in_mbs 24, seq_fields 28, offset_for_non_ref_pic 36,
        frame_cropping_flag 1068, vui_parameters_present_flag 1088, vui_fields 1092, time_scale 1112);
    same!(PictureParametersH264, 648, coded_buf 612, frame_num 620, pic_init_qp 622, pic_fields 628);
    same!(SliceH264, 3140, slice_type 12, idr_pic_id 14, delta_pic_order_cnt_bottom 20, list0 36, list1 1188,
        luma_log2_weight_denom 2340, cabac_init_idc 3118, slice_qp_delta 3119);
    same!(PictureHevc, 28);
    same!(SequenceHevc, 116, intra_period 4, pic_width_in_luma_samples 20, seq_fields 24,
        log2_min_luma_coding_block_size_minus3 28, pcm 36, vui_parameters_present_flag 52, vui_fields 56,
        vui_time_scale 76, scc_fields 84);
    same!(PictureParametersHevc, 576, reference_frames 28, coded_buf 448, collocated_ref_pic_index 452, pic_init_qp 454,
        column_width_minus1 460, log2_parallel_merge_level_minus2 500, ctu_max_bitsize_allowed 501, nal_unit_type 505,
        pic_fields 508, hierarchical_level_plus1 512, scc_fields 514);
    same!(SliceHevc, 1076, slice_type 8, list0 12, list1 432, luma_log2_weight_denom 852, max_num_merge_cand 1034,
        slice_qp_delta 1035, slice_tc_offset_div2 1039, slice_fields 1040);
};
