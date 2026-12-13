mod audio;
mod backoff;
mod buffer_state;
mod config;
mod error;
mod naming;
mod pipeline;
mod ptt;
mod router;
#[cfg(test)]
mod router_tests;
mod save;
mod shared;
mod status;
mod target;
mod video;
mod writer;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel::{Sender, bounded, unbounded};

pub use backoff::{Backoff, delay_for};
pub use config::{
    CHUNK_SECONDS, RecorderConfig, retention_100ns, retention_seconds, validate_target,
};
pub use error::{RecorderError, SaveError, SaveErrorKind, is_disk_full};
pub use ptt::{PushToTalk, RELEASE_TAIL};
pub use naming::{LocalTime, candidate_name, clip_stem, duration_label, local_now};
pub use save::{MAX_CONCURRENT_SAVES, SavedClip};
pub use status::{RecorderState, RecorderStatus};

use audio::{AudioCommand, AudioTrack};
use buffer_state::{BufferState, prepare_buffer_dir};
use shared::{AudioHealth, Shared};
use status::StateEvent;
use video::VideoCommand;
use writer::{WRITER_CHANNEL_CAPACITY, WriterMsg};

use crate::capture::CaptureTarget;
use crate::control::{ControlHandler, SaveFailure, SaveOutcome, StatusInfo};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct RecorderHandle {
    shared: Arc<Shared>,
    video: Sender<VideoCommand>,
    audio: Vec<Sender<AudioCommand>>,
    push_to_talk: PushToTalk,
}

impl RecorderHandle {
    pub fn save_clip(&self, seconds: u32, dest_dir: &Path) -> Result<SavedClip, SaveError> {
        save::save_clip(&self.shared, seconds, dest_dir)
    }

    pub fn status(&self) -> RecorderStatus {
        self.shared.status()
    }

    pub fn config(&self) -> &RecorderConfig {
        &self.shared.config
    }

    pub fn pause(&self) {
        if !self.shared.is_running() {
            return;
        }
        self.audio.iter().for_each(|tx| {
            let _ = tx.send(AudioCommand::Pause);
        });
        if let Err(err) = self.request(VideoCommand::Pause) {
            tracing::warn!("pause did not complete: {err}");
        }
    }

    pub fn resume(&self) -> Result<(), RecorderError> {
        if !self.shared.is_running() {
            return Err(RecorderError::Stopped);
        }
        self.audio.iter().for_each(|tx| {
            let _ = tx.send(AudioCommand::Resume);
        });
        self.request(VideoCommand::Resume)
    }

    pub fn retarget(&self, target: CaptureTarget) -> Result<(), RecorderError> {
        if !self.shared.is_running() {
            return Err(RecorderError::Stopped);
        }
        validate_target(&target)?;
        self.request(|reply| VideoCommand::Retarget(target, reply))
    }

    pub fn target(&self) -> CaptureTarget {
        self.shared.target()
    }

    pub fn set_push_to_talk(&self, key: Option<u32>) {
        self.push_to_talk.set(key);
    }

    fn request(
        &self,
        make: impl FnOnce(video::Reply) -> VideoCommand,
    ) -> Result<(), RecorderError> {
        let (reply_tx, reply_rx) = bounded(1);
        self.video
            .send(make(reply_tx))
            .map_err(|_| RecorderError::ThreadLost)?;
        match reply_rx.recv_timeout(COMMAND_TIMEOUT) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(message)) => Err(RecorderError::Restart(message)),
            Err(_) => Err(RecorderError::ThreadLost),
        }
    }
}

pub struct Recorder {
    handle: RecorderHandle,
    writer_tx: Sender<WriterMsg>,
    threads: Vec<JoinHandle<()>>,
    writer_thread: Option<JoinHandle<()>>,
}

