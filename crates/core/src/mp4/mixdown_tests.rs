use std::fs;
use std::path::{Path, PathBuf};

use super::mixdown::{MIXED_TRACK_NAME, can_mix, mix_clip};
use super::plan::ClipPlan;
use super::read::{AAC_PRIMING_SAMPLES, read_clip};
use super::trim::{TrimRange, trim_clip};
use super::writer::write_clip;
use crate::audio::{AAC_FRAME_SAMPLES, AacDecoder, AacEncoder, AacFrame, PcmBlock};
use crate::buffer::chunk_writer::ChunkWriter;
use crate::buffer::index::{AudioFormat, TrackId, VideoFormat};

const RATE: usize = 48_000;
const START: i64 = 70_000_000;
const FRAME: u32 = 333_333;
const FPS: usize = 30;
const SECONDS: usize = 4;
const BURST: usize = 4_800;
const AMPLITUDE: f64 = 12_000.0;
const LOUD: i32 = 3_000;
const TOLERANCE: usize = 8;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hindsight-mix-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn burst_track(at: usize) -> (Vec<u8>, Vec<AacFrame>) {
    let samples = (0..SECONDS * RATE)
        .flat_map(|n| {
            let on = (at..at + BURST).contains(&n);
            let phase = n as f64 * std::f64::consts::TAU * 1_000.0 / RATE as f64;
            [if on { (phase.sin() * AMPLITUDE) as i16 } else { 0 }; 2]
        })
        .collect();
    let mut encoder = AacEncoder::new(160).unwrap();
    let mut frames = encoder.encode(&PcmBlock { pts: START, samples }).unwrap();
    frames.extend(encoder.flush().unwrap());
    (encoder.audio_specific_config().to_vec(), frames)
}

fn write_source(dir: &Path, bursts: &[usize]) -> PathBuf {
    let tracks: Vec<_> = bursts.iter().map(|&at| burst_track(at)).collect();
    let video = VideoFormat {
        width: 1280,
        height: 720,
        sps: vec![0x67, 0x64, 0x00, 0x28, 0xAC, 0xD9, 0x40, 0x78],
        pps: vec![0x68, 0xEE, 0x3C, 0x80],
    };
    let formats = tracks
        .iter()
        .map(|(asc, _)| AudioFormat {
            sample_rate: RATE as u32,
            channels: 2,
            audio_specific_config: asc.clone(),
            priming_samples: AAC_PRIMING_SAMPLES,
        })
        .collect();
    let chunks = dir.join("chunks");
    fs::create_dir_all(&chunks).unwrap();
    let mut writer = ChunkWriter::create(&chunks, 1, 0, video, formats).unwrap();
    for n in 0..SECONDS * FPS {
        let payload = [0, 0, 0, 3, if n % FPS == 0 { 0x65 } else { 0x41 }, n as u8, 7];
        let pts = START + n as i64 * i64::from(FRAME);
        writer.append(TrackId::Video, &payload, pts, FRAME, n % FPS == 0).unwrap();
    }
    for (index, (_, frames)) in tracks.iter().enumerate() {
        for frame in frames {
            writer
                .append(TrackId::Audio(index as u8), &frame.data, frame.pts, frame.duration as u32, false)
                .unwrap();
        }
    }
    let index = writer.seal().unwrap();
    let plan = ClipPlan::from_indexes(vec![index], &chunks).unwrap();
    let dest = dir.join("source.mp4");
    write_clip(&plan, &dest).unwrap();
    dest
}

fn presented_audio(path: &Path, track: usize) -> Vec<i32> {
    let clip = read_clip(path).unwrap();
    let bytes = fs::read(path).unwrap();
    let mut decoder = AacDecoder::new(&clip.audio[track].audio_specific_config).unwrap();
    let mut pcm = Vec::new();
    for sample in &clip.audio_samples[track] {
        let at = sample.offset as usize;
        pcm.extend(decoder.decode(&bytes[at..at + sample.size as usize], sample.pts, 0).unwrap());
    }
    pcm.extend(decoder.flush().unwrap());
    assert_eq!(pcm.len(), clip.audio_samples[track].len() * AAC_FRAME_SAMPLES as usize * 2);
    let lead = clip.audio_samples[track][0].pts - clip.video_samples[0].pts;
    let skipped = i64::from(AAC_PRIMING_SAMPLES) - (lead as f64 * RATE as f64 / 10_000_000.0).round() as i64;
    pcm.chunks_exact(2).skip(usize::try_from(skipped).unwrap()).map(|s| i32::from(s[0]).abs()).collect()
}

