use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use super::error::BufferError;
use super::index::codec::MAX_AUDIO_TRACKS;
use super::index::{
    AudioFormat, ChunkIndex, ChunkKey, SampleEntry, TrackId, VideoFormat, video_span,
};
use super::layout::{ChunkFile, chunk_path, index_temp_path};

const FILE_BUFFER_BYTES: usize = 256 * 1024;

struct TrackFile {
    writer: BufWriter<File>,
    path: PathBuf,
    written: u64,
}

impl TrackFile {
    fn create(path: PathBuf) -> Result<TrackFile, BufferError> {
        let file = File::create(&path).map_err(BufferError::io(&path))?;
        Ok(TrackFile {
            writer: BufWriter::with_capacity(FILE_BUFFER_BYTES, file),
            path,
            written: 0,
        })
    }

    fn append(&mut self, data: &[u8]) -> Result<u64, BufferError> {
        self.writer
            .write_all(data)
            .map_err(BufferError::io(&self.path))?;
        let offset = self.written;
        self.written += data.len() as u64;
        Ok(offset)
    }

    fn flush(&mut self) -> Result<(), BufferError> {
        self.writer.flush().map_err(BufferError::io(&self.path))
    }
}

pub struct ChunkWriter {
    dir: PathBuf,
    key: ChunkKey,
    video: VideoFormat,
    audio: Vec<AudioFormat>,
    files: Vec<TrackFile>,
    samples: Vec<SampleEntry>,
    flushed_samples: usize,
}

impl ChunkWriter {
    pub fn create(
        dir: &Path,
        epoch: u32,
        seq: u64,
        video: VideoFormat,
        audio: Vec<AudioFormat>,
    ) -> Result<ChunkWriter, BufferError> {
        if audio.len() > MAX_AUDIO_TRACKS {
            return Err(BufferError::TooManyAudioTracks(audio.len()));
        }
        let key = ChunkKey { epoch, seq };
        let mut files = vec![TrackFile::create(chunk_path(dir, key, ChunkFile::Video))?];
        for n in 0..audio.len() {
            let file = ChunkFile::Audio(n as u8);
            files.push(TrackFile::create(chunk_path(dir, key, file))?);
        }
        Ok(ChunkWriter {
            dir: dir.to_path_buf(),
            key,
            video,
            audio,
            files,
            samples: Vec::new(),
            flushed_samples: 0,
        })
    }

