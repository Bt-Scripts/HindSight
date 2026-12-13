use crate::config::{Audio, Buffer, Capture, Config, EncoderChoice, General, Hotkey, Video};
use crate::gui::ui::Field;

pub const RESOLUTIONS: [(&str, Option<(u32, u32)>); 4] = [
    ("720p", Some((1280, 720))),
    ("1080p", Some((1920, 1080))),
    ("1440p", Some((2560, 1440))),
    ("Native", None),
];
pub const FRAME_RATES: [u32; 3] = [30, 60, 120];
pub const QUALITIES: [(&str, u32); 4] = [("Low", 8_000), ("Standard", 15_000), ("High", 25_000), ("Max", 40_000)];
pub const BUFFER_MINUTES: [u32; 5] = [5, 10, 15, 20, 30];
pub const AUDIO_KBPS: [u32; 3] = [128, 160, 192];
pub const CLIP_SECONDS: [u32; 4] = [30, 60, 120, 300];
pub const AUTOSAVE_SECONDS: [u32; 6] = [60, 120, 300, 600, 900, 0];
pub const ENCODERS: [(EncoderChoice, &str); 4] = [
    (EncoderChoice::Auto, "Automatic"),
    (EncoderChoice::Nvenc, "NVIDIA NVENC"),
    (EncoderChoice::Hardware, "Hardware (Media Foundation)"),
    (EncoderChoice::Software, "Software"),
];

pub fn labels(field: Field) -> &'static [&'static str] {
    match field {
        Field::Resolution => &["720p", "1080p", "1440p", "Native"],
        Field::FrameRate => &["30", "60", "120"],
        Field::Quality => &["Low", "Standard", "High", "Max"],
        Field::Buffer => &["5 min", "10 min", "15 min", "20 min", "30 min"],
        Field::AudioQuality => &["128 kbps", "160 kbps", "192 kbps"],
        Field::ClipLength => &["30 s", "1 min", "2 min", "5 min"],
        Field::AutosaveLength => &["1 min", "2 min", "5 min", "10 min", "15 min", "Whole buffer"],
        Field::Cursor
        | Field::Desktop
        | Field::Microphone
        | Field::PushToTalk
        | Field::StartWithWindows
        | Field::Encoder
        | Field::Source
        | Field::Autosave => &[],
    }
}

pub fn encoder_label(choice: EncoderChoice) -> &'static str {
    ENCODERS.iter().find(|(c, _)| *c == choice).map_or("Automatic", |(_, label)| label)
}

fn nearest(options: &[u32], value: u32) -> usize {
    options
        .iter()
        .enumerate()
        .min_by_key(|(_, o)| o.abs_diff(value))
        .map_or(0, |(i, _)| i)
}

pub fn selected(config: &Config, field: Field) -> Option<usize> {
    let index = match field {
        Field::Resolution => {
            let current = (config.video.width, config.video.height);
            RESOLUTIONS.iter().position(|(_, size)| *size == Some(current)).unwrap_or(RESOLUTIONS.len() - 1)
        }
        Field::FrameRate => nearest(&FRAME_RATES, config.video.fps),
        Field::Quality => {
            let rates: Vec<u32> = QUALITIES.iter().map(|(_, k)| *k).collect();
            nearest(&rates, config.video.bitrate_kbps)
        }
        Field::Buffer => nearest(&BUFFER_MINUTES, config.buffer.minutes),
        Field::AudioQuality => nearest(&AUDIO_KBPS, config.audio.bitrate_kbps),
        Field::ClipLength => nearest(&CLIP_SECONDS, config.hotkey.seconds),
        Field::AutosaveLength => autosave_index(config.capture.autosave_seconds),
        Field::Cursor
        | Field::Desktop
        | Field::Microphone
        | Field::PushToTalk
        | Field::StartWithWindows
        | Field::Encoder
        | Field::Source
        | Field::Autosave => return None,
    };
    Some(index)
}

pub fn switch_value(config: &Config, field: Field) -> bool {
    match field {
        Field::Cursor => config.video.capture_cursor,
        Field::Desktop => config.audio.desktop,
        Field::Microphone => config.audio.microphone,
        Field::PushToTalk => config.audio.push_to_talk,
        Field::StartWithWindows => config.general.start_with_windows,
        Field::Autosave => config.capture.autosave_on_close,
        _ => false,
    }
}

fn autosave_index(seconds: u32) -> usize {
    let timed = &AUTOSAVE_SECONDS[..AUTOSAVE_SECONDS.len() - 1];
    if seconds == 0 { AUTOSAVE_SECONDS.len() - 1 } else { nearest(timed, seconds) }
}

fn capped_autosave(seconds: u32, buffer_minutes: u32) -> u32 {
    if seconds == 0 { 0 } else { seconds.min(buffer_minutes * 60) }
}

