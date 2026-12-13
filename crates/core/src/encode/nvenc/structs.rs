use core::ffi::{c_char, c_void};

use windows::core::GUID;

pub type Handle = *mut c_void;

pub type CreateInstanceFn = unsafe extern "system" fn(*mut FunctionList) -> u32;
pub type MaxVersionFn = unsafe extern "system" fn(*mut u32) -> u32;
pub type OpenSessionExFn = unsafe extern "system" fn(*mut OpenSessionParams, *mut Handle) -> u32;
pub type PresetConfigExFn =
    unsafe extern "system" fn(Handle, GUID, GUID, u32, *mut PresetConfig) -> u32;
pub type InitializeFn = unsafe extern "system" fn(Handle, *mut InitializeParams) -> u32;
pub type CreateBitstreamFn = unsafe extern "system" fn(Handle, *mut CreateBitstreamBuffer) -> u32;
pub type EncodePictureFn = unsafe extern "system" fn(Handle, *mut PicParams) -> u32;
pub type LockBitstreamFn = unsafe extern "system" fn(Handle, *mut LockBitstream) -> u32;
pub type MapInputFn = unsafe extern "system" fn(Handle, *mut MapInputResource) -> u32;
pub type RegisterResourceFn = unsafe extern "system" fn(Handle, *mut RegisterResource) -> u32;
pub type ReleaseHandleFn = unsafe extern "system" fn(Handle, Handle) -> u32;
pub type DestroyEncoderFn = unsafe extern "system" fn(Handle) -> u32;
pub type LastErrorFn = unsafe extern "system" fn(Handle) -> *const c_char;

macro_rules! zeroed_plain_data {
    ($($plain:ty),+ $(,)?) => {
        $(
            impl $plain {
                pub fn zeroed() -> Self {
                    unsafe { core::mem::zeroed() }
                }
            }
        )+
    };
}

#[repr(C)]
pub struct FunctionList {
    pub version: u32,
    reserved: u32,
    unused_query_entries: [usize; 11],
    pub initialize_encoder: Option<InitializeFn>,
    unused_input_buffer_entries: [usize; 2],
    pub create_bitstream_buffer: Option<CreateBitstreamFn>,
    pub destroy_bitstream_buffer: Option<ReleaseHandleFn>,
    pub encode_picture: Option<EncodePictureFn>,
    pub lock_bitstream: Option<LockBitstreamFn>,
    pub unlock_bitstream: Option<ReleaseHandleFn>,
    unused_stats_and_event_entries: [usize; 6],
    pub map_input_resource: Option<MapInputFn>,
    pub unmap_input_resource: Option<ReleaseHandleFn>,
    pub destroy_encoder: Option<DestroyEncoderFn>,
    unused_invalidate_entry: usize,
    pub open_encode_session_ex: Option<OpenSessionExFn>,
    pub register_resource: Option<RegisterResourceFn>,
    pub unregister_resource: Option<ReleaseHandleFn>,
    unused_reconfigure_and_motion_entries: [usize; 5],
    pub get_last_error_string: Option<LastErrorFn>,
    unused_cuda_stream_entry: usize,
    pub get_encode_preset_config_ex: Option<PresetConfigExFn>,
    unused_trailing_entries: [usize; 3],
    reserved2: [usize; 275],
}