impl Recorder {
    pub fn start(config: RecorderConfig) -> Result<Recorder, RecorderError> {
        config.validate()?;
        let removed =
            prepare_buffer_dir(&config.buffer_dir).map_err(|source| RecorderError::BufferDir {
                path: config.buffer_dir.clone(),
                source,
            })?;
        tracing::info!(
            "buffer dir {} ready ({removed} stale files removed)",
            config.buffer_dir.display()
        );
        let (writer_tx, writer_rx) = bounded(WRITER_CHANNEL_CAPACITY);
        let health = Arc::new(AudioHealth::default());
        let push_to_talk = PushToTalk::new(config.push_to_talk);
        let tracks = audio::start_tracks(&config, &writer_tx, &health, &push_to_talk);
        let (video_tx, video_rx) = unbounded();
        let shared = Arc::new(build_shared(config, &tracks, health));
        let handle = RecorderHandle {
            shared: Arc::clone(&shared),
            video: video_tx,
            audio: tracks.iter().map(|t| t.control.clone()).collect(),
            push_to_talk,
        };
        let mut recorder = Recorder {
            handle,
            writer_tx: writer_tx.clone(),
            threads: tracks.into_iter().map(|t| t.thread).collect(),
            writer_thread: Some(writer::spawn(Arc::clone(&shared), writer_rx)?),
        };
        let (video_thread, ready) = video::spawn(shared, writer_tx, video_rx)?;
        recorder.threads.insert(0, video_thread);
        match ready.recv() {
            Ok(Ok(())) => Ok(recorder),
            Ok(Err(err)) => {
                recorder.shutdown();
                Err(err)
            }
            Err(_) => {
                recorder.shutdown();
                Err(RecorderError::ThreadLost)
            }
        }
    }

    pub fn handle(&self) -> RecorderHandle {
        self.handle.clone()
    }

    pub fn save_clip(&self, seconds: u32, dest_dir: &Path) -> Result<SavedClip, SaveError> {
        self.handle.save_clip(seconds, dest_dir)
    }

    pub fn pause(&self) {
        self.handle.pause();
    }

    pub fn resume(&self) -> Result<(), RecorderError> {
        self.handle.resume()
    }

    pub fn retarget(&self, target: CaptureTarget) -> Result<(), RecorderError> {
        self.handle.retarget(target)
    }

    pub fn set_push_to_talk(&self, key: Option<u32>) {
        self.handle.set_push_to_talk(key);
    }

    pub fn status(&self) -> RecorderStatus {
        self.handle.status()
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let shared = &self.handle.shared;
        if !shared.is_running() && self.writer_thread.is_none() {
            return;
        }
        shared.mark_stopped();
        let _ = self.handle.video.send(VideoCommand::Stop);
        self.handle.audio.iter().for_each(|tx| {
            let _ = tx.send(AudioCommand::Stop);
        });
        for thread in self.threads.drain(..) {
            if thread.join().is_err() {
                tracing::error!("a recorder thread panicked");
            }
        }
        let _ = self.writer_tx.send(WriterMsg::Shutdown);
        if let Some(thread) = self.writer_thread.take()
            && thread.join().is_err()
        {
            tracing::error!("the chunk writer thread panicked");
        }
        shared.state.apply(StateEvent::Stopped);
        tracing::info!("recorder stopped");
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn build_shared(config: RecorderConfig, tracks: &[AudioTrack], health: Arc<AudioHealth>) -> Shared {
    let formats = tracks.iter().map(|t| t.format.clone()).collect();
    let labels = tracks.iter().map(|t| t.label.clone()).collect();
    let buffer = BufferState::new(config.buffer_dir.clone(), formats);
    Shared::new(config, buffer, health, labels)
}

#[derive(Clone)]
pub struct RecorderControl {
    pub recorder: RecorderHandle,
    pub clips_dir: PathBuf,
}

impl ControlHandler for RecorderControl {
    fn status(&self) -> StatusInfo {
        self.recorder.status().status_info()
    }

    fn save_clip(&self, seconds: u32) -> Result<SaveOutcome, SaveFailure> {
        self.recorder
            .save_clip(seconds, &self.clips_dir)
            .map(SaveOutcome::from)
            .map_err(SaveFailure::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn public_types_cross_threads() {
        assert_send_sync::<Recorder>();
        assert_send_sync::<RecorderHandle>();
        assert_send_sync::<RecorderControl>();
    }
}
