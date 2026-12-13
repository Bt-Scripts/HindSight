use windows::core::GUID;

pub const API_MAJOR: u32 = 12;
pub const API_MINOR: u32 = 1;
pub const API_VERSION: u32 = api_version(API_MAJOR, API_MINOR);

const STRUCT_VERSION_TAG: u32 = 0x7 << 28;
const EXTENDED_STRUCT_FLAG: u32 = 1 << 31;
const MAX_VERSION_MINOR_BITS: u32 = 4;
const MAX_VERSION_MINOR_MASK: u32 = (1 << MAX_VERSION_MINOR_BITS) - 1;

pub const fn api_version(major: u32, minor: u32) -> u32 {
    major | (minor << 24)
}

pub const fn struct_version(revision: u32) -> u32 {
    API_VERSION | (revision << 16) | STRUCT_VERSION_TAG
}

pub const fn extended_struct_version(revision: u32) -> u32 {
    struct_version(revision) | EXTENDED_STRUCT_FLAG
}

pub const fn split_max_version(reported: u32) -> (u32, u32) {
    (
        reported >> MAX_VERSION_MINOR_BITS,
        reported & MAX_VERSION_MINOR_MASK,
    )
}

pub const fn driver_supports_api(reported: u32) -> bool {
    let (major, minor) = split_max_version(reported);
    major > API_MAJOR || (major == API_MAJOR && minor >= API_MINOR)
}

pub const FUNCTION_LIST_VER: u32 = struct_version(2);
pub const OPEN_SESSION_VER: u32 = struct_version(1);
pub const INITIALIZE_PARAMS_VER: u32 = extended_struct_version(6);
pub const CONFIG_VER: u32 = extended_struct_version(8);
pub const PRESET_CONFIG_VER: u32 = extended_struct_version(4);
pub const RC_PARAMS_VER: u32 = struct_version(1);
pub const REGISTER_RESOURCE_VER: u32 = struct_version(4);
pub const MAP_INPUT_RESOURCE_VER: u32 = struct_version(4);
pub const CREATE_BITSTREAM_BUFFER_VER: u32 = struct_version(1);
pub const PIC_PARAMS_VER: u32 = extended_struct_version(6);
pub const LOCK_BITSTREAM_VER: u32 = extended_struct_version(1);

pub const DEVICE_TYPE_DIRECTX: u32 = 0;
pub const INPUT_RESOURCE_TYPE_DIRECTX: u32 = 0;
pub const BUFFER_USAGE_INPUT_IMAGE: u32 = 0;
pub const BUFFER_FORMAT_NV12: u32 = 1;
pub const MEMORY_HEAP_AUTOSELECT: u32 = 0;

pub const RC_MODE_CBR: u32 = 2;
pub const TUNING_LOW_LATENCY: u32 = 2;

pub const PIC_STRUCT_FRAME: u32 = 1;
pub const PIC_TYPE_IDR: u32 = 3;

pub const PIC_FLAG_FORCE_IDR: u32 = 0x2;
pub const PIC_FLAG_OUTPUT_SPSPPS: u32 = 0x4;
pub const PIC_FLAG_EOS: u32 = 0x8;

pub const RC_FLAG_ENABLE_LOOKAHEAD: u32 = 1 << 5;
pub const RC_FLAG_ZERO_REORDER_DELAY: u32 = 1 << 9;

pub const H264_FLAG_OUTPUT_BUFFERING_PERIOD_SEI: u32 = 1 << 4;
pub const H264_FLAG_OUTPUT_PICTURE_TIMING_SEI: u32 = 1 << 5;
pub const H264_FLAG_OUTPUT_AUD: u32 = 1 << 6;
pub const H264_FLAG_DISABLE_SPSPPS: u32 = 1 << 7;
pub const H264_FLAG_REPEAT_SPSPPS: u32 = 1 << 12;

pub const VUI_VIDEO_FORMAT_UNSPECIFIED: u32 = 5;
pub const VUI_BT709: u32 = 1;

pub const CODEC_H264: GUID = GUID::from_u128(0x6bc82762_4e63_4ca4_aa85_1e50f321f6bf);
pub const PROFILE_H264_HIGH: GUID = GUID::from_u128(0xe7cbc309_4f7a_4b89_af2a_d537c92be310);
pub const PRESET_P1: GUID = GUID::from_u128(0xfc0a8d3e_45f8_4cf8_80c7_298871590ebf);
pub const PRESET_P2: GUID = GUID::from_u128(0xf581cfb8_88d6_4381_93f0_df13f9c27dab);
pub const PRESET_P3: GUID = GUID::from_u128(0x36850110_3a07_441f_94d5_3670631f91f6);
pub const PRESET_P4: GUID = GUID::from_u128(0x90a7b826_df06_4862_b9d2_cd6d73a08681);

pub mod status {
    pub const SUCCESS: u32 = 0;
    pub const NO_ENCODE_DEVICE: u32 = 1;
    pub const UNSUPPORTED_DEVICE: u32 = 2;
    pub const DEVICE_NOT_EXIST: u32 = 5;
    pub const OUT_OF_MEMORY: u32 = 10;
    pub const INCOMPATIBLE_CLIENT_KEY: u32 = 21;