pub fn apply_seg(config: &Config, field: Field, index: usize, native: (u32, u32)) -> Config {
    let pick = |options: &[u32]| options.get(index).copied();
    match field {
        Field::Resolution => match RESOLUTIONS.get(index) {
            Some((_, size)) => {
                let (width, height) = size.unwrap_or(native);
                with_video(config, Video { width: width & !1, height: height & !1, ..config.video.clone() })
            }
            None => config.clone(),
        },
        Field::FrameRate => match pick(&FRAME_RATES) {
            Some(fps) => with_video(config, Video { fps, ..config.video.clone() }),
            None => config.clone(),
        },
        Field::Quality => match QUALITIES.get(index) {
            Some((_, bitrate_kbps)) => with_video(config, Video { bitrate_kbps: *bitrate_kbps, ..config.video.clone() }),
            None => config.clone(),
        },
        Field::Buffer => match pick(&BUFFER_MINUTES) {
            Some(minutes) => Config {
                buffer: Buffer { minutes },
                hotkey: Hotkey { seconds: config.hotkey.seconds.min(minutes * 60), ..config.hotkey.clone() },
                capture: Capture {
                    autosave_seconds: capped_autosave(config.capture.autosave_seconds, minutes),
                    ..config.capture.clone()
                },
                ..config.clone()
            },
            None => config.clone(),
        },
        Field::AudioQuality => match pick(&AUDIO_KBPS) {
            Some(bitrate_kbps) => Config { audio: Audio { bitrate_kbps, ..config.audio.clone() }, ..config.clone() },
            None => config.clone(),
        },
        Field::ClipLength => match pick(&CLIP_SECONDS) {
            Some(seconds) => Config {
                hotkey: Hotkey { seconds: seconds.min(config.buffer.minutes * 60), ..config.hotkey.clone() },
                ..config.clone()
            },
            None => config.clone(),
        },
        Field::AutosaveLength => match pick(&AUTOSAVE_SECONDS) {
            Some(seconds) => Config {
                capture: Capture {
                    autosave_seconds: capped_autosave(seconds, config.buffer.minutes),
                    ..config.capture.clone()
                },
                ..config.clone()
            },
            None => config.clone(),
        },
        Field::Cursor
        | Field::Desktop
        | Field::Microphone
        | Field::PushToTalk
        | Field::StartWithWindows
        | Field::Encoder
        | Field::Source
        | Field::Autosave => config.clone(),
    }
}

pub fn apply_switch(config: &Config, field: Field) -> Config {
    let next = !switch_value(config, field);
    match field {
        Field::Cursor => with_video(config, Video { capture_cursor: next, ..config.video.clone() }),
        Field::Desktop => Config { audio: Audio { desktop: next, ..config.audio.clone() }, ..config.clone() },
        Field::Microphone => Config { audio: Audio { microphone: next, ..config.audio.clone() }, ..config.clone() },
        Field::PushToTalk => Config { audio: Audio { push_to_talk: next, ..config.audio.clone() }, ..config.clone() },
        Field::StartWithWindows => {
            Config { general: General { start_with_windows: next, ..config.general.clone() }, ..config.clone() }
        }
        Field::Autosave => Config { capture: Capture { autosave_on_close: next, ..config.capture.clone() }, ..config.clone() },
        _ => config.clone(),
    }
}

pub fn apply_encoder(config: &Config, encoder: EncoderChoice) -> Config {
    with_video(config, Video { encoder, ..config.video.clone() })
}

pub fn apply_shortcut(config: &Config, keys: &str) -> Config {
    Config { hotkey: Hotkey { keys: keys.to_string(), ..config.hotkey.clone() }, ..config.clone() }
}

pub fn apply_ptt_key(config: &Config, key: &str) -> Config {
    Config { audio: Audio { push_to_talk_key: key.to_string(), ..config.audio.clone() }, ..config.clone() }
}

pub fn ptt_enabled(config: &Config) -> bool {
    config.audio.microphone
}

pub fn ptt_key_enabled(config: &Config) -> bool {
    config.audio.microphone && config.audio.push_to_talk
}

pub fn apply_clips_dir(config: &Config, dir: &str) -> Config {
    Config { general: General { clips_dir: dir.to_string(), ..config.general.clone() }, ..config.clone() }
}

pub fn autosave_enabled(config: &Config) -> bool {
    config.capture.is_app()
}

pub fn autosave_length_enabled(config: &Config) -> bool {
    config.capture.autosave_armed()
}

pub fn needs_restart(field: Field) -> bool {
    matches!(
        field,
        Field::Resolution | Field::FrameRate | Field::Quality | Field::Encoder | Field::Cursor | Field::Buffer | Field::Source
    )
}

