use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::error::{SaveError, SaveErrorKind};
use super::naming::{clip_stem, local_now, reserve_clip_path};
use super::shared::Shared;
use crate::buffer::select::{HUNDRED_NS_PER_SECOND, SelectError};
use crate::control::SaveOutcome;
use crate::mp4::{ClipPlan, write_clip};

pub const MAX_CONCURRENT_SAVES: usize = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct SavedClip {
    pub path: PathBuf,
    pub seconds: f64,
    pub truncated: bool,
    pub bytes: u64,
    pub elapsed: Duration,
}

impl From<SavedClip> for SaveOutcome {
    fn from(clip: SavedClip) -> SaveOutcome {
        SaveOutcome {
            path: clip.path,
            seconds: clip.seconds.max(0.0).round() as u32,
            truncated: clip.truncated,
        }
    }
}

pub struct SaveSlot<'a> {
    counter: &'a AtomicUsize,
}

impl<'a> SaveSlot<'a> {
    pub fn acquire(counter: &'a AtomicUsize, limit: usize) -> Option<SaveSlot<'a>> {
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < limit).then_some(n + 1)
            })
            .ok()
            .map(|_| SaveSlot { counter })
    }
}

impl Drop for SaveSlot<'_> {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn save_clip(shared: &Shared, seconds: u32, dest_dir: &Path) -> Result<SavedClip, SaveError> {
    let started = Instant::now();
    let seconds = seconds.max(1);
    if !shared.is_running() {
        return Err(SaveError::new(
            SaveErrorKind::NotRecording,
            "the recorder is stopped",
        ));
    }
    let _slot = SaveSlot::acquire(&shared.saves, MAX_CONCURRENT_SAVES)
        .ok_or_else(|| SaveError::new(SaveErrorKind::Busy, "two saves are already in progress"))?;
    let (selection, _pin) = shared
        .buffer()
        .select_and_pin(seconds, &shared.pins)
        .map_err(|err| select_error(&err))?;
    let plan = ClipPlan::build(&selection, &shared.config.buffer_dir)
        .map_err(|err| SaveError::from_mp4(&err))?
        .with_audio_names(shared.audio_labels.clone());
    fs::create_dir_all(dest_dir)
        .map_err(|err| SaveError::from_io("creating the clip folder", &err))?;
    let stem = clip_stem(local_now(), seconds);
    let path = reserve_clip_path(dest_dir, &stem)
        .map_err(|err| SaveError::from_io("reserving the clip name", &err))?;
    let stats = write_clip(&plan, &path).map_err(|err| {
        let _ = fs::remove_file(&path);
        SaveError::from_mp4(&err)
    })?;
    let clip = SavedClip {
        path,
        seconds: stats.duration_100ns as f64 / HUNDRED_NS_PER_SECOND as f64,
        truncated: selection.truncated,
        bytes: stats.file_bytes,
        elapsed: started.elapsed(),
    };
    tracing::info!(
        "saved {} ({:.1} s, {} bytes) in {:?}",
        clip.path.display(),
        clip.seconds,
        clip.bytes,
        clip.elapsed
    );
    Ok(clip)
}

fn select_error(err: &SelectError) -> SaveError {
    match err {
        SelectError::EmptyBuffer => {
            SaveError::new(SaveErrorKind::NotRecording, "nothing has been recorded yet")
        }
        SelectError::ZeroRequest => SaveError::new(SaveErrorKind::Internal, err.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_cap_concurrency_and_release_on_drop() {
        let counter = AtomicUsize::new(0);
        let first = SaveSlot::acquire(&counter, 2);
        let second = SaveSlot::acquire(&counter, 2);
        assert!(first.is_some() && second.is_some());
        assert!(SaveSlot::acquire(&counter, 2).is_none());
        drop(first);
        assert!(SaveSlot::acquire(&counter, 2).is_some());
        drop(second);
        assert_eq!(counter.load(Ordering::Acquire), 0);
    }

    #[test]
    fn empty_buffer_means_not_recording() {
        assert_eq!(
            select_error(&SelectError::EmptyBuffer).kind,
            SaveErrorKind::NotRecording
        );
    }

    #[test]
    fn outcome_rounds_seconds() {
        let clip = SavedClip {
            path: PathBuf::from("c.mp4"),
            seconds: 31.6,
            truncated: true,
            bytes: 1,
            elapsed: Duration::ZERO,
        };
        let outcome = SaveOutcome::from(clip);
        assert_eq!((outcome.seconds, outcome.truncated), (32, true));
    }
}
