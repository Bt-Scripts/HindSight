use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::error::Mp4Error;
use super::plan::{ClipPlan, PlannedChunk};
use super::read::{AAC_PRIMING_SAMPLES, SourceClip, read_clip};
use super::trim::{contiguous_runs, unix_secs};
use super::writer::{ClipStats, write_clip};
use crate::audio::{
    AAC_FRAME_SAMPLES, AacDecoder, AacEncoder, AacFrame, CHANNELS, PcmBlock, SAMPLE_RATE, TICKS_PER_SECOND,
    f32_to_i16_into, frames_to_ticks,
};
use crate::buffer::index::{AudioFormat, SampleEntry, TrackId};

pub const MIXED_TRACK_NAME: &str = "Audio";
const MIX_BITRATE_KBPS: u32 = 192;
const AUDIO_SUFFIX: &str = ".audio";
const FRAME_SAMPLES: i64 = AAC_FRAME_SAMPLES as i64;
const WINDOW_FRAMES: i64 = FRAME_SAMPLES * 32;
const PTS_JITTER_FRAMES: i64 = 2;
const MAX_FRAME_BYTES: u32 = 64 * 1024;
const MAX_MIX_TICKS: i64 = 12 * 60 * 60 * TICKS_PER_SECOND;
const LIMIT_KNEE: f32 = 0.8;
const I16_SCALE: f32 = 32_768.0;

pub fn can_mix(clip: &SourceClip) -> bool {
    clip.audio.len() > 1
        && clip.audio.iter().all(|a| a.sample_rate == SAMPLE_RATE && usize::from(a.channels) == CHANNELS)
        && has_sane_length(clip)
}

fn has_sane_length(clip: &SourceClip) -> bool {
    clip_bounds(clip)
        .ok()
        .and_then(|(start, end)| end.checked_sub(start))
        .is_some_and(|length| (0..=MAX_MIX_TICKS).contains(&length))
}

pub fn mix_clip(source: &Path, dest: &Path) -> Result<ClipStats, Mp4Error> {
    let clip = read_clip(source)?;
    if !can_mix(&clip) {
        return Err(Mp4Error::Unsupported("mixing these audio tracks"));
    }
    let metadata = fs::metadata(source).map_err(Mp4Error::io(source))?;
    let created = metadata.created().or_else(|_| metadata.modified()).ok();
    let audio_path = audio_path(dest);
    let result = mix_audio(&clip, source, &audio_path).and_then(|mixed| {
        let plan = mixed_plan(&clip, source, &audio_path, mixed)?.with_created_unix_secs(unix_secs(created));
        write_clip(&plan, dest)
    });
    let _ = fs::remove_file(&audio_path);
    result
}

fn audio_path(dest: &Path) -> PathBuf {
    let mut name: OsString = dest.as_os_str().to_owned();
    name.push(AUDIO_SUFFIX);
    PathBuf::from(name)
}

struct MixedAudio {
    format: AudioFormat,
    samples: Vec<SampleEntry>,
}

fn clip_bounds(clip: &SourceClip) -> Result<(i64, i64), Mp4Error> {
    match (clip.video_samples.first(), clip.video_samples.last()) {
        (Some(first), Some(last)) => Ok((first.pts, last.end_pts())),
        _ => Err(Mp4Error::EmptySelection),
    }
}

fn mix_audio(clip: &SourceClip, source: &Path, audio_path: &Path) -> Result<MixedAudio, Mp4Error> {
    let (start, end) = clip_bounds(clip)?;
    let total = to_frames(end - start);
    let lead_in = i64::from(AAC_PRIMING_SAMPLES);
    let mut feeds = clip
        .audio
        .iter()
        .zip(&clip.audio_samples)
        .map(|(format, samples)| TrackFeed::open(source, format, samples, start))
        .collect::<Result<Vec<_>, _>>()?;
    let mut encoder = AacEncoder::new(MIX_BITRATE_KBPS)?;
    let mut sink = FrameSink::create(audio_path, start)?;
    let mut at = -lead_in;
    while at < total {
        let frames = WINDOW_FRAMES.min(total - at);
        let mut mix = vec![0f32; frames as usize * CHANNELS];
        for feed in &mut feeds {
            feed.add_to(at, &mut mix)?;
        }
        mix.iter_mut().for_each(|s| *s = soft_limit(*s));
        let mut samples = Vec::with_capacity(mix.len());
        f32_to_i16_into(&mix, &mut samples);
        sink.write(encoder.encode(&PcmBlock { pts: frames_to_ticks((at + lead_in) as u64), samples })?)?;
        at += frames;
    }
    sink.write(encoder.flush()?)?;
    Ok(MixedAudio {
        format: AudioFormat {
            sample_rate: SAMPLE_RATE,
            channels: CHANNELS as u16,
            audio_specific_config: encoder.audio_specific_config().to_vec(),
            priming_samples: AAC_PRIMING_SAMPLES,
        },
        samples: sink.finish()?,
    })
}

