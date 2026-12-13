use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, after, select};

use super::backoff::Backoff;
use super::error::RecorderError;
use super::pipeline::VideoPipeline;
use super::shared::Shared;
use super::status::StateEvent;
use super::target::{Lookup, TARGET_POLL, lookup, waiting_name};
use super::writer::WriterMsg;
use crate::capture::{CaptureSource, CaptureTarget};

const CLOSED_CHECK: Duration = Duration::from_millis(250);

pub type Reply = Sender<Result<(), String>>;
pub type Ready = Receiver<Result<(), RecorderError>>;

pub enum VideoCommand {
    Pause(Reply),
    Resume(Reply),
    Retarget(CaptureTarget, Reply),
    Stop,
}

enum Mode {
    Running(VideoPipeline),
    Paused,
    Waiting(Instant),
}

pub fn spawn(
    shared: Arc<Shared>,
    writer: Sender<WriterMsg>,
    commands: Receiver<VideoCommand>,
) -> Result<(JoinHandle<()>, Ready), RecorderError> {
    let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
    let thread = std::thread::Builder::new()
        .name("hindsight-video".into())
        .spawn(move || {
            let mut supervisor = Supervisor {
                shared,
                writer,
                commands,
                backoff: Backoff::default(),
            };
            match supervisor.start() {
                Ok(mode) => {
                    let _ = ready_tx.send(Ok(()));
                    supervisor.run(mode);
                }
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                }
            }
        })
        .map_err(RecorderError::spawn("video"))?;
    Ok((thread, ready_rx))
}

struct Supervisor {
    shared: Arc<Shared>,
    writer: Sender<WriterMsg>,
    commands: Receiver<VideoCommand>,
    backoff: Backoff,
}

impl Supervisor {
    fn run(&mut self, first: Mode) {
        let mut mode = Some(first);
        while let Some(current) = mode {
            mode = match current {
                Mode::Running(pipeline) => self.step_running(pipeline),
                Mode::Paused => self.step_paused(),
                Mode::Waiting(at) => self.step_waiting(at),
            };
        }
    }

    fn start(&mut self) -> Result<Mode, RecorderError> {
        match lookup(&self.shared.target()) {
            Lookup::Found { source, label } => {
                self.shared.set_target_label(label);
                Ok(Mode::Running(self.build(source)?))
            }
            Lookup::Missing { name } => Ok(self.wait_for_target(name)),
        }
    }

    fn wait_for_target(&mut self, name: String) -> Mode {
        if self.shared.state.snapshot().waiting_for() != Some(name.as_str()) {
            tracing::info!("waiting for {name} to open");
            self.shared.set_target_label(name.clone());
            self.shared.state.apply(StateEvent::TargetMissing(name));
        }
        Mode::Waiting(Instant::now() + TARGET_POLL)
    }

    fn build(&mut self, source: CaptureSource) -> Result<VideoPipeline, RecorderError> {
        let epoch = self.shared.epoch.load(Ordering::Acquire) + 1;
        let (pipeline, label) = VideoPipeline::build(&self.shared.config, source, epoch)?;
        tracing::info!("video pipeline up: epoch {epoch}, encoder {}", label.name);
        self.shared.epoch.store(epoch, Ordering::Release);
        self.shared.set_encoder(label);
        self.shared.state.apply(StateEvent::VideoRunning);
        Ok(pipeline)
    }

    fn step_running(&mut self, mut pipeline: VideoPipeline) -> Option<Mode> {
        let frames = pipeline.frames();
        select! {
            recv(self.commands) -> command => match command {
                Ok(VideoCommand::Pause(reply)) => {
                    self.teardown(pipeline);
                    self.shared.state.apply(StateEvent::Paused);
                    let _ = reply.send(Ok(()));
                    Some(Mode::Paused)
                }
                Ok(VideoCommand::Resume(reply)) => {
                    let _ = reply.send(Ok(()));
                    Some(Mode::Running(pipeline))
                }
                Ok(VideoCommand::Retarget(target, reply)) => {
                    self.teardown(pipeline);
                    Some(self.switch(target, &reply))
                }
                Ok(VideoCommand::Stop) | Err(_) => {
                    self.teardown(pipeline);
                    None
                }
            },
            recv(frames) -> frame => match frame {
                Ok(frame) => {
                    let counters = &self.shared.counters;
                    match pipeline.process(frame, &self.writer, counters) {
                        Ok(()) => {
                            counters.publish(&pipeline.pacer_stats());
                            Some(self.check_closed(pipeline))
                        }
                        Err(err) => Some(self.fail(pipeline, Some(err))),
                    }
                }
                Err(_) => Some(self.fail(pipeline, None)),
            },
            default(CLOSED_CHECK) => Some(self.check_closed(pipeline)),
        }
    }

