const PHASES: usize = 256;
const BASE_HALF_TAPS: usize = 16;
const PASSBAND: f64 = 0.92;
const CHANNELS: usize = 2;

pub struct Resampler {
    in_rate: u64,
    out_rate: u64,
    half: usize,
    taps: usize,
    table: Vec<f32>,
    buf: Vec<f32>,
    base: i64,
    produced: u64,
}

impl Resampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        let ratio = (f64::from(out_rate) / f64::from(in_rate)).min(1.0);
        let half = (BASE_HALF_TAPS as f64 / ratio).ceil() as usize;
        let taps = half * 2;
        let table = build_table(half, ratio * PASSBAND);
        Self {
            in_rate: u64::from(in_rate),
            out_rate: u64::from(out_rate),
            half,
            taps,
            table,
            buf: vec![0.0; half * CHANNELS],
            base: -(half as i64),
            produced: 0,
        }
    }

    pub fn latency_frames(&self) -> usize {
        self.half
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> f64 {
        let packet_start = self.end_index();
        self.buf.extend_from_slice(input);
        out.clear();
        let mut first_offset = None;
        loop {
            let (index, frac) = self.position(self.produced);
            first_offset.get_or_insert(index as f64 + frac - packet_start as f64);
            if index + self.half as i64 >= self.end_index() {
                break;
            }
            self.render(index, frac, out);
            self.produced += 1;
        }
        self.discard_consumed();
        first_offset.unwrap_or(0.0)
    }

    fn end_index(&self) -> i64 {
        self.base + (self.buf.len() / CHANNELS) as i64
    }

    fn position(&self, k: u64) -> (i64, f64) {
        let numerator = u128::from(k) * u128::from(self.in_rate);
        let out_rate = u128::from(self.out_rate);
        let index = (numerator / out_rate) as i64;
        let frac = (numerator % out_rate) as f64 / out_rate as f64;
        (index, frac)
    }

    fn render(&self, index: i64, frac: f64, out: &mut Vec<f32>) {
        let phase = frac * PHASES as f64;
        let p = (phase as usize).min(PHASES - 1);
        let w = (phase - p as f64) as f32;
        let row_a = &self.table[p * self.taps..(p + 1) * self.taps];
        let row_b = &self.table[(p + 1) * self.taps..(p + 2) * self.taps];
        let start = (index - self.half as i64 + 1 - self.base) as usize;
        let frames = &self.buf[start * CHANNELS..(start + self.taps) * CHANNELS];
        let mut acc = [0.0f32; CHANNELS];
        for ((frame, a), b) in frames
            .as_chunks::<CHANNELS>()
            .0
            .iter()
            .zip(row_a)
            .zip(row_b)
        {
            let coefficient = a + (b - a) * w;
            acc[0] += frame[0] * coefficient;
            acc[1] += frame[1] * coefficient;
        }
        out.extend_from_slice(&acc);
    }

    fn discard_consumed(&mut self) {
        let (index, _) = self.position(self.produced);
        let keep_from = index - self.half as i64 + 1;
        let drop = (keep_from - self.base).clamp(0, (self.buf.len() / CHANNELS) as i64);
        if drop > 0 {
            self.buf.drain(..drop as usize * CHANNELS);
            self.base += drop;
        }
    }
}

fn build_table(half: usize, cutoff: f64) -> Vec<f32> {
    let taps = half * 2;
    let mut table = Vec::with_capacity((PHASES + 1) * taps);
    for p in 0..=PHASES {
        let frac = p as f64 / PHASES as f64;
        let row: Vec<f64> = (0..taps)
            .map(|j| {
                let x = j as f64 + 1.0 - half as f64 - frac;
                cutoff * sinc(cutoff * x) * blackman(x / half as f64)
            })
            .collect();
        let sum: f64 = row.iter().sum();
        table.extend(row.iter().map(|c| (c / sum) as f32));
    }
    table
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        return 1.0;
    }
    let px = std::f64::consts::PI * x;
    px.sin() / px
}

fn blackman(x: f64) -> f64 {
    if x.abs() >= 1.0 {
        return 0.0;
    }
    let px = std::f64::consts::PI * x;
    0.42 + 0.5 * px.cos() + 0.08 * (2.0 * px).cos()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, freq: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let v = (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate)).sin()
                    as f32
                    * 0.8;
                [v, v]
            })
            .collect()
    }

    fn run(in_rate: u32, input: &[f32], chunk_frames: usize) -> (Vec<f32>, Vec<f64>) {
        let mut resampler = Resampler::new(in_rate, 48_000);
        let mut out = Vec::new();
        let mut offsets = Vec::new();
        let mut block = Vec::new();
        for chunk in input.chunks(chunk_frames * 2) {
            offsets.push(resampler.process(chunk, &mut block));
            out.extend_from_slice(&block);
        }
        (out, offsets)
    }

    fn rising_crossing_frequency(left: &[f32], rate: f64) -> f64 {
        let crossings: Vec<f64> = left
            .windows(2)
            .enumerate()
            .filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0)
            .map(|(i, w)| i as f64 + f64::from(w[0] / (w[0] - w[1])))
            .collect();
        let span = crossings[crossings.len() - 1] - crossings[0];
        (crossings.len() - 1) as f64 * rate / span
    }

    #[test]
    fn upsampled_sine_keeps_frequency_and_length() {
        let input = sine(44_100, 1_000.0, 44_100);
        let (out, _) = run(44_100, &input, 441);
        let frames = out.len() / 2;
        let latency = (16.0 * 48_000.0 / 44_100.0f64).ceil() as usize + 1;
        assert!(
            frames <= 48_000 && frames + latency >= 48_000,
            "frames {frames}"
        );
        let left: Vec<f32> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|f| f[0])
            .skip(200)
            .collect();
        let freq = rising_crossing_frequency(&left, 48_000.0);
        assert!((freq - 1_000.0).abs() < 0.5, "freq {freq}");
        let peak = left.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.8).abs() < 0.01, "peak {peak}");
    }

    #[test]
    fn downsampled_sine_keeps_frequency() {
        let input = sine(96_000, 3_000.0, 96_000);
        let (out, _) = run(96_000, &input, 960);
        let frames = out.len() / 2;
        assert!(frames <= 48_000 && frames + 40 >= 48_000, "frames {frames}");
        let left: Vec<f32> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|f| f[0])
            .skip(200)
            .collect();
        let freq = rising_crossing_frequency(&left, 48_000.0);
        assert!((freq - 3_000.0).abs() < 1.0, "freq {freq}");
    }

    #[test]
    fn offsets_report_filter_latency() {
        let input = sine(44_100, 500.0, 4_410);
        let (_, offsets) = run(44_100, &input, 441);
        assert_eq!(offsets[0], 0.0);
        let latency = Resampler::new(44_100, 48_000).latency_frames() as f64;
        for offset in &offsets[2..] {
            assert!(
                *offset < 0.0 && *offset >= -(latency + 1.0),
                "offset {offset}"
            );
        }
    }

    #[test]
    fn dc_gain_is_unity() {
        let input = vec![0.5f32; 2 * 4_410];
        let (out, _) = run(44_100, &input, 441);
        for v in out.iter().skip(200) {
            assert!((v - 0.5).abs() < 1e-3, "value {v}");
        }
    }
}
