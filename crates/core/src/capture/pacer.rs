use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender, bounded};

use super::clock::TICKS_PER_SECOND;
use super::error::CaptureError;
use super::monitor::{CaptureOptions, CaptureShared};
use super::session::SessionFeatures;
use super::source::CaptureSource;
use super::stats::{PacerCounters, PacerStats, PacerStatus};
use super::ticker::Ticker;
use crate::gpu::{
    ConverterConfig, DEFAULT_FPS, DEFAULT_OUTPUT_HEIGHT, DEFAULT_OUTPUT_WIDTH, DEFAULT_POOL_SIZE,
    Device, Nv12Texture,
};

pub const DEFAULT_CHANNEL_CAPACITY: usize = 4;
const MAX_FPS: u32 = 240;

pub struct PacedFrame {
    pub texture: Nv12Texture,
    pub pts: i64,
    pub repeated: bool,
}

#[derive(Clone)]
pub struct PacerConfig {
    pub device: Arc<Device>,
    pub fps: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub pool_size: usize,
    pub channel_capacity: usize,
    pub capture: CaptureOptions,
    pub target: CaptureSource,
}

impl PacerConfig {
    pub fn new(device: Arc<Device>) -> Self {
        Self {
            device,
            fps: DEFAULT_FPS,
            output_width: DEFAULT_OUTPUT_WIDTH,
            output_height: DEFAULT_OUTPUT_HEIGHT,
            pool_size: DEFAULT_POOL_SIZE,
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
            capture: CaptureOptions {
                cursor: true,
                min_update_interval: Some(half_period(DEFAULT_FPS)),
            },
            target: CaptureSource::primary(),
        }
    }

    pub fn with_fps(mut self, fps: u32) -> Self {
        self.fps = fps;
        self.capture.min_update_interval = Some(half_period(fps));
        self
    }

    pub fn with_target(mut self, target: CaptureSource) -> Self {
        self.target = target;
        self
    }

    pub fn converter_config(&self) -> ConverterConfig {
        ConverterConfig {
            width: self.output_width,
            height: self.output_height,
            pool_size: self.pool_size,
            fps: self.fps,
        }
    }

    pub fn validate(&self) -> Result<(), CaptureError> {
        if self.fps == 0 || self.fps > MAX_FPS {
            return Err(CaptureError::InvalidConfig("fps must be between 1 and 240"));
        }
        if self.channel_capacity == 0 {
            return Err(CaptureError::InvalidConfig(
                "channel_capacity must be at least 1",
            ));
        }
        self.converter_config().validate()?;
        Ok(())
    }
}

fn half_period(fps: u32) -> i64 {
    TICKS_PER_SECOND / i64::from(fps.max(1)) / 2
}

#[derive(Default)]
pub struct PacerShared {
    pub(crate) counters: PacerCounters,
    pub(crate) capture: OnceLock<Arc<CaptureShared>>,
    pub(crate) features: OnceLock<SessionFeatures>,
}

impl PacerShared {
    pub fn stats(&self) -> PacerStats {
        let (captured, errors) = self
            .capture
            .get()
            .map_or((0, 0), |c| (c.frames_arrived(), c.errors()));
        self.counters.snapshot(captured, errors)
    }

    pub fn last_capture_error(&self) -> Option<String> {
        self.capture.get().and_then(|c| c.last_error())
    }
}

pub struct Pacer;

impl Pacer {
    pub fn start(config: PacerConfig) -> Result<(PacerHandle, Receiver<PacedFrame>), CaptureError> {
        config.validate()?;
        let (frame_tx, frame_rx) = bounded(config.channel_capacity);
        let (ready_tx, ready_rx) = bounded(1);
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(PacerShared::default());
        let thread = {
            let stop = Arc::clone(&stop);
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("hindsight-pacer".into())
                .spawn(move || run_thread(config, shared, stop, frame_tx, ready_tx))
                .map_err(CaptureError::Spawn)?
        };
        let mut handle = PacerHandle {
            stop,
            shared,
            thread: Some(thread),
        };
        match ready_rx.recv() {
            Ok(Ok(())) => Ok((handle, frame_rx)),
            Ok(Err(err)) => {
                handle.join_thread()?;
                Err(err)
            }
            Err(_) => Err(handle
                .join_thread()
                .err()
                .unwrap_or(CaptureError::StartupLost)),
        }
    }
}

pub struct PacerHandle {
    stop: Arc<AtomicBool>,
    shared: Arc<PacerShared>,
    thread: Option<JoinHandle<Result<(), CaptureError>>>,
}

impl PacerHandle {
    pub fn stats(&self) -> PacerStats {
        self.shared.stats()
    }

    pub fn status(&self) -> PacerStatus {
        self.shared.counters.status()
    }

    pub fn last_capture_error(&self) -> Option<String> {
        self.shared.last_capture_error()
    }

    pub fn session_features(&self) -> Option<SessionFeatures> {
        self.shared.features.get().copied()
    }

    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn stop(mut self) -> Result<(), CaptureError> {
        self.stop.store(true, Ordering::Release);
        self.join_thread()
    }

    fn join_thread(&mut self) -> Result<(), CaptureError> {
        match self.thread.take() {
            Some(thread) => thread.join().map_err(|_| CaptureError::Panicked)?,
            None => Ok(()),
        }
    }
}

impl Drop for PacerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.join_thread();
    }
}

type Ready = Sender<Result<(), CaptureError>>;

fn run_thread(
    config: PacerConfig,
    shared: Arc<PacerShared>,
    stop: Arc<AtomicBool>,
    frames: Sender<PacedFrame>,
    ready: Ready,
) -> Result<(), CaptureError> {
    let mut ticker = match Ticker::new(&config, Arc::clone(&shared), frames) {
        Ok(ticker) => ticker,
        Err(err) => {
            shared.counters.set_status(PacerStatus::Failed);
            let _ = ready.send(Err(err));
            return Ok(());
        }
    };
    shared.counters.set_status(PacerStatus::Running);
    let _ = ready.send(Ok(()));
    let result = ticker.run(&stop);
    shared
        .counters
        .set_status(final_status(&result, shared.counters.status()));
    result
}

fn final_status(result: &Result<(), CaptureError>, current: PacerStatus) -> PacerStatus {
    match result {
        Ok(()) if current == PacerStatus::CaptureClosed => PacerStatus::CaptureClosed,
        Ok(()) => PacerStatus::Stopped,
        Err(err) if err.is_device_lost() => PacerStatus::DeviceLost,
        Err(_) => PacerStatus::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::GpuError;
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_RESET;

    #[test]
    fn half_period_matches_fps() {
        assert_eq!(half_period(60), 83_333);
        assert_eq!(half_period(30), 166_666);
        assert_eq!(half_period(0), TICKS_PER_SECOND / 2);
    }

    #[test]
    fn final_status_reflects_outcome() {
        assert_eq!(
            final_status(&Ok(()), PacerStatus::Running),
            PacerStatus::Stopped
        );
        assert_eq!(
            final_status(&Ok(()), PacerStatus::CaptureClosed),
            PacerStatus::CaptureClosed
        );
        let lost = CaptureError::from(GpuError::from_windows(
            "blt",
            windows::core::Error::from_hresult(DXGI_ERROR_DEVICE_RESET),
        ));
        assert_eq!(
            final_status(&Err(lost), PacerStatus::Running),
            PacerStatus::DeviceLost
        );
        assert_eq!(
            final_status(&Err(CaptureError::Panicked), PacerStatus::Running),
            PacerStatus::Failed
        );
    }
}
