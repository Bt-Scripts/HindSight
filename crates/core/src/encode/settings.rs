use super::error::EncodeError;

pub const HNS_PER_SECOND: i64 = 10_000_000;

const MAX_DIMENSION: u32 = 8192;
const MAX_FPS: u32 = 240;
const MAX_BITRATE_KBPS: u32 = 500_000;
const BITS_PER_KILOBIT: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub gop_frames: u32,
}

impl EncoderSettings {
    pub fn validate(&self) -> Result<(), EncodeError> {
        let fail = |msg: String| Err(EncodeError::InvalidSettings(msg));
        if self.width == 0 || self.height == 0 {
            return fail(format!(
                "frame size {}x{} is empty",
                self.width, self.height
            ));
        }
        if !self.width.is_multiple_of(2) || !self.height.is_multiple_of(2) {
            return fail(format!(
                "NV12 needs even dimensions, got {}x{}",
                self.width, self.height
            ));
        }
        if self.width > MAX_DIMENSION || self.height > MAX_DIMENSION {
            return fail(format!(
                "frame size {}x{} is too large",
                self.width, self.height
            ));
        }
        if self.fps == 0 || self.fps > MAX_FPS {
            return fail(format!("frame rate {} is outside 1..={MAX_FPS}", self.fps));
        }
        if self.bitrate_kbps == 0 || self.bitrate_kbps > MAX_BITRATE_KBPS {
            return fail(format!(
                "bitrate {} kbps is outside 1..={MAX_BITRATE_KBPS}",
                self.bitrate_kbps
            ));
        }
        if self.gop_frames == 0 {
            return fail("GOP length must be at least one frame".to_owned());
        }
        Ok(())
    }

    pub fn frame_duration(&self) -> i64 {
        HNS_PER_SECOND / i64::from(self.fps.max(1))
    }

    pub fn media_values(&self) -> MediaTypeValues {
        MediaTypeValues {
            frame_size: pack_pair(self.width, self.height),
            frame_rate: pack_pair(self.fps, 1),
            pixel_aspect: pack_pair(1, 1),
            avg_bitrate: self.bitrate_kbps.saturating_mul(BITS_PER_KILOBIT),
            nv12_bytes: nv12_frame_bytes(self.width, self.height),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaTypeValues {
    pub frame_size: u64,
    pub frame_rate: u64,
    pub pixel_aspect: u64,
    pub avg_bitrate: u32,
    pub nv12_bytes: usize,
}

pub fn pack_pair(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

#[cfg(test)]
pub fn unpack_pair(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, (packed & u64::from(u32::MAX)) as u32)
}

pub fn nv12_frame_bytes(width: u32, height: u32) -> usize {
    let luma = width as usize * height as usize;
    luma + luma / 2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hd60() -> EncoderSettings {
        EncoderSettings {
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 15_000,
            gop_frames: 120,
        }
    }

    #[test]
    fn frame_size_packs_width_high_height_low() {
        let values = hd60().media_values();
        assert_eq!(values.frame_size, (1920u64 << 32) | 1080);
        assert_eq!(unpack_pair(values.frame_size), (1920, 1080));
    }

    #[test]
    fn frame_rate_is_fps_over_one() {
        let values = hd60().media_values();
        assert_eq!(unpack_pair(values.frame_rate), (60, 1));
        assert_eq!(unpack_pair(values.pixel_aspect), (1, 1));
    }

    #[test]
    fn bitrate_is_bits_per_second() {
        assert_eq!(hd60().media_values().avg_bitrate, 15_000_000);
    }

    #[test]
    fn nv12_size_is_one_and_a_half_bytes_per_pixel() {
        assert_eq!(hd60().media_values().nv12_bytes, 1920 * 1080 * 3 / 2);
        assert_eq!(nv12_frame_bytes(2, 2), 6);
    }

    #[test]
    fn frame_duration_in_100ns_units() {
        assert_eq!(hd60().frame_duration(), 166_666);
        let thirty = EncoderSettings { fps: 30, ..hd60() };
        assert_eq!(thirty.frame_duration(), 333_333);
    }

    #[test]
    fn valid_settings_pass() {
        assert!(hd60().validate().is_ok());
    }

    #[test]
    fn invalid_settings_are_rejected() {
        let cases = [
            EncoderSettings { width: 0, ..hd60() },
            EncoderSettings {
                height: 1081,
                ..hd60()
            },
            EncoderSettings {
                width: 16_384,
                ..hd60()
            },
            EncoderSettings { fps: 0, ..hd60() },
            EncoderSettings {
                fps: 1000,
                ..hd60()
            },
            EncoderSettings {
                bitrate_kbps: 0,
                ..hd60()
            },
            EncoderSettings {
                gop_frames: 0,
                ..hd60()
            },
        ];
        for case in cases {
            assert!(
                matches!(case.validate(), Err(EncodeError::InvalidSettings(_))),
                "{case:?}"
            );
        }
    }
}
