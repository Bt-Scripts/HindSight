use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossbeam_channel::{Sender, TrySendError};

use super::clock::QpcClock;
use super::error::CaptureError;
use super::monitor::{CaptureStatus, MonitorCapture};
use super::pacer::{PacedFrame, PacerConfig, PacerShared};
use super::schedule::{FrameChoice, FrameGrid, choose_frame, plan_tick, wake_time};
use super::stats::PacerStatus;
use super::timer::WaitableTimer;
use crate::gpu::{Converter, Device, GpuError, Nv12Texture};

enum Fresh {
    Converted(u64, Nv12Texture),
    PoolExhausted,
}

pub struct Ticker {
    capture: MonitorCapture,
    converter: Converter,
    device: Arc<Device>,
    timer: WaitableTimer,
    clock: QpcClock,
    grid: FrameGrid,
    grace: i64,
    next_slot: u64,
    last: Option<Nv12Texture>,
    sent_seq: Option<u64>,
    frames: Sender<PacedFrame>,
    shared: Arc<PacerShared>,
}

impl Ticker {
    pub fn new(
        config: &PacerConfig,
        shared: Arc<PacerShared>,
        frames: Sender<PacedFrame>,
    ) -> Result<Self, CaptureError> {
        let device = Arc::clone(&config.device);
        let capture = MonitorCapture::open(Arc::clone(&device), config.target, config.capture)?;
        let _ = shared.capture.set(Arc::clone(capture.shared()));
        let _ = shared.features.set(capture.features());
        let converter = Converter::new(Arc::clone(&device), config.converter_config())?;
        let timer = WaitableTimer::new()?;
        let clock = QpcClock::new()?;
        let probe = FrameGrid::new(0, config.fps);
        let grid = FrameGrid::new(clock.now()? + probe.period(), config.fps);
        Ok(Self {
            capture,
            converter,
            device,
            timer,
            clock,
            grace: grid.period() / 2,
            grid,
            next_slot: 0,
            last: None,
            sent_seq: None,
            frames,
            shared,
        })
    }

    pub fn run(&mut self, stop: &AtomicBool) -> Result<(), CaptureError> {
        while !stop.load(Ordering::Acquire) {
            self.wait_for_slot()?;
            let now = self.clock.now()?;
            let plan = plan_tick(&self.grid, self.next_slot, now, self.grace);
            self.next_slot = plan.slot + 1;
            self.shared.counters.record_plan(&plan);
            self.check_capture()?;
            if !self.emit(self.grid.slot_time(plan.slot))? {
                break;
            }
        }
        Ok(())
    }

    fn wait_for_slot(&self) -> Result<(), CaptureError> {
        let deadline = wake_time(&self.grid, self.next_slot, self.grace);
        loop {
            let now = self.clock.now()?;
            if now >= deadline {
                return Ok(());
            }
            self.timer.sleep_100ns(deadline - now)?;
        }
    }

    fn check_capture(&self) -> Result<(), CaptureError> {
        match self.capture.poll_source() {
            CaptureStatus::Running => Ok(()),
            CaptureStatus::CaptureClosed => {
                self.shared.counters.set_status(PacerStatus::CaptureClosed);
                Ok(())
            }
            CaptureStatus::DeviceLost => Err(self.capture_fault()),
        }
    }

    fn capture_fault(&self) -> CaptureError {
        if let Some(fault) = self.capture.shared().take_fault() {
            return fault.into();
        }
        match self.device.check_lost("capture frame copy") {
            Err(lost) => lost.into(),
            Ok(()) => CaptureError::CaptureClosed,
        }
    }

    fn emit(&mut self, pts: i64) -> Result<bool, CaptureError> {
        if self.frames.is_full() {
            self.shared.counters.record_dropped();
            return Ok(true);
        }
        match self.convert_fresh()? {
            Some(Fresh::Converted(seq, texture)) => {
                self.sent_seq = Some(seq);
                self.last = Some(texture.clone());
                Ok(self.send(texture, pts, false))
            }
            Some(Fresh::PoolExhausted) => {
                self.shared.counters.record_pool_exhausted();
                Ok(true)
            }
            None => match self.last.clone() {
                Some(texture) => Ok(self.send(texture, pts, true)),
                None => Ok(true),
            },
        }
    }

    fn convert_fresh(&mut self) -> Result<Option<Fresh>, GpuError> {
        let sent_seq = self.sent_seq;
        let has_previous = self.last.is_some();
        let converter = &mut self.converter;
        self.capture.latest().with_latest(|view| {
            let Some(view) = view else {
                return Ok(None);
            };
            if choose_frame(Some(view.seq), sent_seq, has_previous) != FrameChoice::Fresh {
                return Ok(None);
            }
            Ok(Some(
                match converter.convert(view.texture, view.content)? {
                    Some(texture) => Fresh::Converted(view.seq, texture),
                    None => Fresh::PoolExhausted,
                },
            ))
        })
    }

    fn send(&self, texture: Nv12Texture, pts: i64, repeated: bool) -> bool {
        let frame = PacedFrame {
            texture,
            pts,
            repeated,
        };
        match self.frames.try_send(frame) {
            Ok(()) => {
                self.shared.counters.record_delivered(repeated);
                true
            }
            Err(TrySendError::Full(_)) => {
                self.shared.counters.record_dropped();
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }
}