    fn check_closed(&mut self, pipeline: VideoPipeline) -> Mode {
        if !pipeline.capture_closed() {
            return Mode::Running(pipeline);
        }
        self.teardown(pipeline);
        let target = self.shared.target();
        if matches!(target, CaptureTarget::Window { .. }) {
            return self.wait_for_target(waiting_name(&target));
        }
        let delay = self.backoff.next_delay();
        tracing::warn!("capture item closed; rebuilding in {delay:?}");
        self.shared.state.apply(StateEvent::VideoLost);
        Mode::Waiting(Instant::now() + delay)
    }

    fn step_paused(&mut self) -> Option<Mode> {
        match self.commands.recv() {
            Ok(VideoCommand::Resume(reply)) => {
                self.shared.state.apply(StateEvent::Resuming);
                match self.start() {
                    Ok(mode) => {
                        let _ = reply.send(Ok(()));
                        Some(mode)
                    }
                    Err(err) => {
                        let _ = reply.send(Err(err.to_string()));
                        Some(self.schedule_retry(&err))
                    }
                }
            }
            Ok(VideoCommand::Pause(reply)) => {
                let _ = reply.send(Ok(()));
                Some(Mode::Paused)
            }
            Ok(VideoCommand::Retarget(target, reply)) => {
                self.shared.set_target_label(waiting_name(&target));
                self.shared.set_target(target);
                let _ = reply.send(Ok(()));
                Some(Mode::Paused)
            }
            Ok(VideoCommand::Stop) | Err(_) => None,
        }
    }

    fn step_waiting(&mut self, at: Instant) -> Option<Mode> {
        let wait = at.saturating_duration_since(Instant::now());
        select! {
            recv(self.commands) -> command => match command {
                Ok(VideoCommand::Pause(reply)) => {
                    self.backoff.reset();
                    self.shared.state.apply(StateEvent::Paused);
                    let _ = reply.send(Ok(()));
                    Some(Mode::Paused)
                }
                Ok(VideoCommand::Resume(reply)) => {
                    let _ = reply.send(Ok(()));
                    Some(Mode::Waiting(at))
                }
                Ok(VideoCommand::Retarget(target, reply)) => Some(self.switch(target, &reply)),
                Ok(VideoCommand::Stop) | Err(_) => None,
            },
            recv(after(wait)) -> _ => Some(self.retry()),
        }
    }

    fn switch(&mut self, target: CaptureTarget, reply: &Reply) -> Mode {
        tracing::info!("switching capture target to {target:?}");
        self.shared.set_target(target);
        self.backoff.reset();
        match self.start() {
            Ok(mode) => {
                let _ = reply.send(Ok(()));
                mode
            }
            Err(err) => {
                let _ = reply.send(Err(err.to_string()));
                self.schedule_retry(&err)
            }
        }
    }

    fn retry(&mut self) -> Mode {
        match self.start() {
            Ok(mode) => {
                if matches!(mode, Mode::Running(_)) {
                    self.backoff.reset();
                }
                mode
            }
            Err(err) => self.schedule_retry(&err),
        }
    }

    fn schedule_retry(&mut self, err: &RecorderError) -> Mode {
        let delay = self.backoff.next_delay();
        tracing::warn!("video pipeline rebuild failed ({err}); next attempt in {delay:?}");
        self.shared.state.apply(StateEvent::VideoLost);
        Mode::Waiting(Instant::now() + delay)
    }

    fn fail(&mut self, pipeline: VideoPipeline, err: Option<RecorderError>) -> Mode {
        let pacer_error = self.teardown(pipeline);
        let reason = err
            .map(|e| e.to_string())
            .or(pacer_error)
            .unwrap_or_else(|| "pacer stopped".into());
        let delay = self.backoff.next_delay();
        tracing::warn!("video pipeline lost ({reason}); rebuilding in {delay:?}");
        self.shared.state.apply(StateEvent::VideoLost);
        Mode::Waiting(Instant::now() + delay)
    }

    fn teardown(&mut self, pipeline: VideoPipeline) -> Option<String> {
        let (stats, error) = pipeline.shutdown();
        self.shared.counters.retire(&stats);
        let _ = self.writer.send(WriterMsg::EndEpoch);
        error.map(|e| e.to_string())
    }
}
