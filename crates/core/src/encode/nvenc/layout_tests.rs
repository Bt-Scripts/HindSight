use core::mem::{offset_of, size_of};

use super::*;

#[test]
fn sizes_match_nvencodeapi_12_1_on_x64() {
    assert_eq!(size_of::<FunctionList>(), 2552);
    assert_eq!(size_of::<OpenSessionParams>(), 1552);
    assert_eq!(size_of::<InitializeParams>(), 1808);
    assert_eq!(size_of::<Config>(), 3584);
    assert_eq!(size_of::<RcParams>(), 128);
    assert_eq!(size_of::<H264Config>(), 1792);
    assert_eq!(size_of::<VuiParameters>(), 112);
    assert_eq!(size_of::<PresetConfig>(), 5128);
    assert_eq!(size_of::<RegisterResource>(), 1536);
    assert_eq!(size_of::<MapInputResource>(), 1544);
    assert_eq!(size_of::<CreateBitstreamBuffer>(), 776);
    assert_eq!(size_of::<PicParams>(), 3360);
    assert_eq!(size_of::<LockBitstream>(), 1552);
    assert_eq!(size_of::<GUID>(), 16);
}

#[test]
fn function_list_entries_sit_at_header_offsets() {
    assert_eq!(offset_of!(FunctionList, initialize_encoder), 96);
    assert_eq!(offset_of!(FunctionList, create_bitstream_buffer), 120);
    assert_eq!(offset_of!(FunctionList, encode_picture), 136);
    assert_eq!(offset_of!(FunctionList, lock_bitstream), 144);
    assert_eq!(offset_of!(FunctionList, unlock_bitstream), 152);
    assert_eq!(offset_of!(FunctionList, map_input_resource), 208);
    assert_eq!(offset_of!(FunctionList, unmap_input_resource), 216);
    assert_eq!(offset_of!(FunctionList, destroy_encoder), 224);
    assert_eq!(offset_of!(FunctionList, open_encode_session_ex), 240);
    assert_eq!(offset_of!(FunctionList, register_resource), 248);
    assert_eq!(offset_of!(FunctionList, unregister_resource), 256);
    assert_eq!(offset_of!(FunctionList, get_last_error_string), 304);
    assert_eq!(offset_of!(FunctionList, get_encode_preset_config_ex), 320);
    assert_eq!(offset_of!(FunctionList, reserved2), 352);
}

#[test]
fn session_and_init_params_match_header_offsets() {
    assert_eq!(offset_of!(OpenSessionParams, device), 8);
    assert_eq!(offset_of!(OpenSessionParams, api_version), 24);
    assert_eq!(offset_of!(InitializeParams, encode_width), 36);
    assert_eq!(offset_of!(InitializeParams, enable_ptd), 64);
    assert_eq!(offset_of!(InitializeParams, priv_data_size), 72);
    assert_eq!(offset_of!(InitializeParams, priv_data), 80);
    assert_eq!(offset_of!(InitializeParams, encode_config), 88);
    assert_eq!(offset_of!(InitializeParams, max_encode_width), 96);
    assert_eq!(offset_of!(InitializeParams, tuning_info), 136);
    assert_eq!(offset_of!(InitializeParams, buffer_format), 140);
    assert_eq!(offset_of!(InitializeParams, reserved), 152);
}

#[test]
fn config_matches_header_offsets() {
    assert_eq!(offset_of!(Config, profile_guid), 4);
    assert_eq!(offset_of!(Config, gop_length), 20);
    assert_eq!(offset_of!(Config, frame_interval_p), 24);
    assert_eq!(offset_of!(Config, mv_precision), 36);
    assert_eq!(offset_of!(Config, rc_params), 40);
    assert_eq!(offset_of!(Config, h264), 168);
    assert_eq!(offset_of!(Config, reserved), 1960);
    assert_eq!(offset_of!(Config, reserved2), 3072);
    assert_eq!(offset_of!(PresetConfig, preset_cfg), 8);
    assert_eq!(offset_of!(PresetConfig, reserved1), 3592);
    assert_eq!(offset_of!(PresetConfig, reserved2), 4616);
}