fn onset(audio: &[i32], from: usize) -> usize {
    from + audio[from..].iter().position(|&s| s > LOUD).expect("burst is audible")
}

fn assert_in_sync(mixed: &Path, source: &Path) {
    let mix = presented_audio(mixed, 0);
    for track in 0..2 {
        let expected = onset(&presented_audio(source, track), 0);
        let heard = onset(&mix, expected.saturating_sub(BURST));
        assert!(heard.abs_diff(expected) <= TOLERANCE, "track {track}: expected at {expected}, heard at {heard}");
    }
}

#[test]
fn both_tracks_are_heard_at_their_own_times() {
    let dir = temp_dir("both");
    let source = write_source(&dir, &[RATE, 5 * RATE / 2]);
    let before = fs::read(&source).unwrap();
    let dest = dir.join("mixed.mp4");
    mix_clip(&source, &dest).unwrap();

    assert_in_sync(&dest, &source);
    let audio = presented_audio(&dest, 0);
    assert!(audio[2 * RATE - BURST..2 * RATE].iter().all(|&s| s < 200));
    assert_eq!(read_clip(&dest).unwrap().audio_names, [MIXED_TRACK_NAME]);
    assert_eq!(fs::read(&source).unwrap(), before);
    let names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 3, "only the source, its chunks and the mix are left: {names:?}");
}

#[test]
fn the_video_is_copied_byte_for_byte() {
    let dir = temp_dir("video");
    let source = write_source(&dir, &[RATE, 2 * RATE]);
    let dest = dir.join("mixed.mp4");
    mix_clip(&source, &dest).unwrap();
    let payloads = |path: &Path| -> Vec<(Vec<u8>, i64, bool)> {
        let bytes = fs::read(path).unwrap();
        let clip = read_clip(path).unwrap();
        clip.video_samples
            .iter()
            .map(|s| (bytes[s.offset as usize..][..s.size as usize].to_vec(), s.pts, s.keyframe))
            .collect()
    };
    assert_eq!(payloads(&dest), payloads(&source));
}

#[test]
fn a_trimmed_clip_stays_in_sync() {
    let dir = temp_dir("trimmed");
    let source = write_source(&dir, &[3 * RATE / 2, 5 * RATE / 2]);
    let trimmed = dir.join("trimmed.mp4");
    let range = TrimRange { start_100ns: 10_000_000, end_100ns: 35_000_000 };
    trim_clip(&source, &trimmed, range).unwrap();
    let dest = dir.join("mixed.mp4");
    mix_clip(&trimmed, &dest).unwrap();
    assert_in_sync(&dest, &trimmed);
}

#[test]
fn a_single_track_clip_is_refused_and_leaves_nothing_behind() {
    let dir = temp_dir("single");
    let source = write_source(&dir, &[RATE]);
    let dest = dir.join("mixed.mp4");
    assert!(mix_clip(&source, &dest).is_err());
    assert!(!dest.exists());
}

#[test]
fn a_clip_claiming_an_absurd_length_is_not_mixed() {
    let dir = temp_dir("absurd");
    let mut clip = read_clip(&write_source(&dir, &[RATE, 2 * RATE])).unwrap();
    assert!(can_mix(&clip));
    let real = clip.video_samples.last().unwrap().pts;
    for pts in [real + 13 * 60 * 60 * 10_000_000, i64::MAX] {
        clip.video_samples.last_mut().unwrap().pts = pts;
        assert!(!can_mix(&clip));
    }
    clip.video_samples.first_mut().unwrap().pts = i64::MIN;
    assert!(!can_mix(&clip));
    fs::remove_dir_all(&dir).unwrap();
}