    const NAMES: [&str; 27] = [
        "NV_ENC_SUCCESS",
        "NV_ENC_ERR_NO_ENCODE_DEVICE",
        "NV_ENC_ERR_UNSUPPORTED_DEVICE",
        "NV_ENC_ERR_INVALID_ENCODERDEVICE",
        "NV_ENC_ERR_INVALID_DEVICE",
        "NV_ENC_ERR_DEVICE_NOT_EXIST",
        "NV_ENC_ERR_INVALID_PTR",
        "NV_ENC_ERR_INVALID_EVENT",
        "NV_ENC_ERR_INVALID_PARAM",
        "NV_ENC_ERR_INVALID_CALL",
        "NV_ENC_ERR_OUT_OF_MEMORY",
        "NV_ENC_ERR_ENCODER_NOT_INITIALIZED",
        "NV_ENC_ERR_UNSUPPORTED_PARAM",
        "NV_ENC_ERR_LOCK_BUSY",
        "NV_ENC_ERR_NOT_ENOUGH_BUFFER",
        "NV_ENC_ERR_INVALID_VERSION",
        "NV_ENC_ERR_MAP_FAILED",
        "NV_ENC_ERR_NEED_MORE_INPUT",
        "NV_ENC_ERR_ENCODER_BUSY",
        "NV_ENC_ERR_EVENT_NOT_REGISTERD",
        "NV_ENC_ERR_GENERIC",
        "NV_ENC_ERR_INCOMPATIBLE_CLIENT_KEY",
        "NV_ENC_ERR_UNIMPLEMENTED",
        "NV_ENC_ERR_RESOURCE_REGISTER_FAILED",
        "NV_ENC_ERR_RESOURCE_NOT_REGISTERED",
        "NV_ENC_ERR_RESOURCE_NOT_MAPPED",
        "NV_ENC_ERR_NEED_MORE_OUTPUT",
    ];

    pub fn name(code: u32) -> &'static str {
        usize::try_from(code)
            .ok()
            .and_then(|index| NAMES.get(index))
            .copied()
            .unwrap_or("unknown NVENCSTATUS")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_version_matches_header_macro() {
        assert_eq!(API_VERSION, 0x0100_000c);
        assert_eq!(api_version(13, 0), 13);
    }

    #[test]
    fn struct_versions_match_header_macros() {
        assert_eq!(FUNCTION_LIST_VER, 0x7102_000c);
        assert_eq!(OPEN_SESSION_VER, 0x7101_000c);
        assert_eq!(INITIALIZE_PARAMS_VER, 0xf106_000c);
        assert_eq!(CONFIG_VER, 0xf108_000c);
        assert_eq!(PRESET_CONFIG_VER, 0xf104_000c);
        assert_eq!(RC_PARAMS_VER, 0x7101_000c);
        assert_eq!(REGISTER_RESOURCE_VER, 0x7104_000c);
        assert_eq!(MAP_INPUT_RESOURCE_VER, 0x7104_000c);
        assert_eq!(CREATE_BITSTREAM_BUFFER_VER, 0x7101_000c);
        assert_eq!(PIC_PARAMS_VER, 0xf106_000c);
        assert_eq!(LOCK_BITSTREAM_VER, 0xf101_000c);
    }

    #[test]
    fn max_version_packs_major_above_four_minor_bits() {
        assert_eq!(split_max_version(0xd1), (13, 1));
        assert_eq!(split_max_version(0xc1), (12, 1));
    }

    #[test]
    fn driver_support_requires_at_least_the_compiled_api() {
        assert!(driver_supports_api(0xc1));
        assert!(driver_supports_api(0xc2));
        assert!(driver_supports_api(0xd0));
        assert!(!driver_supports_api(0xc0));
        assert!(!driver_supports_api(0xb5));
        assert!(!driver_supports_api(0));
    }

    #[test]
    fn guids_match_header_definitions() {
        assert_eq!(
            CODEC_H264,
            GUID::from_values(
                0x6bc82762,
                0x4e63,
                0x4ca4,
                [0xaa, 0x85, 0x1e, 0x50, 0xf3, 0x21, 0xf6, 0xbf]
            )
        );
        assert_eq!(
            PRESET_P1,
            GUID::from_values(
                0xfc0a8d3e,
                0x45f8,
                0x4cf8,
                [0x80, 0xc7, 0x29, 0x88, 0x71, 0x59, 0x0e, 0xbf]
            )
        );
    }

    #[test]
    fn status_names_follow_enum_order() {
        assert_eq!(status::name(status::SUCCESS), "NV_ENC_SUCCESS");
        assert_eq!(
            status::name(status::DEVICE_NOT_EXIST),
            "NV_ENC_ERR_DEVICE_NOT_EXIST"
        );
        assert_eq!(
            status::name(status::OUT_OF_MEMORY),
            "NV_ENC_ERR_OUT_OF_MEMORY"
        );
        assert_eq!(status::name(26), "NV_ENC_ERR_NEED_MORE_OUTPUT");
        assert_eq!(status::name(999), "unknown NVENCSTATUS");
    }
}
