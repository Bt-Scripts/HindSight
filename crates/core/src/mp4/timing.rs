use super::error::Mp4Error;

pub const HUNDRED_NS_PER_SECOND: u32 = 10_000_000;
pub const MOVIE_TIMESCALE: u32 = 1000;

pub fn rescale(value: i64, from_scale: u32, to_scale: u32) -> i64 {
    let numerator = i128::from(value) * i128::from(to_scale);
    let denominator = i128::from(from_scale);
    let rounded = (2 * numerator + denominator).div_euclid(2 * denominator);
    i64::try_from(rounded).unwrap_or(if rounded < 0 { i64::MIN } else { i64::MAX })
}

pub fn to_ticks(hundred_ns: i64, timescale: u32) -> i64 {
    rescale(hundred_ns, HUNDRED_NS_PER_SECOND, timescale)
}

pub fn ticks_to_movie(ticks: i64, timescale: u32) -> i64 {
    rescale(ticks, timescale, MOVIE_TIMESCALE)
}

pub fn sample_deltas(samples: &[(i64, u32)], timescale: u32) -> Result<Vec<u32>, Mp4Error> {
    let Some(&(base, _)) = samples.first() else {
        return Ok(Vec::new());
    };
    let mut ticks = Vec::with_capacity(samples.len() + 1);
    let mut previous = 0;
    for &(pts, _) in samples {
        let tick = to_ticks(pts.saturating_sub(base), timescale).max(previous);
        ticks.push(tick);
        previous = tick;
    }
    let &(last_pts, last_duration) = samples.last().unwrap_or(&(base, 0));
    let end = last_pts
        .saturating_sub(base)
        .saturating_add(i64::from(last_duration));
    ticks.push(to_ticks(end, timescale).max(previous));
    ticks
        .windows(2)
        .map(|pair| {
            u32::try_from(pair[1] - pair[0]).map_err(|_| Mp4Error::OutOfRange("sample duration"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rescale_rounds_half_up_including_negatives() {
        assert_eq!(rescale(5, 10, 1), 1);
        assert_eq!(rescale(4, 10, 1), 0);
        assert_eq!(rescale(-4, 10, 1), 0);
        assert_eq!(rescale(-5, 10, 1), 0);
        assert_eq!(rescale(-6, 10, 1), -1);
        assert_eq!(rescale(10_000_000, 10_000_000, 90_000), 90_000);
    }

    #[test]
    fn rescale_saturates_instead_of_overflowing() {
        assert_eq!(rescale(i64::MAX, 1, u32::MAX), i64::MAX);
        assert_eq!(rescale(i64::MIN, 1, u32::MAX), i64::MIN);
    }

    #[test]
    fn empty_input_has_no_deltas() {
        assert_eq!(sample_deltas(&[], 90_000).unwrap(), Vec::<u32>::new());
    }

    #[test]
    fn single_sample_uses_its_own_duration() {
        assert_eq!(
            sample_deltas(&[(500, 166_667)], 90_000).unwrap(),
            vec![1500]
        );
    }

    #[test]
    fn exact_audio_frames_give_constant_deltas_without_drift() {
        let samples: Vec<(i64, u32)> = (0..100_000_i64)
            .map(|i| ((i * 1024 * 10_000_000 + 24_000) / 48_000, 213_333))
            .collect();
        let deltas = sample_deltas(&samples, 48_000).unwrap();
        assert_eq!(deltas.len(), samples.len());
        assert!(deltas.iter().all(|&d| d == 1024));
    }

    #[test]
    fn video_durations_sum_to_the_rounded_span() {
        let samples: Vec<(i64, u32)> = (0..10_000_i64)
            .map(|i| (1_000 + i * 166_667, 166_667))
            .collect();
        let deltas = sample_deltas(&samples, 90_000).unwrap();
        let total: i64 = deltas.iter().map(|&d| i64::from(d)).sum();
        assert_eq!(total, to_ticks(10_000 * 166_667, 90_000));
        assert!(deltas.iter().all(|&d| (1499..=1501).contains(&d)));
    }

    #[test]
    fn decreasing_timestamps_are_clamped_to_zero_duration() {
        let samples = [(0, 100_000), (1_000_000, 100_000), (500_000, 100_000)];
        let deltas = sample_deltas(&samples, 1000).unwrap();
        assert_eq!(deltas, vec![100, 0, 0]);
    }

    #[test]
    fn ticks_to_movie_converts_between_scales() {
        assert_eq!(ticks_to_movie(90_000, 90_000), 1000);
        assert_eq!(ticks_to_movie(48_000, 48_000), 1000);
        assert_eq!(ticks_to_movie(1024, 48_000), 21);
    }
}