#[repr(C)]
pub struct OpenSessionParams {
    pub version: u32,
    pub device_type: u32,
    pub device: *mut c_void,
    reserved: *mut c_void,
    pub api_version: u32,
    reserved1: [u32; 253],
    reserved2: [usize; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RcParams {
    pub version: u32,
    pub rate_control_mode: u32,
    pub const_qp: [u32; 3],
    pub average_bit_rate: u32,
    pub max_bit_rate: u32,
    pub vbv_buffer_size: u32,
    pub vbv_initial_delay: u32,
    pub flags: u32,
    qp_limits_and_quality: [u32; 15],
    pub multi_pass: u32,
    tail: [u32; 6],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VuiParameters {
    pub overscan_info_present_flag: u32,
    pub overscan_info: u32,
    pub video_signal_type_present_flag: u32,
    pub video_format: u32,
    pub video_full_range_flag: u32,
    pub colour_description_present_flag: u32,
    pub colour_primaries: u32,
    pub transfer_characteristics: u32,
    pub colour_matrix: u32,
    tail: [u32; 19],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct H264Config {
    pub flags: u32,
    pub level: u32,
    pub idr_period: u32,
    stream_layout_fields: [u32; 12],
    pub max_num_ref_frames: u32,
    pub slice_mode: u32,
    pub slice_mode_data: u32,
    pub vui: VuiParameters,
    reference_fields: [u32; 7],
    reserved1: [u32; 267],
    reserved2: [usize; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Config {
    pub version: u32,
    pub profile_guid: GUID,
    pub gop_length: u32,
    pub frame_interval_p: i32,
    pub mono_chrome_encoding: u32,
    pub frame_field_mode: u32,
    pub mv_precision: u32,
    pub rc_params: RcParams,
    pub h264: H264Config,
    reserved: [u32; 278],
    reserved2: [usize; 64],
}

#[repr(C)]
pub struct PresetConfig {
    pub version: u32,
    pub preset_cfg: Config,
    reserved1: [u32; 255],
    reserved2: [usize; 64],
}

#[repr(C)]
pub struct InitializeParams {
    pub version: u32,
    pub encode_guid: GUID,
    pub preset_guid: GUID,
    pub encode_width: u32,
    pub encode_height: u32,
    pub dar_width: u32,
    pub dar_height: u32,
    pub frame_rate_num: u32,
    pub frame_rate_den: u32,
    pub enable_encode_async: u32,
    pub enable_ptd: u32,
    pub flags: u32,
    pub priv_data_size: u32,
    pub priv_data: *mut c_void,
    pub encode_config: *mut Config,
    pub max_encode_width: u32,
    pub max_encode_height: u32,
    me_hint_counts: [u32; 8],
    pub tuning_info: u32,
    pub buffer_format: u32,
    pub num_state_buffers: u32,
    pub output_stats_level: u32,
    reserved: [u32; 285],
    reserved2: [usize; 64],
}

#[repr(C)]
pub struct RegisterResource {
    pub version: u32,
    pub resource_type: u32,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub sub_resource_index: u32,
    pub resource_to_register: *mut c_void,
    pub registered_resource: Handle,
    pub buffer_format: u32,
    pub buffer_usage: u32,
    pub input_fence_point: *mut c_void,
    pub chroma_offset: [u32; 2],
    reserved1: [u32; 245],
    reserved2: [usize; 61],
}

#[repr(C)]
pub struct MapInputResource {
    pub version: u32,
    pub sub_resource_index: u32,
    pub input_resource: *mut c_void,
    pub registered_resource: Handle,
    pub mapped_resource: Handle,
    pub mapped_buffer_fmt: u32,
    reserved1: [u32; 251],
    reserved2: [usize; 63],
}

#[repr(C)]
pub struct CreateBitstreamBuffer {
    pub version: u32,
    pub size: u32,
    pub memory_heap: u32,
    reserved: u32,
    pub bitstream_buffer: Handle,
    pub bitstream_buffer_ptr: *mut c_void,
    reserved1: [u32; 58],
    reserved2: [usize; 64],
}

#[repr(C)]
pub struct PicParams {
    pub version: u32,
    pub input_width: u32,
    pub input_height: u32,
    pub input_pitch: u32,
    pub encode_pic_flags: u32,
    pub frame_idx: u32,
    pub input_time_stamp: u64,
    pub input_duration: u64,
    pub input_buffer: Handle,
    pub output_bitstream: Handle,
    pub completion_event: *mut c_void,
    pub buffer_fmt: u32,
    pub picture_struct: u32,
    pub picture_type: u32,
    codec_pic_params: [usize; 194],
    tail: [usize; 216],
}

#[repr(C)]
pub struct LockBitstream {
    pub version: u32,
    pub flags: u32,
    pub output_bitstream: Handle,
    pub slice_offsets: *mut u32,
    pub frame_idx: u32,
    pub hw_encode_status: u32,
    pub num_slices: u32,
    pub bitstream_size_in_bytes: u32,
    pub output_time_stamp: u64,
    pub output_duration: u64,
    pub bitstream_buffer_ptr: *mut c_void,
    pub picture_type: u32,
    pub picture_struct: u32,
    pub frame_avg_qp: u32,
    frame_statistics: [u32; 11],
    tail: [usize; 179],
}

zeroed_plain_data!(
    FunctionList,
    OpenSessionParams,
    PresetConfig,
    InitializeParams,
    RegisterResource,
    MapInputResource,
    CreateBitstreamBuffer,
    PicParams,
    LockBitstream,
);

#[cfg(test)]
zeroed_plain_data!(Config);

#[cfg(test)]
#[path = "layout_tests.rs"]
mod layout_tests;