#[test]
fn rate_control_and_h264_match_header_offsets() {
    assert_eq!(offset_of!(RcParams, average_bit_rate), 20);
    assert_eq!(offset_of!(RcParams, vbv_initial_delay), 32);
    assert_eq!(offset_of!(RcParams, flags), 36);
    assert_eq!(offset_of!(RcParams, multi_pass), 100);
    assert_eq!(offset_of!(H264Config, level), 4);
    assert_eq!(offset_of!(H264Config, idr_period), 8);
    assert_eq!(offset_of!(H264Config, slice_mode), 64);
    assert_eq!(offset_of!(H264Config, vui), 72);
    assert_eq!(offset_of!(H264Config, reserved1), 212);
    assert_eq!(offset_of!(H264Config, reserved2), 1280);
    assert_eq!(offset_of!(VuiParameters, colour_matrix), 32);
}

#[test]
fn resource_structs_match_header_offsets() {
    assert_eq!(offset_of!(RegisterResource, sub_resource_index), 20);
    assert_eq!(offset_of!(RegisterResource, resource_to_register), 24);
    assert_eq!(offset_of!(RegisterResource, registered_resource), 32);
    assert_eq!(offset_of!(RegisterResource, buffer_format), 40);
    assert_eq!(offset_of!(RegisterResource, buffer_usage), 44);
    assert_eq!(offset_of!(RegisterResource, chroma_offset), 56);
    assert_eq!(offset_of!(RegisterResource, reserved2), 1048);
    assert_eq!(offset_of!(MapInputResource, registered_resource), 16);
    assert_eq!(offset_of!(MapInputResource, mapped_resource), 24);
    assert_eq!(offset_of!(MapInputResource, mapped_buffer_fmt), 32);
    assert_eq!(offset_of!(MapInputResource, reserved2), 1040);
    assert_eq!(offset_of!(CreateBitstreamBuffer, bitstream_buffer), 16);
    assert_eq!(offset_of!(CreateBitstreamBuffer, reserved2), 264);
}

#[test]
fn picture_and_lock_structs_match_header_offsets() {
    assert_eq!(offset_of!(PicParams, encode_pic_flags), 16);
    assert_eq!(offset_of!(PicParams, input_time_stamp), 24);
    assert_eq!(offset_of!(PicParams, input_buffer), 40);
    assert_eq!(offset_of!(PicParams, output_bitstream), 48);
    assert_eq!(offset_of!(PicParams, buffer_fmt), 64);
    assert_eq!(offset_of!(PicParams, picture_type), 72);
    assert_eq!(offset_of!(PicParams, codec_pic_params), 80);
    assert_eq!(offset_of!(PicParams, tail), 1632);
    assert_eq!(offset_of!(LockBitstream, output_bitstream), 8);
    assert_eq!(offset_of!(LockBitstream, frame_idx), 24);
    assert_eq!(offset_of!(LockBitstream, bitstream_size_in_bytes), 36);
    assert_eq!(offset_of!(LockBitstream, output_time_stamp), 40);
    assert_eq!(offset_of!(LockBitstream, bitstream_buffer_ptr), 56);
    assert_eq!(offset_of!(LockBitstream, picture_type), 64);
    assert_eq!(offset_of!(LockBitstream, tail), 120);
}

#[test]
fn zeroed_structs_have_null_entries() {
    let list = FunctionList::zeroed();
    assert!(list.encode_picture.is_none());
    assert!(list.open_encode_session_ex.is_none());
    let lock = LockBitstream::zeroed();
    assert!(lock.bitstream_buffer_ptr.is_null());
    assert_eq!(lock.bitstream_size_in_bytes, 0);
}
