use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::router::Action;
use crate::buffer::chunk_writer::ChunkWriter;
use crate::buffer::error::BufferError;
use crate::buffer::index::{AudioFormat, ChunkIndex, ChunkKey, ChunkMeta, TrackId};
use crate::buffer::layout::{parse_chunk_name, remove_chunk};
use crate::buffer::retention::{PinGuard, PinSet, chunks_to_delete};
use crate::buffer::select::{HUNDRED_NS_PER_SECOND, SelectError, Selection, select};

const TEMP_SUFFIX: &str = ".tmp";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SealedChunk {
    meta: ChunkMeta,
    bytes: u64,
}

pub struct BufferState {
    dir: PathBuf,
    audio: Vec<AudioFormat>,
    open: Option<ChunkWriter>,
    open_bytes: u64,
    sealed: Vec<SealedChunk>,
}

impl BufferState {
    pub fn new(dir: PathBuf, audio: Vec<AudioFormat>) -> BufferState {
        BufferState {
            dir,
            audio,
            open: None,
            open_bytes: 0,
            sealed: Vec::new(),
        }
    }

    pub fn audio_tracks(&self) -> u8 {
        u8::try_from(self.audio.len()).unwrap_or(u8::MAX)
    }

    #[cfg(test)]
    pub fn sealed_count(&self) -> usize {
        self.sealed.len()
    }

    pub fn apply(&mut self, action: Action) -> Result<(), BufferError> {
        match action {
            Action::Seal => self.seal(),
            Action::Open { epoch, seq, video } => {
                self.seal()?;
                let writer = ChunkWriter::create(&self.dir, epoch, seq, video, self.audio.clone())?;
                self.open = Some(writer);
                self.open_bytes = 0;
                Ok(())
            }
            Action::Video(sample) => self.append(
                TrackId::Video,
                &sample.data,
                sample.pts,
                sample.duration,
                sample.keyframe,
            ),
            Action::Audio(sample) => self.append(
                TrackId::Audio(sample.track),
                &sample.data,
                sample.pts,
                sample.duration,
                false,
            ),
        }
    }

    pub fn abort(&mut self) -> Option<ChunkKey> {
        let key = self.open.take()?.key();
        self.open_bytes = 0;
        Some(key)
    }

    pub fn janitor(&mut self, retention_100ns: i64, pins: &PinSet) -> Vec<ChunkKey> {
        let doomed = chunks_to_delete(&self.metas(), retention_100ns, pins);
        if !doomed.is_empty() {
            self.sealed
                .retain(|c| doomed.binary_search(&c.meta.key).is_err());
        }
        doomed
    }

    pub fn select_and_pin(
        &self,
        seconds: u32,
        pins: &PinSet,
    ) -> Result<(Selection, PinGuard), SelectError> {
        let live = self.live();
        let selection = select(&self.metas(), live.as_ref(), seconds)?;
        let guard = selection.pin(pins);
        Ok((selection, guard))
    }

    pub fn recorded_seconds(&self) -> f64 {
        let live = self.live();
        select(&self.metas(), live.as_ref(), u32::MAX).map_or(0.0, |selection| {
            selection.covered_100ns().max(0) as f64 / HUNDRED_NS_PER_SECOND as f64
        })
    }

    #[cfg(test)]
    pub fn epochs_on_disk(&self) -> Vec<u32> {
        let mut epochs: Vec<u32> = self.sealed.iter().map(|c| c.meta.key.epoch).collect();
        epochs.dedup();
        epochs
    }

    pub fn bytes(&self) -> u64 {
        self.sealed.iter().map(|c| c.bytes).sum::<u64>() + self.open_bytes
    }

    fn metas(&self) -> Vec<ChunkMeta> {
        self.sealed.iter().map(|c| c.meta).collect()
    }

    fn live(&self) -> Option<ChunkIndex> {
        self.open.as_ref().and_then(ChunkWriter::snapshot)
    }