fn mixed_plan(clip: &SourceClip, source: &Path, audio_path: &Path, mixed: MixedAudio) -> Result<ClipPlan, Mp4Error> {
    let (clip_start, clip_end) = clip_bounds(clip)?;
    Ok(ClipPlan {
        dir: source.parent().unwrap_or(Path::new("")).to_path_buf(),
        video: clip.video.clone(),
        audio: vec![mixed.format],
        chunks: interleave(contiguous_runs(&clip.video_samples, &[]), &mixed.samples),
        clip_start,
        clip_end,
        segments: 1,
        created_unix_secs: 0,
        audio_names: vec![MIXED_TRACK_NAME.to_string()],
        source_file: Some(source.to_path_buf()),
        audio_file: Some(audio_path.to_path_buf()),
    })
}

fn interleave(video: Vec<PlannedChunk>, audio: &[SampleEntry]) -> Vec<PlannedChunk> {
    let ends: Vec<i64> = video
        .iter()
        .skip(1)
        .map(|chunk| chunk.video.first().map_or(i64::MAX, |s| s.pts))
        .chain(std::iter::once(i64::MAX))
        .collect();
    let mut rest = audio;
    video
        .into_iter()
        .zip(ends)
        .map(|(chunk, end)| {
            let (now, later) = rest.split_at(rest.partition_point(|s| s.pts < end));
            rest = later;
            PlannedChunk { audio: vec![now.to_vec()], ..chunk }
        })
        .collect()
}

fn to_frames(ticks: i64) -> i64 {
    let scaled = i128::from(ticks) * i128::from(SAMPLE_RATE) + i128::from(TICKS_PER_SECOND / 2);
    scaled.div_euclid(i128::from(TICKS_PER_SECOND)) as i64
}

fn soft_limit(sample: f32) -> f32 {
    let level = sample.abs();
    if level <= LIMIT_KNEE {
        return sample;
    }
    let room = 1.0 - LIMIT_KNEE;
    (LIMIT_KNEE + room * ((level - LIMIT_KNEE) / room).tanh()).copysign(sample)
}

struct FrameSink<'a> {
    path: &'a Path,
    file: BufWriter<File>,
    origin: i64,
    offset: u64,
    samples: Vec<SampleEntry>,
}

impl<'a> FrameSink<'a> {
    fn create(path: &'a Path, origin: i64) -> Result<Self, Mp4Error> {
        let file = File::create(path).map_err(Mp4Error::io(path))?;
        Ok(Self { path, file: BufWriter::new(file), origin, offset: 0, samples: Vec::new() })
    }

    fn write(&mut self, frames: Vec<AacFrame>) -> Result<(), Mp4Error> {
        for frame in frames {
            let size = u32::try_from(frame.data.len()).map_err(|_| Mp4Error::OutOfRange("audio frame size"))?;
            self.file.write_all(&frame.data).map_err(Mp4Error::io(self.path))?;
            self.samples.push(SampleEntry {
                track: TrackId::Audio(0),
                offset: self.offset,
                size,
                pts: self.origin + frame.pts,
                duration: u32::try_from(frame.duration).map_err(|_| Mp4Error::OutOfRange("audio frame duration"))?,
                keyframe: true,
            });
            self.offset += u64::from(size);
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<SampleEntry>, Mp4Error> {
        self.file.flush().map_err(Mp4Error::io(self.path))?;
        Ok(self.samples)
    }
}

struct Block {
    start: i64,
    samples: Vec<i16>,
}

impl Block {
    fn end(&self) -> i64 {
        self.start + (self.samples.len() / CHANNELS) as i64
    }

    fn add_to(&self, at: i64, mix: &mut [f32]) {
        let mix_end = at + (mix.len() / CHANNELS) as i64;
        let from = self.start.max(at);
        let to = self.end().min(mix_end);
        if from >= to {
            return;
        }
        let count = (to - from) as usize * CHANNELS;
        let target = (from - at) as usize * CHANNELS;
        let origin = (from - self.start) as usize * CHANNELS;
        for (out, &sample) in mix[target..target + count].iter_mut().zip(&self.samples[origin..origin + count]) {
            *out += f32::from(sample) / I16_SCALE;
        }
    }
}

struct TrackFeed<'a> {
    path: &'a Path,
    file: File,
    decoder: AacDecoder,
    samples: &'a [SampleEntry],
    origin: i64,
    next_in: usize,
    next_out: usize,
    expected: Option<i64>,
    decoded: Vec<i16>,
    blocks: VecDeque<Block>,
    flushed: bool,
}

impl<'a> TrackFeed<'a> {
    fn open(path: &'a Path, format: &AudioFormat, samples: &'a [SampleEntry], origin: i64) -> Result<Self, Mp4Error> {
        Ok(Self {
            path,
            file: File::open(path).map_err(Mp4Error::io(path))?,
            decoder: AacDecoder::new(&format.audio_specific_config)?,
            samples,
            origin,
            next_in: 0,
            next_out: 0,
            expected: None,
            decoded: Vec::new(),
            blocks: VecDeque::new(),
            flushed: false,
        })
    }

