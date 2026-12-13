use thiserror::Error;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR,
};
use windows::Win32::Media::MediaFoundation::MF_E_HW_MFT_FAILED_START_STREAMING;
use windows::core::HRESULT;

const D3DDDIERR_DEVICEREMOVED: HRESULT = HRESULT(0x8876_0870_u32 as i32);

const DEVICE_LOST_CODES: [HRESULT; 6] = [
    DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DEVICE_HUNG,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    D3DDDIERR_DEVICEREMOVED,
    MF_E_HW_MFT_FAILED_START_STREAMING,
];

#[derive(Debug, Error)]
pub enum EncodeError {
    #[error("invalid encoder settings: {0}")]
    InvalidSettings(String),
    #[error("input texture does not match the encoder: {0}")]
    InvalidInput(String),
    #[error("no usable H.264 encoder: {0}")]
    NoEncoder(String),
    #[error("encoder unsupported: {0}")]
    Unsupported(String),
    #[error("graphics device lost during {context} (HRESULT {code:#010x})")]
    DeviceLost { context: &'static str, code: u32 },
    #[error("{context} failed: {source}")]
    Platform {
        context: &'static str,
        #[source]
        source: windows::core::Error,
    },
    #[error("NVENC {context} failed: {name} (status {status}){detail}")]
    Nvenc {
        context: &'static str,
        status: u32,
        name: &'static str,
        detail: String,
    },
    #[error("encoder timed out while {0}")]
    Timeout(&'static str),
    #[error("encoder produced no IDR frame during the start-up check")]
    SmokeTestFailed,
}

impl EncodeError {
    pub fn is_device_lost(&self) -> bool {
        matches!(self, Self::DeviceLost { .. })
    }

    pub(crate) fn from_hresult(context: &'static str, code: HRESULT) -> Self {
        Self::from_windows(context, windows::core::Error::from_hresult(code))
    }

    pub(crate) fn from_windows(context: &'static str, source: windows::core::Error) -> Self {
        let code = source.code();
        if is_device_lost_code(code) {
            return Self::DeviceLost {
                context,
                code: code.0 as u32,
            };
        }
        Self::Platform { context, source }
    }
}

pub(crate) fn is_device_lost_code(code: HRESULT) -> bool {
    DEVICE_LOST_CODES.contains(&code)
}

pub(crate) trait WinContext<T> {
    fn ctx(self, context: &'static str) -> Result<T, EncodeError>;
}

impl<T> WinContext<T> for windows::core::Result<T> {
    fn ctx(self, context: &'static str) -> Result<T, EncodeError> {
        self.map_err(|source| EncodeError::from_windows(context, source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG};

    #[test]
    fn device_removed_maps_to_device_lost() {
        let err = EncodeError::from_hresult("encode", DXGI_ERROR_DEVICE_REMOVED);
        assert!(err.is_device_lost());
        assert!(matches!(
            err,
            EncodeError::DeviceLost {
                code: 0x887A_0005,
                ..
            }
        ));
    }

    #[test]
    fn every_device_lost_code_is_recognised() {
        for code in DEVICE_LOST_CODES {
            assert!(EncodeError::from_hresult("x", code).is_device_lost());
        }
    }

    #[test]
    fn hw_mft_start_failure_is_device_lost() {
        let err = EncodeError::from_hresult("start", MF_E_HW_MFT_FAILED_START_STREAMING);
        assert!(err.is_device_lost());
    }

    #[test]
    fn ordinary_failures_stay_platform_errors() {
        for code in [E_FAIL, E_INVALIDARG] {
            let err = EncodeError::from_hresult("set type", code);
            assert!(!err.is_device_lost());
            assert!(matches!(
                err,
                EncodeError::Platform {
                    context: "set type",
                    ..
                }
            ));
        }
    }

    #[test]
    fn context_trait_wraps_windows_results() {
        let failed: windows::core::Result<()> = Err(windows::core::Error::from_hresult(E_FAIL));
        let err = failed.ctx("process input");
        assert!(matches!(
            err,
            Err(EncodeError::Platform {
                context: "process input",
                ..
            })
        ));
        let ok: windows::core::Result<u8> = Ok(3);
        assert!(matches!(ok.ctx("noop"), Ok(3)));
    }

    #[test]
    fn device_lost_message_names_context_and_code() {
        let err = EncodeError::from_hresult("process output", DXGI_ERROR_DEVICE_HUNG);
        assert_eq!(
            err.to_string(),
            "graphics device lost during process output (HRESULT 0x887a0006)"
        );
    }
}