fn with_video(config: &Config, video: Video) -> Config {
    Config { video, ..config.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NATIVE: (u32, u32) = (3440, 1440);

    #[test]
    fn defaults_select_expected_segments() {
        let c = Config::default();
        assert_eq!(selected(&c, Field::Resolution), Some(1));
        assert_eq!(selected(&c, Field::FrameRate), Some(1));
        assert_eq!(selected(&c, Field::Quality), Some(1));
        assert_eq!(selected(&c, Field::Buffer), Some(2));
        assert_eq!(selected(&c, Field::AudioQuality), Some(1));
        assert_eq!(selected(&c, Field::ClipLength), Some(2));
        assert_eq!(selected(&c, Field::Cursor), None);
    }

    #[test]
    fn native_resolution_uses_monitor_size() {
        let c = apply_seg(&Config::default(), Field::Resolution, 3, NATIVE);
        assert_eq!((c.video.width, c.video.height), NATIVE);
        assert_eq!(selected(&c, Field::Resolution), Some(3));
        let back = apply_seg(&c, Field::Resolution, 0, NATIVE);
        assert_eq!((back.video.width, back.video.height), (1280, 720));
    }

    #[test]
    fn quality_and_rates_map_to_config() {
        let c = apply_seg(&Config::default(), Field::Quality, 3, NATIVE);
        assert_eq!(c.video.bitrate_kbps, 40_000);
        let c = apply_seg(&c, Field::FrameRate, 2, NATIVE);
        assert_eq!(c.video.fps, 120);
        let c = apply_seg(&c, Field::AudioQuality, 2, NATIVE);
        assert_eq!(c.audio.bitrate_kbps, 192);
    }

    #[test]
    fn shorter_buffer_caps_clip_length() {
        let c = apply_seg(&Config::default(), Field::ClipLength, 3, NATIVE);
        assert_eq!(c.hotkey.seconds, 300);
        let c = apply_seg(&c, Field::Buffer, 0, NATIVE);
        assert_eq!(c.buffer.minutes, 5);
        assert_eq!(c.hotkey.seconds, 300);
        let c = apply_seg(&Config { buffer: Buffer { minutes: 1 }, ..Config::default() }, Field::ClipLength, 3, NATIVE);
        assert_eq!(c.hotkey.seconds, 60);
    }

    #[test]
    fn out_of_range_index_changes_nothing() {
        let c = Config::default();
        assert_eq!(apply_seg(&c, Field::FrameRate, 9, NATIVE), c);
    }

    #[test]
    fn switches_flip_one_field() {
        let c = Config::default();
        let flipped = apply_switch(&c, Field::Microphone);
        assert!(flipped.audio.microphone);
        assert_eq!(flipped.video, c.video);
        assert!(!apply_switch(&c, Field::Cursor).video.capture_cursor);
        assert!(apply_switch(&c, Field::StartWithWindows).general.start_with_windows);
    }

    #[test]
    fn encoder_shortcut_and_folder() {
        let c = apply_encoder(&Config::default(), EncoderChoice::Software);
        assert_eq!(c.video.encoder, EncoderChoice::Software);
        assert_eq!(encoder_label(EncoderChoice::Nvenc), "NVIDIA NVENC");
        assert_eq!(apply_shortcut(&c, "Alt+F10").hotkey.keys, "Alt+F10");
        assert_eq!(apply_clips_dir(&c, "D:\\Clips").general.clips_dir, "D:\\Clips");
    }

    #[test]
    fn restart_fields() {
        assert!(needs_restart(Field::Resolution));
        assert!(needs_restart(Field::Encoder));
        assert!(needs_restart(Field::Source));
        assert!(!needs_restart(Field::Microphone));
        assert!(!needs_restart(Field::ClipLength));
        assert!(!needs_restart(Field::Autosave));
        assert!(!needs_restart(Field::AutosaveLength));
    }

    #[test]
    fn autosave_length_maps_to_seconds() {
        let c = Config::default();
        assert_eq!(selected(&c, Field::AutosaveLength), Some(2));
        assert_eq!(labels(Field::AutosaveLength).len(), AUTOSAVE_SECONDS.len());
        let ten = apply_seg(&c, Field::AutosaveLength, 3, NATIVE);
        assert_eq!(ten.capture.autosave_seconds, 600);
        let whole = apply_seg(&c, Field::AutosaveLength, 5, NATIVE);
        assert_eq!(whole.capture.autosave_seconds, 0);
        assert_eq!(selected(&whole, Field::AutosaveLength), Some(5));
        assert_eq!(whole.capture.source, c.capture.source);
    }

    #[test]
    fn autosave_length_never_exceeds_the_buffer() {
        let short = Config { buffer: Buffer { minutes: 5 }, ..Config::default() };
        let c = apply_seg(&short, Field::AutosaveLength, 4, NATIVE);
        assert_eq!(c.capture.autosave_seconds, 300);
        let fifteen = apply_seg(&Config::default(), Field::AutosaveLength, 4, NATIVE);
        let shrunk = apply_seg(&fifteen, Field::Buffer, 0, NATIVE);
        assert_eq!(shrunk.capture.autosave_seconds, 300);
        let whole = apply_seg(&Config::default(), Field::AutosaveLength, 5, NATIVE);
        assert_eq!(apply_seg(&whole, Field::Buffer, 0, NATIVE).capture.autosave_seconds, 0);
    }

    #[test]
    fn autosave_switch_flips_only_the_toggle() {
        let c = Config::default();
        assert!(switch_value(&c, Field::Autosave));
        let off = apply_switch(&c, Field::Autosave);
        assert!(!off.capture.autosave_on_close);
        assert!(off.capture.same_target(&c.capture));
        assert_eq!(off.capture.autosave_seconds, c.capture.autosave_seconds);
    }
}
