mod clock;
mod error;
mod latest;
mod monitor;
mod pacer;
mod schedule;
mod session;
mod stats;
mod ticker;
mod timer;

pub use clock::{QpcClock, TICKS_PER_SECOND, qpc_to_100ns};
pub use error::CaptureError;
pub use latest::{FrameView, LatestFrame};
pub use monitor::{CaptureOptions, CaptureShared, CaptureStatus, MonitorCapture};
pub use pacer::{
    DEFAULT_CHANNEL_CAPACITY, PacedFrame, Pacer, PacerConfig, PacerHandle, PacerShared,
};
pub use schedule::{FrameChoice, FrameGrid, TickPlan, choose_frame, plan_tick, wake_time};
pub use session::{SessionFeatures, init_winrt};
pub use stats::{PacerStats, PacerStatus};
pub use timer::WaitableTimer;