    fn add_to(&mut self, at: i64, mix: &mut [f32]) -> Result<(), Mp4Error> {
        let end = at + (mix.len() / CHANNELS) as i64;
        loop {
            while let Some(block) = self.blocks.front() {
                if block.start >= end {
                    return Ok(());
                }
                block.add_to(at, mix);
                if block.end() > end {
                    return Ok(());
                }
                self.blocks.pop_front();
            }
            if !self.decode_more()? {
                return Ok(());
            }
        }
    }

    fn decode_more(&mut self) -> Result<bool, Mp4Error> {
        if self.flushed {
            return Ok(false);
        }
        let pcm = match self.samples.get(self.next_in) {
            Some(sample) => {
                self.next_in += 1;
                let data = self.read(sample)?;
                self.decoder.decode(&data, sample.pts, i64::from(sample.duration))?
            }
            None => {
                self.flushed = true;
                self.decoder.flush()?
            }
        };
        self.decoded.extend(pcm);
        self.place_blocks();
        Ok(true)
    }

    fn read(&mut self, sample: &SampleEntry) -> Result<Vec<u8>, Mp4Error> {
        if sample.size > MAX_FRAME_BYTES {
            return Err(Mp4Error::Malformed("audio frame size"));
        }
        let mut data = vec![0u8; sample.size as usize];
        self.file.seek(SeekFrom::Start(sample.offset)).map_err(Mp4Error::io(self.path))?;
        self.file.read_exact(&mut data).map_err(Mp4Error::io(self.path))?;
        Ok(data)
    }

    fn place_blocks(&mut self) {
        let block_len = FRAME_SAMPLES as usize * CHANNELS;
        while self.decoded.len() >= block_len {
            let Some(sample) = self.samples.get(self.next_out) else {
                self.decoded.clear();
                return;
            };
            self.next_out += 1;
            let rest = self.decoded.split_off(block_len);
            let samples = std::mem::replace(&mut self.decoded, rest);
            let stamped = to_frames(sample.pts - self.origin) - i64::from(AAC_PRIMING_SAMPLES);
            let start = self.expected.filter(|e| (stamped - e).abs() <= PTS_JITTER_FRAMES).unwrap_or(stamped);
            self.expected = Some(start + FRAME_SAMPLES);
            self.blocks.push_back(Block { start, samples });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_audio_is_untouched_and_loud_audio_never_clips() {
        assert_eq!(soft_limit(0.5), 0.5);
        assert_eq!(soft_limit(-0.8), -0.8);
        for loud in [0.9, 1.0, 1.5, 2.0] {
            assert!(soft_limit(loud) > LIMIT_KNEE && soft_limit(loud) <= 1.0);
            assert_eq!(soft_limit(-loud), -soft_limit(loud));
        }
    }

    #[test]
    fn a_block_is_added_only_where_it_overlaps() {
        let block = Block { start: -1, samples: vec![16_384; 3 * CHANNELS] };
        let mut mix = vec![0.25f32; 4 * CHANNELS];
        block.add_to(0, &mut mix);
        assert_eq!(mix, [0.75, 0.75, 0.75, 0.75, 0.25, 0.25, 0.25, 0.25]);
        block.add_to(10, &mut mix);
        assert_eq!(mix[0], 0.75);
    }

    #[test]
    fn negative_times_round_to_the_nearest_frame() {
        assert_eq!(to_frames(TICKS_PER_SECOND), 48_000);
        assert_eq!(to_frames(-TICKS_PER_SECOND), -48_000);
        assert_eq!(to_frames(-213_333), -1_024);
    }
}
