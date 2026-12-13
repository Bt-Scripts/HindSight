use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;

use super::buffer_state::delete_chunks;
use super::error::{RecorderError, buffer_error_is_disk_full};
use super::router::{Action, AudioSample, Router, VideoSample};
use super::shared::Shared;
use super::status::StateEvent;
use crate::buffer::error::BufferError;

pub const WRITER_CHANNEL_CAPACITY: usize = 512;
pub const DISK_RETRY: Duration = Duration::from_secs(10);
pub const DISK_FULL_MESSAGE: &str = "Disk full";

pub enum WriterMsg {
    Video(VideoSample),
    Audio(AudioSample),
    EndEpoch,
    Shutdown,
}

pub fn spawn(
    shared: Arc<Shared>,
    inbox: Receiver<WriterMsg>,
) -> Result<JoinHandle<()>, RecorderError> {
    std::thread::Builder::new()
        .name("hindsight-writer".into())
        .spawn(move || WriterLoop::new(shared).run(&inbox))
        .map_err(RecorderError::spawn("chunk writer"))
}

struct WriterLoop {
    shared: Arc<Shared>,
    router: Router,
    retention: i64,
    blocked_until: Option<Instant>,
}

impl WriterLoop {
    fn new(shared: Arc<Shared>) -> WriterLoop {
        let retention = shared.config.retention_100ns();
        WriterLoop {
            shared,
            router: Router::new(0),
            retention,
            blocked_until: None,
        }
    }

    fn run(mut self, inbox: &Receiver<WriterMsg>) {
        for message in inbox.iter() {
            if matches!(message, WriterMsg::Shutdown) {
                break;
            }
            self.handle(message);
        }
        let actions = self.router.end_epoch();
        self.execute(actions);
    }

    fn handle(&mut self, message: WriterMsg) {
        let actions = match message {
            WriterMsg::Video(sample) if self.is_blocked() => {
                drop(sample);
                return;
            }
            WriterMsg::Video(sample) => self.router.on_video(sample),
            WriterMsg::Audio(sample) => self.router.on_audio(sample),
            WriterMsg::EndEpoch => self.router.end_epoch(),
            WriterMsg::Shutdown => Vec::new(),
        };
        if !actions.is_empty() {
            self.execute(actions);
        }
    }

    fn is_blocked(&self) -> bool {
        self.blocked_until
            .is_some_and(|until| Instant::now() < until)
    }

    fn execute(&mut self, actions: Vec<Action>) {
        let opened = actions.iter().any(|a| matches!(a, Action::Open { .. }));
        let sealed = actions
            .iter()
            .any(|a| matches!(a, Action::Seal | Action::Open { .. }));
        let (result, doomed, failed, audio_tracks) = {
            let mut buffer = self.shared.buffer();
            let result = actions.into_iter().try_for_each(|a| buffer.apply(a));
            let failed = if result.is_err() {
                buffer.abort()
            } else {
                None
            };
            let doomed = if sealed && result.is_ok() {
                buffer.janitor(self.retention, &self.shared.pins)
            } else {
                Vec::new()
            };
            (result, doomed, failed, buffer.audio_tracks())
        };
        let dir = &self.shared.config.buffer_dir;
        delete_chunks(dir, &doomed, audio_tracks);
        delete_chunks(dir, failed.as_slice(), audio_tracks);
        match result {
            Err(err) => self.on_write_error(&err),
            Ok(()) if opened && self.blocked_until.is_some() => {
                self.blocked_until = None;
                tracing::info!("buffer writes recovered");
                self.shared.state.apply(StateEvent::WriteRecovered);
            }
            Ok(()) => {}
        }
    }

    fn on_write_error(&mut self, err: &BufferError) {
        self.router.abort_chunk();
        self.blocked_until = Some(Instant::now() + DISK_RETRY);
        let message = write_error_message(err);
        tracing::error!(
            "buffer write failed ({err}); retrying in {} s",
            DISK_RETRY.as_secs()
        );
        self.shared.state.apply(StateEvent::WriteFailed(message));
    }
}

pub fn write_error_message(err: &BufferError) -> String {
    if buffer_error_is_disk_full(err) {
        DISK_FULL_MESSAGE.to_string()
    } else {
        format!("Buffer write failed: {err}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::path::PathBuf;
    use windows::Win32::Foundation::ERROR_DISK_FULL;

    #[test]
    fn disk_full_has_a_short_message() {
        let full = BufferError::Io {
            path: PathBuf::from("x"),
            source: io::Error::from_raw_os_error(ERROR_DISK_FULL.0 as i32),
        };
        assert_eq!(write_error_message(&full), "Disk full");
        let other = BufferError::NoVideoSamples;
        assert!(write_error_message(&other).starts_with("Buffer write failed"));
    }
}
