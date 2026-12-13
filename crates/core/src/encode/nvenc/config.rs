use core::marker::PhantomData;

use windows::core::GUID;

use super::super::settings::EncoderSettings;
use super::api::{
    BUFFER_FORMAT_NV12, CODEC_H264, CONFIG_VER, H264_FLAG_DISABLE_SPSPPS, H264_FLAG_OUTPUT_AUD,
    H264_FLAG_OUTPUT_BUFFERING_PERIOD_SEI, H264_FLAG_OUTPUT_PICTURE_TIMING_SEI,
    H264_FLAG_REPEAT_SPSPPS, INITIALIZE_PARAMS_VER, PRESET_P1, PRESET_P2, PRESET_P3, PRESET_P4,
    PROFILE_H264_HIGH, RC_FLAG_ENABLE_LOOKAHEAD, RC_FLAG_ZERO_REORDER_DELAY, RC_MODE_CBR,
    RC_PARAMS_VER, TUNING_LOW_LATENCY, VUI_BT709, VUI_VIDEO_FORMAT_UNSPECIFIED,
};
use super::structs::{Config, H264Config, InitializeParams, RcParams, VuiParameters};

pub const TUNING: u32 = TUNING_LOW_LATENCY;

const BITS_PER_KILOBIT: u32 = 1000;
const NO_B_FRAMES: i32 = 1;
const P4_MAX_PIXEL_RATE: u64 = 1920 * 1080 * 60;
const P3_MAX_PIXEL_RATE: u64 = 2560 * 1440 * 60;
const P2_MAX_PIXEL_RATE: u64 = 3840 * 2160 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    P1,
    P2,
    P3,
    P4,
}

impl Preset {
    pub fn guid(self) -> GUID {
        match self {
            Self::P1 => PRESET_P1,
            Self::P2 => PRESET_P2,
            Self::P3 => PRESET_P3,
            Self::P4 => PRESET_P4,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::P1 => "P1",
            Self::P2 => "P2",
            Self::P3 => "P3",
            Self::P4 => "P4",
        }
    }
}

pub fn pixel_rate(settings: &EncoderSettings) -> u64 {
    u64::from(settings.width) * u64::from(settings.height) * u64::from(settings.fps)
}

pub fn preset_for(settings: &EncoderSettings) -> Preset {
    match pixel_rate(settings) {
        rate if rate <= P4_MAX_PIXEL_RATE => Preset::P4,
        rate if rate <= P3_MAX_PIXEL_RATE => Preset::P3,
        rate if rate <= P2_MAX_PIXEL_RATE => Preset::P2,
        _ => Preset::P1,
    }
}

pub fn bits_per_second(settings: &EncoderSettings) -> u32 {
    settings.bitrate_kbps.saturating_mul(BITS_PER_KILOBIT)
}

pub fn apply_settings(config: &mut Config, settings: &EncoderSettings) {
    config.version = CONFIG_VER;
    config.profile_guid = PROFILE_H264_HIGH;
    config.gop_length = settings.gop_frames;
    config.frame_interval_p = NO_B_FRAMES;
    apply_rate_control(&mut config.rc_params, settings);
    apply_h264(&mut config.h264, settings);
}

fn apply_rate_control(rc: &mut RcParams, settings: &EncoderSettings) {
    let bps = bits_per_second(settings);
    rc.version = RC_PARAMS_VER;
    rc.rate_control_mode = RC_MODE_CBR;
    rc.average_bit_rate = bps;
    rc.max_bit_rate = bps;
    rc.vbv_buffer_size = bps;
    rc.vbv_initial_delay = bps;
    rc.flags = (rc.flags & !RC_FLAG_ENABLE_LOOKAHEAD) | RC_FLAG_ZERO_REORDER_DELAY;
}

fn apply_h264(h264: &mut H264Config, settings: &EncoderSettings) {
    let cleared = H264_FLAG_DISABLE_SPSPPS
        | H264_FLAG_OUTPUT_BUFFERING_PERIOD_SEI
        | H264_FLAG_OUTPUT_PICTURE_TIMING_SEI;
    h264.flags = (h264.flags & !cleared) | H264_FLAG_REPEAT_SPSPPS | H264_FLAG_OUTPUT_AUD;
    h264.idr_period = settings.gop_frames;
    h264.slice_mode = 0;
    h264.slice_mode_data = 0;
    apply_bt709_limited(&mut h264.vui);
}

fn apply_bt709_limited(vui: &mut VuiParameters) {
    vui.video_signal_type_present_flag = 1;
    vui.video_format = VUI_VIDEO_FORMAT_UNSPECIFIED;
    vui.video_full_range_flag = 0;
    vui.colour_description_present_flag = 1;
    vui.colour_primaries = VUI_BT709;
    vui.transfer_characteristics = VUI_BT709;
    vui.colour_matrix = VUI_BT709;
}

pub struct InitRequest<'config> {
    params: InitializeParams,
    config: PhantomData<&'config mut Config>,
}

impl InitRequest<'_> {
    #[cfg(test)]
    pub fn params(&self) -> &InitializeParams {
        &self.params
    }

    pub fn params_mut(&mut self) -> &mut InitializeParams {
        &mut self.params
    }
}

