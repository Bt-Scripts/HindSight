use hindsight_core::recorder::{RecorderState, RecorderStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Recording,
    Waiting,
    Transient,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub phase: Phase,
    pub target: String,
    pub epoch: u32,
}

impl Snapshot {
    pub fn of(status: &RecorderStatus) -> Self {
        let phase = match (&status.state, status.waiting) {
            (_, true) => Phase::Waiting,
            (RecorderState::Recording, false) => Phase::Recording,
            (RecorderState::Starting | RecorderState::Restarting, false) => Phase::Transient,
            (RecorderState::Paused | RecorderState::Error(_), false) => Phase::Idle,
        };
        Self { phase, target: status.target_label.clone(), epoch: status.epoch }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fire {
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    target: String,
    epoch: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Suppress {
    Off,
    UntilRecording,
    UntilEpochAfter(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutosaveWatch {
    recording: Option<Seen>,
    suppress: Suppress,
    stopped: bool,
    waiting: bool,
    saved: Option<u32>,
}

impl Default for AutosaveWatch {
    fn default() -> Self {
        Self { recording: None, suppress: Suppress::Off, stopped: false, waiting: false, saved: None }
    }
}

impl AutosaveWatch {
    pub fn observe(&self, snapshot: Option<&Snapshot>, armed: bool) -> (Self, Option<Fire>) {
        if self.stopped {
            return (self.clone(), None);
        }
        let Some(now) = snapshot else {
            return (Self { recording: None, waiting: false, saved: None, ..self.clone() }, None);
        };
        let recording = self.recording.clone().filter(|seen| now.epoch >= seen.epoch);
        match now.phase {
            Phase::Recording => (self.recorded(now), None),
            Phase::Transient => (Self { recording, waiting: false, saved: None, ..self.clone() }, None),
            Phase::Idle => (Self { recording: None, waiting: false, saved: None, ..self.clone() }, None),
            Phase::Waiting => {
                let fire = recording.filter(|_| armed && self.suppress == Suppress::Off).map(|seen| Fire {
                    target: if now.target.is_empty() { seen.target } else { now.target.clone() },
                });
                let saved = if self.waiting { self.saved } else { None };
                (Self { recording: None, waiting: true, saved, ..self.clone() }, fire)
            }
        }
    }

    fn recorded(&self, now: &Snapshot) -> Self {
        let suppress = match self.suppress {
            Suppress::UntilEpochAfter(epoch) if now.epoch <= epoch => self.suppress,
            _ => Suppress::Off,
        };
        let recording = (suppress == Suppress::Off).then(|| Seen { target: now.target.clone(), epoch: now.epoch });
        Self { recording, suppress, waiting: false, saved: None, ..self.clone() }
    }

    pub fn suppressed(&self, stale_epoch: Option<u32>) -> Self {
        let suppress = match stale_epoch {
            Some(epoch) => Suppress::UntilEpochAfter(epoch),
            None => Suppress::UntilRecording,
        };
        Self { recording: None, suppress, ..self.clone() }
    }

    pub fn stopped(&self) -> Self {
        Self { recording: None, stopped: true, ..self.clone() }
    }

    pub fn with_saved(&self, seconds: u32) -> Self {
        Self { saved: self.waiting.then_some(seconds), ..self.clone() }
    }

    pub fn saved_while_waiting(&self) -> Option<u32> {
        self.saved.filter(|_| self.waiting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(phase: Phase, epoch: u32) -> Snapshot {
        Snapshot { phase, target: "Valorant".into(), epoch }
    }

    fn run(watch: AutosaveWatch, steps: &[Option<Snapshot>], armed: bool) -> (AutosaveWatch, Vec<Fire>) {
        steps.iter().fold((watch, Vec::new()), |(watch, mut fired), step| {
            let (next, fire) = watch.observe(step.as_ref(), armed);
            fired.extend(fire);
            (next, fired)
        })
    }

    fn closed() -> Vec<Option<Snapshot>> {
        vec![Some(snap(Phase::Recording, 1)), Some(snap(Phase::Waiting, 1))]
    }

    #[test]
    fn closing_the_app_fires_once() {
        let mut steps = closed();
        steps.push(Some(snap(Phase::Waiting, 1)));
        steps.push(Some(snap(Phase::Waiting, 1)));
        let (_, fired) = run(AutosaveWatch::default(), &steps, true);
        assert_eq!(fired, vec![Fire { target: "Valorant".into() }]);
    }

    #[test]
    fn a_brief_restart_before_waiting_still_fires() {
        let steps = [
            Some(snap(Phase::Recording, 1)),
            Some(snap(Phase::Transient, 1)),
            Some(snap(Phase::Waiting, 1)),
        ];
        assert_eq!(run(AutosaveWatch::default(), &steps, true).1.len(), 1);
    }

    #[test]
    fn reopening_and_closing_again_fires_again() {
        let mut steps = closed();
        steps.push(Some(snap(Phase::Recording, 2)));
        steps.push(Some(snap(Phase::Waiting, 2)));
        assert_eq!(run(AutosaveWatch::default(), &steps, true).1.len(), 2);
    }

    #[test]
    fn startup_while_the_app_is_not_running_does_not_fire() {
        let steps = [None, Some(snap(Phase::Transient, 0)), Some(snap(Phase::Waiting, 0)), Some(snap(Phase::Waiting, 0))];
        assert!(run(AutosaveWatch::default(), &steps, true).1.is_empty());
    }

    #[test]
    fn pause_and_resume_do_not_fire() {
        let steps = [
            Some(snap(Phase::Recording, 1)),
            Some(snap(Phase::Idle, 1)),
            Some(snap(Phase::Transient, 1)),
            Some(snap(Phase::Waiting, 1)),
        ];
        assert!(run(AutosaveWatch::default(), &steps, true).1.is_empty());
    }

    #[test]
    fn settings_restart_is_suppressed_until_recording_again() {
        let (watch, _) = run(AutosaveWatch::default(), &[Some(snap(Phase::Recording, 3))], true);
        let restarted = watch.suppressed(None);
        let steps = [None, Some(snap(Phase::Transient, 0)), Some(snap(Phase::Waiting, 0))];
        let (after, fired) = run(restarted, &steps, true);
        assert!(fired.is_empty());
        let (_, fired) = run(after, &closed(), true);
        assert_eq!(fired.len(), 1);
    }

    #[test]
    fn retarget_ignores_stale_recording_from_the_old_target() {
        let (watch, _) = run(AutosaveWatch::default(), &[Some(snap(Phase::Recording, 4))], true);
        let steps = [Some(snap(Phase::Recording, 4)), Some(snap(Phase::Waiting, 4))];
        let (after, fired) = run(watch.suppressed(Some(4)), &steps, true);
        assert!(fired.is_empty());
        let steps = [Some(snap(Phase::Recording, 5)), Some(snap(Phase::Waiting, 5))];
        assert_eq!(run(after, &steps, true).1.len(), 1);
    }

    #[test]
    fn quitting_never_fires() {
        let (watch, _) = run(AutosaveWatch::default(), &[Some(snap(Phase::Recording, 1))], true);
        let (_, fired) = run(watch.stopped(), &[Some(snap(Phase::Waiting, 1))], true);
        assert!(fired.is_empty());
    }

    #[test]
    fn monitor_target_or_switched_off_does_not_fire() {
        assert!(run(AutosaveWatch::default(), &closed(), false).1.is_empty());
    }

    #[test]
    fn a_new_recorder_with_a_lower_epoch_does_not_fire() {
        let steps = [Some(snap(Phase::Recording, 5)), Some(snap(Phase::Waiting, 1))];
        assert!(run(AutosaveWatch::default(), &steps, true).1.is_empty());
    }

    #[test]
    fn missing_recorder_clears_the_history() {
        let steps = [Some(snap(Phase::Recording, 1)), None, Some(snap(Phase::Waiting, 1))];
        assert!(run(AutosaveWatch::default(), &steps, true).1.is_empty());
    }

    #[test]
    fn fire_names_the_app_that_closed() {
        let steps = [
            Some(Snapshot { phase: Phase::Recording, target: "Rocket League".into(), epoch: 1 }),
            Some(Snapshot { phase: Phase::Waiting, target: String::new(), epoch: 1 }),
        ];
        assert_eq!(run(AutosaveWatch::default(), &steps, true).1, vec![Fire { target: "Rocket League".into() }]);
    }

    #[test]
    fn saved_length_lasts_for_the_waiting_period() {
        let (watch, _) = run(AutosaveWatch::default(), &closed(), true);
        let saved = watch.with_saved(300);
        assert_eq!(saved.saved_while_waiting(), Some(300));
        let (still, _) = saved.observe(Some(&snap(Phase::Waiting, 1)), true);
        assert_eq!(still.saved_while_waiting(), Some(300));
        let (reopened, _) = still.observe(Some(&snap(Phase::Recording, 2)), true);
        assert_eq!(reopened.saved_while_waiting(), None);
    }

    #[test]
    fn saved_length_is_ignored_when_not_waiting() {
        let (watch, _) = run(AutosaveWatch::default(), &[Some(snap(Phase::Recording, 1))], true);
        assert_eq!(watch.with_saved(300).saved_while_waiting(), None);
    }

    #[test]
    fn snapshot_maps_recorder_states() {
        let status = RecorderStatus {
            state: RecorderState::Starting,
            encoder_name: String::new(),
            hardware: true,
            fps: 60,
            delivered: 0,
            repeated: 0,
            dropped: 0,
            buffer_seconds_available: 0.0,
            recorded_seconds: 0.0,
            buffer_bytes: 0,
            epoch: 2,
            audio_tracks: Vec::new(),
            audio_error: None,
            audio_dropped: 0,
            target_label: "Valorant".into(),
            waiting: true,
        };
        assert_eq!(Snapshot::of(&status).phase, Phase::Waiting);
        let starting = RecorderStatus { waiting: false, ..status.clone() };
        assert_eq!(Snapshot::of(&starting).phase, Phase::Transient);
        let recording = RecorderStatus { state: RecorderState::Recording, waiting: false, ..status.clone() };
        assert_eq!(Snapshot::of(&recording), snap(Phase::Recording, 2));
        let paused = RecorderStatus { state: RecorderState::Paused, waiting: false, ..status };
        assert_eq!(Snapshot::of(&paused).phase, Phase::Idle);
    }
}
