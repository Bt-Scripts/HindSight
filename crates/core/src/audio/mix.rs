const SPEAKER_FRONT_LEFT: u32 = 0x1;
const SPEAKER_FRONT_RIGHT: u32 = 0x2;
const SPEAKER_FRONT_CENTER: u32 = 0x4;
const SPEAKER_LOW_FREQUENCY: u32 = 0x8;
const SPEAKER_BACK_LEFT: u32 = 0x10;
const SPEAKER_BACK_RIGHT: u32 = 0x20;
const SPEAKER_FRONT_LEFT_OF_CENTER: u32 = 0x40;
const SPEAKER_FRONT_RIGHT_OF_CENTER: u32 = 0x80;
const SPEAKER_BACK_CENTER: u32 = 0x100;
const SPEAKER_SIDE_LEFT: u32 = 0x200;
const SPEAKER_SIDE_RIGHT: u32 = 0x400;
const SPEAKER_TOP_CENTER: u32 = 0x800;
const SPEAKER_TOP_FRONT_LEFT: u32 = 0x1000;
const SPEAKER_TOP_FRONT_CENTER: u32 = 0x2000;
const SPEAKER_TOP_FRONT_RIGHT: u32 = 0x4000;
const SPEAKER_TOP_BACK_LEFT: u32 = 0x8000;
const SPEAKER_TOP_BACK_CENTER: u32 = 0x10000;
const SPEAKER_TOP_BACK_RIGHT: u32 = 0x20000;

const MINUS_3DB: f32 = std::f32::consts::FRAC_1_SQRT_2;
const MINUS_6DB: f32 = 0.5;

pub const MASK_STEREO: u32 = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
pub const MASK_5_1: u32 = MASK_STEREO
    | SPEAKER_FRONT_CENTER
    | SPEAKER_LOW_FREQUENCY
    | SPEAKER_BACK_LEFT
    | SPEAKER_BACK_RIGHT;
pub const MASK_7_1: u32 = MASK_STEREO
    | SPEAKER_FRONT_CENTER
    | SPEAKER_LOW_FREQUENCY
    | SPEAKER_BACK_LEFT
    | SPEAKER_BACK_RIGHT
    | SPEAKER_SIDE_LEFT
    | SPEAKER_SIDE_RIGHT;

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelMixer {
    gains: Vec<[f32; 2]>,
}

impl ChannelMixer {
    pub fn new(channels: usize, mask: u32) -> Self {
        if channels == 1 {
            return Self {
                gains: vec![[1.0, 1.0]],
            };
        }
        let mask = if mask.count_ones() as usize == channels {
            mask
        } else {
            default_mask(channels)
        };
        let mut gains: Vec<[f32; 2]> = speaker_bits(mask).map(speaker_gain).collect();
        gains.resize(channels, [0.0, 0.0]);
        Self { gains }
    }

    pub fn channels(&self) -> usize {
        self.gains.len()
    }

    pub fn is_passthrough(&self) -> bool {
        self.gains == [[1.0, 0.0], [0.0, 1.0]]
    }

    pub fn mix(&self, input: &[f32], out: &mut Vec<f32>) {
        out.clear();
        if self.is_passthrough() {
            out.extend_from_slice(input);
            return;
        }
        out.reserve(input.len() / self.gains.len() * 2);
        for frame in input.chunks_exact(self.gains.len()) {
            let (left, right) = frame
                .iter()
                .zip(&self.gains)
                .fold((0.0f32, 0.0f32), |(l, r), (s, g)| {
                    (l + s * g[0], r + s * g[1])
                });
            out.push(left);
            out.push(right);
        }
    }
}

fn default_mask(channels: usize) -> u32 {
    match channels {
        2 => MASK_STEREO,
        3 => MASK_STEREO | SPEAKER_FRONT_CENTER,
        4 => MASK_STEREO | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT,
        5 => MASK_STEREO | SPEAKER_FRONT_CENTER | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT,
        6 => MASK_5_1,
        8 => MASK_7_1,
        _ => MASK_STEREO,
    }
}

fn speaker_bits(mask: u32) -> impl Iterator<Item = u32> {
    (0..32)
        .map(|bit| 1u32 << bit)
        .filter(move |bit| mask & bit != 0)
}

