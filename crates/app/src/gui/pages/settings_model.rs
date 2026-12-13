use crate::config::{Audio, Buffer, Config, EncoderChoice, General, Hotkey, Video};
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
        Field::Cursor | Field::Desktop | Field::Microphone | Field::StartWithWindows | Field::Encoder | Field::Source => &[],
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
        Field::Cursor | Field::Desktop | Field::Microphone | Field::StartWithWindows | Field::Encoder | Field::Source => return None,
    };
    Some(index)
}

pub fn switch_value(config: &Config, field: Field) -> bool {
    match field {
        Field::Cursor => config.video.capture_cursor,
        Field::Desktop => config.audio.desktop,
        Field::Microphone => config.audio.microphone,
        Field::StartWithWindows => config.general.start_with_windows,
        _ => false,
    }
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
        Field::Cursor | Field::Desktop | Field::Microphone | Field::StartWithWindows | Field::Encoder | Field::Source => config.clone(),
    }
}

pub fn apply_switch(config: &Config, field: Field) -> Config {
    let next = !switch_value(config, field);
    match field {
        Field::Cursor => with_video(config, Video { capture_cursor: next, ..config.video.clone() }),
        Field::Desktop => Config { audio: Audio { desktop: next, ..config.audio.clone() }, ..config.clone() },
        Field::Microphone => Config { audio: Audio { microphone: next, ..config.audio.clone() }, ..config.clone() },
        Field::StartWithWindows => {
            Config { general: General { start_with_windows: next, ..config.general.clone() }, ..config.clone() }
        }
        _ => config.clone(),
    }
}

pub fn apply_encoder(config: &Config, encoder: EncoderChoice) -> Config {
    with_video(config, Video { encoder, ..config.video.clone() })
}

pub fn apply_shortcut(config: &Config, keys: &str) -> Config {
    Config { hotkey: Hotkey { keys: keys.to_string(), ..config.hotkey.clone() }, ..config.clone() }
}

pub fn apply_clips_dir(config: &Config, dir: &str) -> Config {
    Config { general: General { clips_dir: dir.to_string(), ..config.general.clone() }, ..config.clone() }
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
    }
}