    pub fn key(&self) -> ChunkKey {
        self.key
    }

    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }

    pub fn video_bytes(&self) -> u64 {
        self.files[0].written
    }

    pub fn append(
        &mut self,
        track: TrackId,
        data: &[u8],
        pts: i64,
        duration: u32,
        keyframe: bool,
    ) -> Result<(), BufferError> {
        let slot = self.slot(track)?;
        let size =
            u32::try_from(data.len()).map_err(|_| BufferError::SampleTooLarge(data.len()))?;
        let offset = self.files[slot].append(data)?;
        self.samples.push(SampleEntry {
            track,
            offset,
            size,
            pts,
            duration,
            keyframe,
        });
        if track == TrackId::Video {
            self.flush_all()?;
        }
        Ok(())
    }

    pub fn flush_all(&mut self) -> Result<(), BufferError> {
        for file in &mut self.files {
            file.flush()?;
        }
        self.flushed_samples = self.samples.len();
        Ok(())
    }

    pub fn snapshot(&self) -> Option<ChunkIndex> {
        self.build_index(&self.samples[..self.flushed_samples])
    }

    pub fn seal(mut self) -> Result<ChunkIndex, BufferError> {
        self.flush_all()?;
        let index = self
            .build_index(&self.samples)
            .ok_or(BufferError::NoVideoSamples)?;
        let bytes = index.encode()?;
        let temp = index_temp_path(&self.dir, self.key);
        let target = chunk_path(&self.dir, self.key, ChunkFile::Index);
        fs::write(&temp, &bytes).map_err(BufferError::io(&temp))?;
        fs::rename(&temp, &target).map_err(BufferError::io(&target))?;
        Ok(index)
    }

    fn slot(&self, track: TrackId) -> Result<usize, BufferError> {
        match track {
            TrackId::Video => Ok(0),
            TrackId::Audio(n) if usize::from(n) < self.audio.len() => Ok(usize::from(n) + 1),
            TrackId::Audio(_) => Err(BufferError::UnknownTrack(track)),
        }
    }

    fn build_index(&self, samples: &[SampleEntry]) -> Option<ChunkIndex> {
        let (start_pts, end_pts) = video_span(samples)?;
        Some(ChunkIndex {
            epoch: self.key.epoch,
            seq: self.key.seq,
            start_pts,
            end_pts,
            video: self.video.clone(),
            audio: self.audio.clone(),
            samples: samples.to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::layout::read_index;
    use crate::buffer::test_support::TempDir;

    fn video_format() -> VideoFormat {
        VideoFormat {
            width: 640,
            height: 360,
            sps: vec![0x67, 0x42, 0x00, 0x1E],
            pps: vec![0x68, 0xCE],
        }
    }

    fn audio_format() -> AudioFormat {
        AudioFormat {
            sample_rate: 48_000,
            channels: 2,
            audio_specific_config: vec![0x11, 0x90],
            priming_samples: 1024,
        }
    }

    fn open(dir: &Path, audio: usize) -> ChunkWriter {
        let formats = vec![audio_format(); audio];
        ChunkWriter::create(dir, 1, 4, video_format(), formats).unwrap()
    }

    #[test]
    fn append_records_offsets_per_track() {
        let dir = TempDir::new();
        let mut writer = open(dir.path(), 2);
        writer
            .append(TrackId::Video, &[1; 10], 100, 50, true)
            .unwrap();
        writer
            .append(TrackId::Audio(0), &[2; 7], 100, 20, false)
            .unwrap();
        writer
            .append(TrackId::Video, &[3; 5], 150, 50, false)
            .unwrap();
        writer
            .append(TrackId::Audio(1), &[4; 3], 100, 20, false)
            .unwrap();
        writer
            .append(TrackId::Audio(0), &[5; 7], 120, 20, false)
            .unwrap();
        let index = writer.seal().unwrap();
        let offsets: Vec<(TrackId, u64, u32)> = index
            .samples
            .iter()
            .map(|s| (s.track, s.offset, s.size))
            .collect();
        assert_eq!(
            offsets,
            vec![
                (TrackId::Video, 0, 10),
                (TrackId::Audio(0), 0, 7),
                (TrackId::Video, 10, 5),
                (TrackId::Audio(1), 0, 3),
                (TrackId::Audio(0), 7, 7),
            ]
        );
        assert_eq!((index.start_pts, index.end_pts), (100, 200));
    }

    #[test]
    fn seal_writes_bytes_and_a_decodable_index() {
        let dir = TempDir::new();
        let mut writer = open(dir.path(), 1);
        writer.append(TrackId::Video, b"abc", 0, 10, true).unwrap();
        writer
            .append(TrackId::Audio(0), b"xyz", 0, 10, false)
            .unwrap();
        let key = writer.key();
        let sealed = writer.seal().unwrap();
        let loaded = read_index(dir.path(), key).unwrap();
        assert_eq!(loaded, sealed);
        let video = fs::read(chunk_path(dir.path(), key, ChunkFile::Video)).unwrap();
        let audio = fs::read(chunk_path(dir.path(), key, ChunkFile::Audio(0))).unwrap();
        assert_eq!(
            (video.as_slice(), audio.as_slice()),
            (&b"abc"[..], &b"xyz"[..])
        );
        assert!(!index_temp_path(dir.path(), key).exists());
    }

    #[test]
    fn snapshot_is_none_before_any_video() {
        let dir = TempDir::new();
        let mut writer = open(dir.path(), 1);
        assert!(writer.snapshot().is_none());
        writer
            .append(TrackId::Audio(0), b"xyz", 0, 10, false)
            .unwrap();
        assert!(writer.snapshot().is_none());
    }

    #[test]
    fn snapshot_exposes_only_flushed_samples_and_their_bytes_are_on_disk() {
        let dir = TempDir::new();
        let mut writer = open(dir.path(), 1);
        writer.append(TrackId::Video, b"vv", 100, 10, true).unwrap();
        writer
            .append(TrackId::Audio(0), b"aa", 100, 10, false)
            .unwrap();
        let before = writer.snapshot().unwrap();
        assert_eq!(before.samples.len(), 1);
        writer
            .append(TrackId::Video, b"ww", 110, 10, false)
            .unwrap();
        let after = writer.snapshot().unwrap();
        assert_eq!(after.samples.len(), 3);
        assert_eq!((after.start_pts, after.end_pts), (100, 120));
        for sample in &after.samples {
            let path = chunk_path(dir.path(), writer.key(), ChunkFile::for_track(sample.track));
            let bytes = fs::read(path).unwrap();
            let end = sample.offset as usize + sample.size as usize;
            assert!(bytes.len() >= end);
        }
    }

    #[test]
    fn unknown_audio_track_is_rejected() {
        let dir = TempDir::new();
        let mut writer = open(dir.path(), 1);
        let err = writer
            .append(TrackId::Audio(1), b"x", 0, 1, false)
            .unwrap_err();
        assert!(matches!(err, BufferError::UnknownTrack(TrackId::Audio(1))));
        assert_eq!(writer.sample_count(), 0);
    }

    #[test]
    fn sealing_without_video_fails_and_leaves_no_index() {
        let dir = TempDir::new();
        let writer = open(dir.path(), 1);
        let key = writer.key();
        assert!(matches!(writer.seal(), Err(BufferError::NoVideoSamples)));
        assert!(!chunk_path(dir.path(), key, ChunkFile::Index).exists());
    }

    #[test]
    fn three_audio_tracks_are_rejected() {
        let dir = TempDir::new();
        let formats = vec![audio_format(); 3];
        let result = ChunkWriter::create(dir.path(), 0, 0, video_format(), formats);
        assert!(matches!(result, Err(BufferError::TooManyAudioTracks(3))));
    }

    #[test]
    fn video_bytes_tracks_written_size() {
        let dir = TempDir::new();
        let mut writer = open(dir.path(), 0);
        writer
            .append(TrackId::Video, &[0; 100], 0, 10, true)
            .unwrap();
        writer
            .append(TrackId::Video, &[0; 50], 10, 10, false)
            .unwrap();
        assert_eq!(writer.video_bytes(), 150);
    }

    #[test]
    fn create_in_missing_directory_fails() {
        let dir = TempDir::new();
        let missing = dir.path().join("nope");
        let result = ChunkWriter::create(&missing, 0, 0, video_format(), vec![]);
        assert!(matches!(result, Err(BufferError::Io { .. })));
    }
}
