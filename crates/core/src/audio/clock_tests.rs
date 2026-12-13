use super::*;

const PACKET_FRAMES: usize = 480;
const PACKET_TICKS: i64 = 100_000;
const T0: i64 = 123_456_789;

#[derive(Default)]
struct Totals {
    report: ClockReport,
    blocks: Vec<PcmBlock>,
}

impl Totals {
    fn add(&mut self, (block, report): (Option<PcmBlock>, ClockReport)) {
        self.report.inserted_frames += report.inserted_frames;
        self.report.trimmed_frames += report.trimmed_frames;
        self.report.duplicated_frames += report.duplicated_frames;
        self.report.dropped_frames += report.dropped_frames;
        self.report.reanchors += report.reanchors;
        self.blocks.extend(block);
    }

    fn assert_contiguous(&self) {
        for pair in self.blocks.windows(2) {
            let frames = (pair[0].samples.len() / 2) as u64;
            let expected = pair[0].pts + frames_to_ticks(frames);
            assert!(
                (pair[1].pts - expected).abs() <= 1,
                "gap between {} and {}",
                expected,
                pair[1].pts
            );
        }
    }
}

fn samples(frames: usize, value: i16) -> Vec<i16> {
    vec![value; frames * 2]
}

fn packet(pts: i64, samples: &[i16]) -> ClockPacket<'_> {
    ClockPacket {
        pts,
        samples,
        discontinuity: false,
        timestamp_error: false,
    }
}

fn steady(clock: &mut SampleClock, totals: &mut Totals, start: i64, count: usize) {
    let data = samples(PACKET_FRAMES, 7);
    for k in 0..count {
        totals.add(clock.push(packet(start + k as i64 * PACKET_TICKS, &data)));
    }
}

fn simulate_ppm(ppm: f64, seconds: usize, jitter_ticks: i64) -> (SampleClock, Totals, i64) {
    let mut clock = SampleClock::new(ClockConfig::default());
    let mut totals = Totals::default();
    let data = samples(PACKET_FRAMES, 1);
    let ticks_per_packet = PACKET_TICKS as f64 / (1.0 + ppm * 1e-6);
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut last_pts = 0;
    for k in 0..seconds * 100 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let jitter = if jitter_ticks == 0 {
            0
        } else {
            (seed % (2 * jitter_ticks as u64 + 1)) as i64 - jitter_ticks
        };
        last_pts = T0 + (k as f64 * ticks_per_packet) as i64 + jitter;
        totals.add(clock.push(packet(last_pts, &data)));
    }
    (clock, totals, last_pts)
}

#[test]
fn first_packet_anchors_timeline() {
    let mut clock = SampleClock::new(ClockConfig::default());
    let data = samples(PACKET_FRAMES, 3);
    let (block, report) = clock.push(packet(T0, &data));
    let block = block.expect("block");
    assert_eq!(block.pts, T0);
    assert_eq!(block.samples, data);
    assert_eq!(report, ClockReport::default());
    assert_eq!(clock.next_pts(), Some(T0 + PACKET_TICKS));
}

#[test]
fn steady_stream_is_untouched() {
    let mut clock = SampleClock::new(ClockConfig::default());
    let mut totals = Totals::default();
    steady(&mut clock, &mut totals, T0, 1_000);
    assert_eq!(totals.report, ClockReport::default());
    assert_eq!(totals.blocks.len(), 1_000);
    totals.assert_contiguous();
}

#[test]
fn late_packet_is_zero_filled() {
    let mut clock = SampleClock::new(ClockConfig::default());
    let mut totals = Totals::default();
    steady(&mut clock, &mut totals, T0, 10);
    steady(&mut clock, &mut totals, T0 + 15 * PACKET_TICKS, 1);
    assert_eq!(totals.report.inserted_frames, 2_400);
    let last = totals.blocks.last().expect("block");
    assert_eq!(last.pts, T0 + 10 * PACKET_TICKS);
    assert!(last.samples[..2_400 * 2].iter().all(|s| *s == 0));
    assert!(last.samples[2_400 * 2..].iter().all(|s| *s == 7));
    totals.assert_contiguous();
}

#[test]
fn small_lateness_is_not_filled() {
    let mut clock = SampleClock::new(ClockConfig::default());
    let mut totals = Totals::default();
    steady(&mut clock, &mut totals, T0, 10);
    steady(&mut clock, &mut totals, T0 + 10 * PACKET_TICKS + 10_000, 1);
    assert_eq!(totals.report.inserted_frames, 0);
}

#[test]
fn discontinuity_flag_fills_small_gap() {
    let mut clock = SampleClock::new(ClockConfig::default());
    let mut totals = Totals::default();
    steady(&mut clock, &mut totals, T0, 10);
    let data = samples(PACKET_FRAMES, 7);
    let mut late = packet(T0 + 10 * PACKET_TICKS + 10_000, &data);
    late.discontinuity = true;
    totals.add(clock.push(late));
    assert_eq!(totals.report.inserted_frames, 48);
    totals.assert_contiguous();
}

