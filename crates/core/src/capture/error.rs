use crate::gpu::GpuError;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error(transparent)]
    Gpu(#[from] GpuError),
    #[error("{context} failed: {source}")]
    Os {
        context: &'static str,
        source: windows::core::Error,
    },
    #[error("windows graphics capture is not supported on this system")]
    Unsupported,
    #[error("capture item was closed")]
    CaptureClosed,
    #[error("invalid pacer configuration: {0}")]
    InvalidConfig(&'static str),
    #[error("failed to spawn pacer thread: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("pacer thread stopped before reporting startup")]
    StartupLost,
    #[error("pacer thread panicked")]
    Panicked,
}

impl CaptureError {
    pub fn is_device_lost(&self) -> bool {
        matches!(self, CaptureError::Gpu(err) if err.is_device_lost())
    }

    pub fn os(context: &'static str) -> impl FnOnce(windows::core::Error) -> CaptureError {
        move |source| CaptureError::Os { context, source }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED;

    #[test]
    fn device_lost_is_visible_through_capture_error() {
        let gpu = GpuError::from_windows(
            "blt",
            windows::core::Error::from_hresult(DXGI_ERROR_DEVICE_REMOVED),
        );
        assert!(CaptureError::from(gpu).is_device_lost());
        assert!(!CaptureError::CaptureClosed.is_device_lost());
    }
}
