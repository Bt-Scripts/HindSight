use std::path::PathBuf;

use super::error::RecorderError;
use crate::audio::SUPPORTED_BITRATES_KBPS;
use crate::buffer::select::HUNDRED_NS_PER_SECOND;
use crate::capture::CaptureTarget;
use crate::encode::{EncoderPreference, EncoderSettings};

pub const CHUNK_SECONDS: u32 = 2;
pub const RETENTION_EXTRA_CHUNKS: u32 = 2;
pub const RETENTION_SLACK_SECONDS: u32 = 2;
const MAX_BUFFER_MINUTES: u32 = 60;
const MAX_FPS: u32 = 240;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecorderConfig {
    pub buffer_dir: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub encoder: EncoderPreference,
    pub capture_cursor: bool,
    pub desktop_audio: bool,
    pub microphone: bool,
    pub audio_kbps: u32,
    pub push_to_talk: Option<u32>,
    pub buffer_minutes: u32,
    pub target: CaptureTarget,
}

impl RecorderConfig {
    pub fn new(buffer_dir: PathBuf) -> RecorderConfig {
        RecorderConfig {
            buffer_dir,
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 15_000,
            encoder: EncoderPreference::Auto,
            capture_cursor: true,
            desktop_audio: true,
            microphone: false,
            audio_kbps: 160,
            push_to_talk: None,
            buffer_minutes: 15,
            target: CaptureTarget::PrimaryMonitor,
        }
    }

    pub fn validate(&self) -> Result<(), RecorderError> {
        let invalid = |msg: String| Err(RecorderError::InvalidConfig(msg));
        if self.buffer_dir.as_os_str().is_empty() {
            return invalid("buffer_dir is empty".into());
        }
        if self.fps == 0 || self.fps > MAX_FPS {
            return invalid(format!("fps {} is outside 1..={MAX_FPS}", self.fps));
        }
        if self.buffer_minutes == 0 || self.buffer_minutes > MAX_BUFFER_MINUTES {
            return invalid(format!(
                "buffer_minutes {} is outside 1..={MAX_BUFFER_MINUTES}",
                self.buffer_minutes
            ));
        }
        validate_target(&self.target)?;
        if (self.desktop_audio || self.microphone)
            && !SUPPORTED_BITRATES_KBPS.contains(&self.audio_kbps)
        {
            return invalid(format!("audio_kbps {} is not supported", self.audio_kbps));
        }
        self.encoder_settings()
            .validate()
            .map_err(|err| RecorderError::InvalidConfig(err.to_string()))
    }

    pub fn gop_frames(&self) -> u32 {
        self.fps.saturating_mul(CHUNK_SECONDS)
    }

    pub fn encoder_settings(&self) -> EncoderSettings {
        EncoderSettings {
            width: self.width,
            height: self.height,
            fps: self.fps,
            bitrate_kbps: self.bitrate_kbps,
            gop_frames: self.gop_frames(),
        }
    }

    pub fn retention_100ns(&self) -> i64 {
        retention_100ns(self.buffer_minutes)
    }
}

pub fn validate_target(target: &CaptureTarget) -> Result<(), RecorderError> {
    match target {
        CaptureTarget::Window { exe, .. } if exe.trim().is_empty() => Err(
            RecorderError::InvalidConfig("window target has no executable name".into()),
        ),
        _ => Ok(()),
    }
}

pub fn retention_seconds(buffer_minutes: u32) -> u32 {
    buffer_minutes
        .saturating_mul(60)
        .saturating_add(RETENTION_EXTRA_CHUNKS * CHUNK_SECONDS)
        .saturating_add(RETENTION_SLACK_SECONDS)
}

pub fn retention_100ns(buffer_minutes: u32) -> i64 {
    i64::from(retention_seconds(buffer_minutes)) * HUNDRED_NS_PER_SECOND
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> RecorderConfig {
        RecorderConfig::new(PathBuf::from("buf"))
    }

    #[test]
    fn retention_is_minutes_plus_two_chunks_plus_slack() {
        assert_eq!(retention_seconds(1), 60 + 4 + 2);
        assert_eq!(retention_seconds(15), 900 + 6);
        assert_eq!(retention_100ns(1), 66 * 10_000_000);
    }

    #[test]
    fn gop_is_two_seconds_of_frames() {
        assert_eq!(config().gop_frames(), 120);
        let thirty = RecorderConfig {
            fps: 30,
            ..config()
        };
        assert_eq!(thirty.encoder_settings().gop_frames, 60);
    }

    #[test]
    fn defaults_validate() {
        assert!(config().validate().is_ok());
        assert_eq!(config().target, CaptureTarget::PrimaryMonitor);
    }

    #[test]
    fn invalid_values_are_rejected() {
        let cases = [
            RecorderConfig { fps: 0, ..config() },
            RecorderConfig {
                buffer_minutes: 0,
                ..config()
            },
            RecorderConfig {
                audio_kbps: 150,
                ..config()
            },
            RecorderConfig {
                width: 1921,
                ..config()
            },
            RecorderConfig {
                buffer_dir: PathBuf::new(),
                ..config()
            },
            RecorderConfig {
                target: CaptureTarget::Window {
                    exe: " ".into(),
                    title: "Game".into(),
                },
                ..config()
            },
        ];
        for case in cases {
            assert!(
                matches!(case.validate(), Err(RecorderError::InvalidConfig(_))),
                "{case:?}"
            );
        }
    }

    #[test]
    fn retarget_validation_accepts_monitors_and_named_windows() {
        assert!(validate_target(&CaptureTarget::PrimaryMonitor).is_ok());
        let named = CaptureTarget::Window {
            exe: "game.exe".into(),
            title: String::new(),
        };
        assert!(validate_target(&named).is_ok());
        let blank = CaptureTarget::Window {
            exe: String::new(),
            title: "Game".into(),
        };
        assert!(matches!(
            validate_target(&blank),
            Err(RecorderError::InvalidConfig(_))
        ));
    }

    #[test]
    fn audio_bitrate_is_ignored_without_audio() {
        let silent = RecorderConfig {
            desktop_audio: false,
            microphone: false,
            audio_kbps: 1,
            ..config()
        };
        assert!(silent.validate().is_ok());
    }
}