fn speaker_gain(speaker: u32) -> [f32; 2] {
    match speaker {
        SPEAKER_FRONT_LEFT | SPEAKER_FRONT_LEFT_OF_CENTER => [1.0, 0.0],
        SPEAKER_FRONT_RIGHT | SPEAKER_FRONT_RIGHT_OF_CENTER => [0.0, 1.0],
        SPEAKER_FRONT_CENTER | SPEAKER_TOP_FRONT_CENTER => [MINUS_3DB, MINUS_3DB],
        SPEAKER_BACK_LEFT | SPEAKER_SIDE_LEFT | SPEAKER_TOP_FRONT_LEFT | SPEAKER_TOP_BACK_LEFT => {
            [MINUS_3DB, 0.0]
        }
        SPEAKER_BACK_RIGHT
        | SPEAKER_SIDE_RIGHT
        | SPEAKER_TOP_FRONT_RIGHT
        | SPEAKER_TOP_BACK_RIGHT => [0.0, MINUS_3DB],
        SPEAKER_BACK_CENTER | SPEAKER_TOP_CENTER | SPEAKER_TOP_BACK_CENTER => {
            [MINUS_6DB, MINUS_6DB]
        }
        _ => [0.0, 0.0],
    }
}

pub fn f32_to_i16(sample: f32) -> i16 {
    if sample.is_nan() {
        return 0;
    }
    (sample * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
}

pub fn f32_to_i16_into(input: &[f32], out: &mut Vec<i16>) {
    out.clear();
    out.extend(input.iter().copied().map(f32_to_i16));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mix(channels: usize, mask: u32, frame: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        ChannelMixer::new(channels, mask).mix(frame, &mut out);
        out
    }

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn mono_is_duplicated() {
        assert_eq!(mix(1, 0, &[0.25, -0.5]), vec![0.25, 0.25, -0.5, -0.5]);
    }

    #[test]
    fn stereo_passes_through() {
        let mixer = ChannelMixer::new(2, MASK_STEREO);
        assert!(mixer.is_passthrough());
        assert_eq!(mix(2, 0, &[0.1, 0.2, 0.3, 0.4]), vec![0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn five_one_folds_down() {
        let frame = [0.1, 0.2, 0.4, 0.9, 0.3, 0.5];
        let left = 0.1 + 0.4 * MINUS_3DB + 0.3 * MINUS_3DB;
        let right = 0.2 + 0.4 * MINUS_3DB + 0.5 * MINUS_3DB;
        assert!(close(&mix(6, MASK_5_1, &frame), &[left, right]));
        assert!(close(&mix(6, 0, &frame), &[left, right]));
    }

    #[test]
    fn seven_one_folds_down() {
        let frame = [0.1, 0.2, 0.4, 0.9, 0.3, 0.5, 0.2, 0.1];
        let left = 0.1 + (0.4 + 0.3 + 0.2) * MINUS_3DB;
        let right = 0.2 + (0.4 + 0.5 + 0.1) * MINUS_3DB;
        assert!(close(&mix(8, MASK_7_1, &frame), &[left, right]));
    }

    #[test]
    fn lfe_is_dropped() {
        let frame = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        assert!(close(&mix(6, MASK_5_1, &frame), &[0.0, 0.0]));
    }

    #[test]
    fn mismatched_mask_falls_back_to_default_layout() {
        let mixer = ChannelMixer::new(6, MASK_STEREO);
        assert_eq!(mixer, ChannelMixer::new(6, MASK_5_1));
        assert_eq!(mixer.channels(), 6);
    }

    #[test]
    fn converts_f32_to_i16_with_clamping() {
        assert_eq!(f32_to_i16(0.0), 0);
        assert_eq!(f32_to_i16(0.5), 16_384);
        assert_eq!(f32_to_i16(-1.0), -32_768);
        assert_eq!(f32_to_i16(1.0), 32_767);
        assert_eq!(f32_to_i16(3.5), 32_767);
        assert_eq!(f32_to_i16(-7.0), -32_768);
        assert_eq!(f32_to_i16(f32::NAN), 0);
        let mut out = Vec::new();
        f32_to_i16_into(&[0.25, -0.25], &mut out);
        assert_eq!(out, vec![8_192, -8_192]);
    }
}