pub fn initialize_request<'config>(
    settings: &EncoderSettings,
    preset: Preset,
    config: &'config mut Config,
) -> InitRequest<'config> {
    let mut params = InitializeParams::zeroed();
    params.version = INITIALIZE_PARAMS_VER;
    params.encode_guid = CODEC_H264;
    params.preset_guid = preset.guid();
    params.encode_width = settings.width;
    params.encode_height = settings.height;
    params.dar_width = settings.width;
    params.dar_height = settings.height;
    params.frame_rate_num = settings.fps;
    params.frame_rate_den = 1;
    params.enable_encode_async = 0;
    params.enable_ptd = 1;
    params.encode_config = config;
    params.max_encode_width = settings.width;
    params.max_encode_height = settings.height;
    params.tuning_info = TUNING;
    params.buffer_format = BUFFER_FORMAT_NV12;
    InitRequest {
        params,
        config: PhantomData,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(width: u32, height: u32, fps: u32) -> EncoderSettings {
        EncoderSettings {
            width,
            height,
            fps,
            bitrate_kbps: 15_000,
            gop_frames: 120,
        }
    }

    #[test]
    fn preset_tiers_follow_pixel_rate() {
        assert_eq!(preset_for(&settings(1280, 720, 60)), Preset::P4);
        assert_eq!(preset_for(&settings(1920, 1080, 60)), Preset::P4);
        assert_eq!(preset_for(&settings(2560, 1440, 60)), Preset::P3);
        assert_eq!(preset_for(&settings(1920, 1080, 120)), Preset::P2);
        assert_eq!(preset_for(&settings(3840, 2160, 60)), Preset::P2);
        assert_eq!(preset_for(&settings(3840, 2160, 120)), Preset::P1);
        assert_eq!(Preset::P4.guid(), PRESET_P4);
        assert_eq!(Preset::P1.label(), "P1");
    }

    #[test]
    fn config_maps_cbr_gop_and_profile() {
        let mut config = Config::zeroed();
        apply_settings(&mut config, &settings(1920, 1080, 60));
        assert_eq!(config.version, CONFIG_VER);
        assert_eq!(config.profile_guid, PROFILE_H264_HIGH);
        assert_eq!(config.gop_length, 120);
        assert_eq!(config.frame_interval_p, 1);
        assert_eq!(config.h264.idr_period, 120);
        let rc = config.rc_params;
        assert_eq!(rc.rate_control_mode, RC_MODE_CBR);
        assert_eq!(rc.average_bit_rate, 15_000_000);
        assert_eq!(rc.max_bit_rate, 15_000_000);
        assert_eq!(rc.vbv_buffer_size, 15_000_000);
    }

    #[test]
    fn h264_flags_repeat_parameter_sets_and_keep_preset_bits() {
        let mut config = Config::zeroed();
        let preset_bit = 1 << 3;
        config.h264.flags =
            preset_bit | H264_FLAG_DISABLE_SPSPPS | H264_FLAG_OUTPUT_PICTURE_TIMING_SEI;
        config.rc_params.flags = RC_FLAG_ENABLE_LOOKAHEAD | 1;
        apply_settings(&mut config, &settings(1920, 1080, 60));
        let flags = config.h264.flags;
        assert_ne!(flags & H264_FLAG_REPEAT_SPSPPS, 0);
        assert_ne!(flags & H264_FLAG_OUTPUT_AUD, 0);
        assert_eq!(flags & H264_FLAG_DISABLE_SPSPPS, 0);
        assert_eq!(flags & H264_FLAG_OUTPUT_PICTURE_TIMING_SEI, 0);
        assert_ne!(flags & preset_bit, 0);
        assert_eq!(config.rc_params.flags & RC_FLAG_ENABLE_LOOKAHEAD, 0);
        assert_ne!(config.rc_params.flags & RC_FLAG_ZERO_REORDER_DELAY, 0);
        assert_ne!(config.rc_params.flags & 1, 0);
    }

    #[test]
    fn vui_signals_bt709_limited_range() {
        let mut config = Config::zeroed();
        apply_settings(&mut config, &settings(1920, 1080, 60));
        let vui = config.h264.vui;
        assert_eq!(vui.video_signal_type_present_flag, 1);
        assert_eq!(vui.video_full_range_flag, 0);
        assert_eq!(
            (
                vui.colour_primaries,
                vui.transfer_characteristics,
                vui.colour_matrix
            ),
            (1, 1, 1)
        );
    }

    #[test]
    fn bitrate_saturates_instead_of_wrapping() {
        let huge = EncoderSettings {
            bitrate_kbps: u32::MAX,
            ..settings(1920, 1080, 60)
        };
        assert_eq!(bits_per_second(&huge), u32::MAX);
    }

    #[test]
    fn init_request_points_at_config_and_enables_ptd() {
        let mut config = Config::zeroed();
        let expected: *mut Config = &mut config;
        let hd = settings(1920, 1080, 60);
        let request = initialize_request(&hd, Preset::P4, &mut config);
        let params = request.params();
        assert_eq!(params.version, INITIALIZE_PARAMS_VER);
        assert_eq!(params.encode_guid, CODEC_H264);
        assert_eq!(params.preset_guid, PRESET_P4);
        assert_eq!((params.encode_width, params.encode_height), (1920, 1080));
        assert_eq!((params.frame_rate_num, params.frame_rate_den), (60, 1));
        assert_eq!(params.enable_ptd, 1);
        assert_eq!(params.enable_encode_async, 0);
        assert_eq!(params.tuning_info, TUNING_LOW_LATENCY);
        assert_eq!(params.buffer_format, BUFFER_FORMAT_NV12);
        assert_eq!(params.encode_config, expected);
    }
}
