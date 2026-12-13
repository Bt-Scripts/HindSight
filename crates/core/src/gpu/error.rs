use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR,
};
use windows::core::HRESULT;

#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    #[error("graphics device lost during {context}: {source}")]
    DeviceLost {
        context: &'static str,
        source: windows::core::Error,
    },
    #[error("{context} failed: {source}")]
    Windows {
        context: &'static str,
        source: windows::core::Error,
    },
    #[error("{0} returned no object")]
    Missing(&'static str),
    #[error("invalid output size {width}x{height}")]
    InvalidSize { width: u32, height: u32 },
    #[error("invalid configuration: {0}")]
    InvalidConfig(&'static str),
    #[error("video processor does not support {0}")]
    Unsupported(&'static str),
}

impl GpuError {
    pub fn is_device_lost(&self) -> bool {
        matches!(self, GpuError::DeviceLost { .. })
    }

    pub fn from_windows(context: &'static str, source: windows::core::Error) -> Self {
        if is_device_lost_code(source.code()) {
            GpuError::DeviceLost { context, source }
        } else {
            GpuError::Windows { context, source }
        }
    }
}

pub fn is_device_lost_code(code: HRESULT) -> bool {
    [
        DXGI_ERROR_DEVICE_REMOVED,
        DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DEVICE_HUNG,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    ]
    .contains(&code)
}

pub trait WinContext<T> {
    fn ctx(self, context: &'static str) -> Result<T, GpuError>;
}

impl<T> WinContext<T> for windows::core::Result<T> {
    fn ctx(self, context: &'static str) -> Result<T, GpuError> {
        self.map_err(|source| GpuError::from_windows(context, source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::E_FAIL;

    #[test]
    fn removed_and_reset_map_to_device_lost() {
        for code in [DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET] {
            let err = GpuError::from_windows("test", windows::core::Error::from_hresult(code));
            assert!(err.is_device_lost());
        }
    }

    #[test]
    fn other_codes_stay_generic() {
        let err = GpuError::from_windows("test", windows::core::Error::from_hresult(E_FAIL));
        assert!(!err.is_device_lost());
    }
}
