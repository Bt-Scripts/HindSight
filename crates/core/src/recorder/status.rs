use std::sync::{Mutex, PoisonError};

use crate::control::StatusInfo;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecorderState {
    Starting,
    Recording,
    Paused,
    Restarting,
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecorderStatus {
    pub state: RecorderState,
    pub encoder_name: String,
    pub hardware: bool,
    pub fps: u32,
    pub delivered: u64,
    pub repeated: u64,
    pub dropped: u64,
    pub buffer_seconds_available: f64,
    pub recorded_seconds: f64,
    pub buffer_bytes: u64,
    pub epoch: u32,
    pub audio_tracks: Vec<String>,
    pub audio_error: Option<String>,
    pub audio_dropped: u64,
    pub target_label: String,
    pub waiting: bool,
}

impl RecorderStatus {
    pub fn is_recording(&self) -> bool {
        self.state == RecorderState::Recording
    }

    pub fn waiting_for(&self) -> Option<&str> {
        self.waiting.then_some(self.target_label.as_str())
    }

    pub fn status_info(&self) -> StatusInfo {
        StatusInfo {
            recording: self.is_recording(),
            paused: self.state == RecorderState::Paused,
            buffer_seconds: self.buffer_seconds_available.max(0.0).floor() as u32,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoPhase {
    #[default]
    Starting,
    Running,
    Restarting,
    Paused,
    Waiting,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateEvent {
    VideoRunning,
    VideoLost,
    Paused,
    Resuming,
    TargetMissing(String),
    Stopped,
    WriteFailed(String),
    WriteRecovered,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateMachine {
    phase: VideoPhase,
    write_error: Option<String>,
    target_name: Option<String>,
}

impl StateMachine {
    pub fn apply(&self, event: StateEvent) -> StateMachine {
        let phase = next_phase(self.phase, &event);
        let target_name = match &event {
            StateEvent::TargetMissing(name) => Some(name.clone()),
            StateEvent::VideoRunning | StateEvent::Stopped => None,
            _ => self.target_name.clone(),
        };
        let write_error = match event {
            StateEvent::WriteFailed(message) => Some(message),
            StateEvent::WriteRecovered | StateEvent::Stopped => None,
            _ => self.write_error.clone(),
        };
        StateMachine {
            phase,
            write_error,
            target_name,
        }
    }

    pub fn waiting_for(&self) -> Option<&str> {
        match self.phase {
            VideoPhase::Waiting => self.target_name.as_deref(),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn phase(&self) -> VideoPhase {
        self.phase
    }

    pub fn state(&self) -> RecorderState {
        match (self.phase, &self.write_error) {
            (VideoPhase::Paused, _) => RecorderState::Paused,
            (VideoPhase::Stopped, _) => RecorderState::Error("Stopped".into()),
            (_, Some(message)) => RecorderState::Error(message.clone()),
            (VideoPhase::Starting, None) => RecorderState::Starting,
            (VideoPhase::Running, None) => RecorderState::Recording,
            (VideoPhase::Restarting, None) => RecorderState::Restarting,
            (VideoPhase::Waiting, None) => RecorderState::Starting,
        }
    }
}

fn next_phase(current: VideoPhase, event: &StateEvent) -> VideoPhase {
    if current == VideoPhase::Stopped {
        return VideoPhase::Stopped;
    }
    match event {
        StateEvent::VideoRunning => VideoPhase::Running,
        StateEvent::VideoLost if current == VideoPhase::Paused => VideoPhase::Paused,
        StateEvent::VideoLost => VideoPhase::Restarting,
        StateEvent::Paused => VideoPhase::Paused,
        StateEvent::Resuming => VideoPhase::Starting,
        StateEvent::TargetMissing(_) if current == VideoPhase::Paused => VideoPhase::Paused,
        StateEvent::TargetMissing(_) => VideoPhase::Waiting,
        StateEvent::Stopped => VideoPhase::Stopped,
        StateEvent::WriteFailed(_) | StateEvent::WriteRecovered => current,
    }
}

#[derive(Default)]
pub struct StateCell {
    inner: Mutex<StateMachine>,
}

impl StateCell {
    pub fn apply(&self, event: StateEvent) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let next = guard.apply(event);
        if next.state() != guard.state() {
            tracing::info!("recorder state: {:?}", next.state());
        }
        *guard = next;
    }

    pub fn snapshot(&self) -> StateMachine {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(events: Vec<StateEvent>) -> StateMachine {
        events
            .into_iter()
            .fold(StateMachine::default(), |machine, event| {
                machine.apply(event)
            })
    }

    #[test]
    fn starts_in_starting_then_records() {
        assert_eq!(StateMachine::default().state(), RecorderState::Starting);
        assert_eq!(
            run(vec![StateEvent::VideoRunning]).state(),
            RecorderState::Recording
        );
    }

    #[test]
    fn device_loss_restarts_then_recovers() {
        let lost = run(vec![StateEvent::VideoRunning, StateEvent::VideoLost]);
        assert_eq!(lost.state(), RecorderState::Restarting);
        assert_eq!(
            lost.apply(StateEvent::VideoRunning).state(),
            RecorderState::Recording
        );
    }

    #[test]
    fn pause_and_resume() {
        let paused = run(vec![StateEvent::VideoRunning, StateEvent::Paused]);
        assert_eq!(paused.state(), RecorderState::Paused);
        assert_eq!(
            paused.apply(StateEvent::VideoLost).state(),
            RecorderState::Paused
        );
        let resuming = paused.apply(StateEvent::Resuming);
        assert_eq!(resuming.state(), RecorderState::Starting);
        assert_eq!(
            resuming.apply(StateEvent::VideoRunning).state(),
            RecorderState::Recording
        );
    }

    #[test]
    fn write_failure_overrides_recording_until_recovered() {
        let failed = run(vec![
            StateEvent::VideoRunning,
            StateEvent::WriteFailed("Disk full".into()),
        ]);
        assert_eq!(failed.state(), RecorderState::Error("Disk full".into()));
        let lost = failed.apply(StateEvent::VideoLost);
        assert_eq!(lost.state(), RecorderState::Error("Disk full".into()));
        assert_eq!(lost.phase(), VideoPhase::Restarting);
        assert_eq!(
            failed.apply(StateEvent::WriteRecovered).state(),
            RecorderState::Recording
        );
    }

    #[test]
    fn pause_wins_over_write_failure() {
        let machine = run(vec![
            StateEvent::WriteFailed("Disk full".into()),
            StateEvent::Paused,
        ]);
        assert_eq!(machine.state(), RecorderState::Paused);
    }

    #[test]
    fn stopped_is_terminal() {
        let stopped = run(vec![StateEvent::VideoRunning, StateEvent::Stopped]);
        assert_eq!(stopped.phase(), VideoPhase::Stopped);
        assert_eq!(
            stopped.apply(StateEvent::VideoRunning).phase(),
            VideoPhase::Stopped
        );
        assert!(matches!(stopped.state(), RecorderState::Error(_)));
    }

    #[test]
    fn status_info_reflects_state() {
        let status = RecorderStatus {
            state: RecorderState::Paused,
            encoder_name: String::new(),
            hardware: true,
            fps: 60,
            delivered: 0,
            repeated: 0,
            dropped: 0,
            buffer_seconds_available: 12.9,
            recorded_seconds: 12.9,
            buffer_bytes: 0,
            epoch: 1,
            audio_tracks: Vec::new(),
            audio_error: None,
            audio_dropped: 0,
            target_label: "Game".into(),
            waiting: false,
        };
        let info = status.status_info();
        assert!(info.paused && !info.recording);
        assert_eq!(info.buffer_seconds, 12);
        assert_eq!(status.waiting_for(), None);
        let waiting = RecorderStatus {
            waiting: true,
            ..status
        };
        assert_eq!(waiting.waiting_for(), Some("Game"));
    }

    #[test]
    fn missing_target_waits_then_records_when_it_appears() {
        let waiting = run(vec![StateEvent::TargetMissing("Game".into())]);
        assert_eq!(waiting.phase(), VideoPhase::Waiting);
        assert_eq!(waiting.waiting_for(), Some("Game"));
        assert!(!waiting.state().eq(&RecorderState::Recording));
        let recording = waiting.apply(StateEvent::VideoRunning);
        assert_eq!(recording.state(), RecorderState::Recording);
        assert_eq!(recording.waiting_for(), None);
    }

    #[test]
    fn closed_window_returns_to_waiting() {
        let machine = run(vec![
            StateEvent::VideoRunning,
            StateEvent::TargetMissing("Game".into()),
        ]);
        assert_eq!(machine.phase(), VideoPhase::Waiting);
        assert_eq!(machine.waiting_for(), Some("Game"));
    }

    #[test]
    fn pause_overrides_waiting_and_resume_can_wait_again() {
        let paused = run(vec![
            StateEvent::TargetMissing("Game".into()),
            StateEvent::Paused,
        ]);
        assert_eq!(paused.state(), RecorderState::Paused);
        assert_eq!(paused.waiting_for(), None);
        assert_eq!(
            paused
                .apply(StateEvent::TargetMissing("Game".into()))
                .state(),
            RecorderState::Paused
        );
        let resumed = paused
            .apply(StateEvent::Resuming)
            .apply(StateEvent::TargetMissing("Game".into()));
        assert_eq!(resumed.phase(), VideoPhase::Waiting);
    }

    #[test]
    fn write_failure_shows_while_waiting() {
        let machine = run(vec![
            StateEvent::TargetMissing("Game".into()),
            StateEvent::WriteFailed("Disk full".into()),
        ]);
        assert_eq!(machine.state(), RecorderState::Error("Disk full".into()));
        assert_eq!(machine.waiting_for(), Some("Game"));
    }

    #[test]
    fn rebuild_failure_after_waiting_restarts() {
        let machine = run(vec![
            StateEvent::TargetMissing("Game".into()),
            StateEvent::VideoLost,
        ]);
        assert_eq!(machine.state(), RecorderState::Restarting);
        assert_eq!(machine.waiting_for(), None);
    }

    #[test]
    fn stop_while_waiting_is_terminal() {
        let machine = run(vec![
            StateEvent::TargetMissing("Game".into()),
            StateEvent::Stopped,
        ]);
        assert_eq!(machine.phase(), VideoPhase::Stopped);
        assert_eq!(machine.waiting_for(), None);
    }
}