#[test]
fn early_packets_are_trimmed_until_caught_up() {
    let mut clock = SampleClock::new(ClockConfig::default());
    let mut totals = Totals::default();
    steady(&mut clock, &mut totals, T0, 10);
    steady(
        &mut clock,
        &mut totals,
        T0 + 10 * PACKET_TICKS - 450_000,
        10,
    );
    assert_eq!(totals.report.reanchors, 1);
    assert_eq!(totals.report.trimmed_frames, 2_160);
    assert_eq!(totals.report.inserted_frames, 0);
    totals.assert_contiguous();
    let next = clock.next_pts().expect("anchored");
    assert_eq!(next, T0 + 20 * PACKET_TICKS - 450_000);
}

#[test]
fn timestamp_error_extrapolates() {
    let mut clock = SampleClock::new(ClockConfig::default());
    let mut totals = Totals::default();
    steady(&mut clock, &mut totals, T0, 5);
    let data = samples(PACKET_FRAMES, 7);
    let mut bad = packet(0, &data);
    bad.timestamp_error = true;
    totals.add(clock.push(bad));
    assert_eq!(totals.report, ClockReport::default());
    assert_eq!(
        totals.blocks.last().map(|b| b.pts),
        Some(T0 + 5 * PACKET_TICKS)
    );
}

#[test]
fn huge_gap_restarts_timeline() {
    let mut clock = SampleClock::new(ClockConfig::default());
    let mut totals = Totals::default();
    steady(&mut clock, &mut totals, T0, 5);
    let resume = T0 + 60 * TICKS_PER_SECOND;
    steady(&mut clock, &mut totals, resume, 1);
    assert_eq!(totals.report.reanchors, 1);
    assert_eq!(totals.report.inserted_frames, 0);
    assert_eq!(totals.blocks.last().map(|b| b.pts), Some(resume));
}

#[test]
fn fast_device_drops_samples() {
    let (clock, totals, last_pts) = simulate_ppm(300.0, 60, 0);
    let expected = 300e-6 * 48_000.0 * 60.0;
    let dropped = totals.report.dropped_frames as f64;
    assert!(
        (dropped - expected).abs() < expected * 0.1,
        "dropped {dropped}, expected about {expected}"
    );
    assert_eq!(totals.report.duplicated_frames, 0);
    assert_eq!(
        totals.report.inserted_frames + totals.report.trimmed_frames,
        0
    );
    let residual = last_pts + PACKET_TICKS - clock.next_pts().expect("anchored");
    assert!(residual.abs() < 10_000, "residual {residual}");
    totals.assert_contiguous();
}

#[test]
fn slow_device_duplicates_samples() {
    let (clock, totals, last_pts) = simulate_ppm(-300.0, 60, 0);
    let expected = 300e-6 * 48_000.0 * 60.0;
    let duplicated = totals.report.duplicated_frames as f64;
    assert!(
        (duplicated - expected).abs() < expected * 0.1,
        "duplicated {duplicated}"
    );
    assert_eq!(totals.report.dropped_frames, 0);
    assert_eq!(
        totals.report.inserted_frames + totals.report.trimmed_frames,
        0
    );
    let residual = last_pts + PACKET_TICKS - clock.next_pts().expect("anchored");
    assert!(residual.abs() < 10_000, "residual {residual}");
}

#[test]
fn jitter_does_not_trigger_corrections() {
    let (clock, totals, _) = simulate_ppm(0.0, 20, 6_000);
    assert_eq!(totals.report.inserted_frames, 0);
    assert_eq!(totals.report.trimmed_frames, 0);
    assert!(totals.report.dropped_frames + totals.report.duplicated_frames < 5);
    assert!(clock.smoothed_drift_ticks().abs() < 5_000.0);
}

#[test]
fn slips_are_spread_out() {
    let (_, totals, _) = simulate_ppm(300.0, 10, 0);
    let mut since = 0usize;
    let mut gaps = Vec::new();
    for block in &totals.blocks {
        let frames = block.samples.len() / 2;
        since += frames;
        if frames < PACKET_FRAMES {
            gaps.push(since);
            since = 0;
        }
    }
    assert!(gaps.len() > 10);
    assert!(
        gaps[1..].iter().all(|g| *g >= 2_400 - PACKET_FRAMES),
        "gaps {gaps:?}"
    );
}

#[test]
fn tick_conversions_round_trip() {
    assert_eq!(frames_to_ticks(48_000), TICKS_PER_SECOND);
    assert_eq!(frames_to_ticks(1_024), 213_333);
    assert_eq!(ticks_to_frames(TICKS_PER_SECOND), 48_000);
    assert_eq!(ticks_to_frames(500_000), 2_400);
    assert_eq!(ticks_to_frames(-5), 0);
}