    fn seal(&mut self) -> Result<(), BufferError> {
        let Some(writer) = self.open.take() else {
            return Ok(());
        };
        let key = writer.key();
        self.open_bytes = 0;
        match writer.seal() {
            Ok(index) => {
                let bytes = index.samples.iter().map(|s| u64::from(s.size)).sum();
                self.sealed.push(SealedChunk {
                    meta: index.meta(),
                    bytes,
                });
                Ok(())
            }
            Err(err) => {
                delete_chunks(&self.dir, &[key], self.audio_tracks());
                Err(err)
            }
        }
    }

    fn append(
        &mut self,
        track: TrackId,
        data: &[u8],
        pts: i64,
        duration: u32,
        keyframe: bool,
    ) -> Result<(), BufferError> {
        let Some(writer) = self.open.as_mut() else {
            return Ok(());
        };
        writer.append(track, data, pts, duration, keyframe)?;
        self.open_bytes += data.len() as u64;
        Ok(())
    }
}

pub fn delete_chunks(dir: &Path, keys: &[ChunkKey], audio_tracks: u8) {
    for key in keys {
        if let Err(err) = remove_chunk(dir, *key, audio_tracks) {
            tracing::warn!("could not delete buffer chunk {key:?}: {err}");
        }
    }
}

pub fn is_buffer_file(name: &str) -> bool {
    let base = name.strip_suffix(TEMP_SUFFIX).unwrap_or(name);
    parse_chunk_name(base).is_some()
}

