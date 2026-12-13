mod clock;
mod error;
mod latest;
mod monitor;
mod pacer;
mod schedule;
mod session;
mod source;
mod stats;
mod targets;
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
pub use source::{CaptureSource, MonitorHandle, WindowHandle};
pub use stats::{PacerStats, PacerStatus};
pub use targets::{
    CaptureTarget, ICON_SIZE, IconBitmap, MonitorInfo, Resolved, WindowInfo, display_name,
    exe_matches, list_monitors, list_windows, monitor_name, resolve, target_label,
};
pub use timer::WaitableTimer;