pub fn prepare_buffer_dir(dir: &Path) -> io::Result<usize> {
    fs::create_dir_all(dir)?;
    let mut removed = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let is_ours = name.to_str().is_some_and(is_buffer_file);
        if is_ours && entry.file_type()?.is_file() {
            fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::index::VideoFormat;
    use crate::buffer::test_support::TempDir;
    use crate::recorder::router::{AudioSample, VideoSample};

    const SECOND: i64 = HUNDRED_NS_PER_SECOND;

    fn video_format() -> VideoFormat {
        VideoFormat {
            width: 64,
            height: 64,
            sps: vec![0x67, 0x42, 0x00, 0x1E],
            pps: vec![0x68, 0xCE],
        }
    }

    fn audio_format() -> AudioFormat {
        AudioFormat {
            sample_rate: 48_000,
            channels: 2,
            audio_specific_config: vec![0x11, 0x90],
            priming_samples: 0,
        }
    }

    fn video(epoch: u32, pts: i64, keyframe: bool) -> Action {
        Action::Video(VideoSample {
            epoch,
            pts,
            duration: SECOND as u32,
            keyframe,
            data: vec![9; 100],
            format: None,
        })
    }

    fn fill(state: &mut BufferState, chunks: u64) {
        fill_epoch(state, 1, 0..chunks, 0);
    }

    fn fill_epoch(state: &mut BufferState, epoch: u32, seqs: std::ops::Range<u64>, base_s: i64) {
        for (n, seq) in seqs.enumerate() {
            let start = (base_s + n as i64 * 2) * SECOND;
            let open = Action::Open {
                epoch,
                seq,
                video: video_format(),
            };
            state.apply(open).unwrap();
            state.apply(video(epoch, start, true)).unwrap();
            state
                .apply(Action::Audio(AudioSample {
                    track: 0,
                    pts: start,
                    duration: 1000,
                    data: vec![1; 10],
                }))
                .unwrap();
            state.apply(video(epoch, start + SECOND, false)).unwrap();
        }
    }

    #[test]
    fn open_seals_the_previous_chunk_and_counts_bytes() {
        let dir = TempDir::new();
        let mut state = BufferState::new(dir.path().to_path_buf(), vec![audio_format()]);
        fill(&mut state, 3);
        assert_eq!(state.sealed_count(), 2);
        assert_eq!(state.bytes(), 3 * 210);
        assert!((state.recorded_seconds() - 6.0).abs() < 1e-9);
    }

    #[test]
    fn janitor_keeps_pinned_and_recent_chunks() {
        let dir = TempDir::new();
        let mut state = BufferState::new(dir.path().to_path_buf(), vec![audio_format()]);
        fill(&mut state, 6);
        state.apply(Action::Seal).unwrap();
        let pins = PinSet::new();
        let first = ChunkKey { epoch: 1, seq: 0 };
        let guard = pins.pin(first..=first);
        let doomed = state.janitor(5 * SECOND, &pins);
        assert_eq!(doomed.iter().map(|k| k.seq).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(state.sealed_count(), 4);
        drop(guard);
        let doomed = state.janitor(5 * SECOND, &pins);
        assert_eq!(doomed.iter().map(|k| k.seq).collect::<Vec<_>>(), vec![0]);
    }

    #[test]
    fn select_needs_video_and_pins_the_range() {
        let dir = TempDir::new();
        let mut state = BufferState::new(dir.path().to_path_buf(), vec![audio_format()]);
        let pins = PinSet::new();
        assert!(matches!(
            state.select_and_pin(10, &pins),
            Err(SelectError::EmptyBuffer)
        ));
        fill(&mut state, 3);
        let (selection, guard) = state.select_and_pin(3, &pins).unwrap();
        assert_eq!((selection.first.seq, selection.last.seq), (1, 2));
        assert!(selection.live.is_some());
        assert_eq!(pins.active_pins(), 1);
        drop(guard);
        assert_eq!(pins.active_pins(), 0);
    }

    #[test]
    fn recorded_seconds_join_epochs_and_survive_the_gap() {
        let dir = TempDir::new();
        let mut state = BufferState::new(dir.path().to_path_buf(), vec![audio_format()]);
        fill_epoch(&mut state, 1, 0..3, 0);
        state.apply(Action::Seal).unwrap();
        fill_epoch(&mut state, 2, 3..5, 300);
        assert!((state.recorded_seconds() - 10.0).abs() < 1e-9);
        assert_eq!(state.epochs_on_disk(), vec![1, 2]);
        let (selection, _guard) = state.select_and_pin(60, &PinSet::new()).unwrap();
        assert_eq!(selection.epochs(), vec![1, 2]);
        assert!(selection.truncated);
    }

    #[test]
    fn janitor_deletes_old_epochs_by_content() {
        let dir = TempDir::new();
        let mut state = BufferState::new(dir.path().to_path_buf(), vec![audio_format()]);
        fill_epoch(&mut state, 1, 0..3, 0);
        fill_epoch(&mut state, 2, 3..8, 500);
        state.apply(Action::Seal).unwrap();
        let doomed = state.janitor(6 * SECOND, &PinSet::new());
        let epochs: Vec<u32> = doomed.iter().map(|k| k.epoch).collect();
        assert_eq!(epochs, vec![1, 1, 1, 2, 2]);
        assert_eq!(state.epochs_on_disk(), vec![2]);
    }

    #[test]
    fn abort_returns_the_open_key() {
        let dir = TempDir::new();
        let mut state = BufferState::new(dir.path().to_path_buf(), vec![audio_format()]);
        fill(&mut state, 1);
        assert_eq!(state.abort().map(|k| k.seq), Some(0));
        assert_eq!(state.abort(), None);
        assert_eq!(state.bytes(), 0);
    }

    #[test]
    fn prepare_removes_only_buffer_files() {
        let dir = TempDir::new();
        let keep = dir.path().join("notes.txt");
        fs::write(&keep, b"x").unwrap();
        for name in [
            "e0001_00000001.v",
            "e0001_00000001.a1",
            "e0001_00000001.idx.tmp",
        ] {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        assert_eq!(prepare_buffer_dir(dir.path()).unwrap(), 3);
        assert!(keep.exists());
        let missing = dir.path().join("new");
        assert_eq!(prepare_buffer_dir(&missing).unwrap(), 0);
        assert!(missing.is_dir());
    }

    #[test]
    fn buffer_file_names_are_recognised() {
        assert!(is_buffer_file("e0002_00000345.idx"));
        assert!(is_buffer_file("e0002_00000345.idx.tmp"));
        assert!(!is_buffer_file("clip.mp4"));
        assert!(!is_buffer_file("e00_x.v"));
    }
}
