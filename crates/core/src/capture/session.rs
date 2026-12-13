use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::TimeSpan;
use windows::Graphics::Capture::{
    GraphicsCaptureAccess, GraphicsCaptureAccessKind, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
use windows::Win32::Foundation::{HWND, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::HSTRING;

use super::error::CaptureError;
use super::source::CaptureSource;

const SESSION_TYPE: &str = "Windows.Graphics.Capture.GraphicsCaptureSession";
const ACCESS_TYPE: &str = "Windows.Graphics.Capture.GraphicsCaptureAccess";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionFeatures {
    pub border_disabled: bool,
    pub min_update_interval_set: bool,
    pub borderless_access: Option<bool>,
}

pub fn init_winrt() -> Result<(), CaptureError> {
    match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
        Ok(()) => Ok(()),
        Err(err) if err.code() == RPC_E_CHANGED_MODE => Ok(()),
        Err(err) => Err(CaptureError::Os {
            context: "RoInitialize",
            source: err,
        }),
    }
}

pub fn ensure_supported() -> Result<(), CaptureError> {
    match GraphicsCaptureSession::IsSupported() {
        Ok(true) => Ok(()),
        Ok(false) => Err(CaptureError::Unsupported),
        Err(err) => Err(CaptureError::Os {
            context: "GraphicsCaptureSession::IsSupported",
            source: err,
        }),
    }
}

pub fn item_for_monitor(monitor: HMONITOR) -> Result<GraphicsCaptureItem, CaptureError> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(CaptureError::os("IGraphicsCaptureItemInterop factory"))?;
    unsafe { interop.CreateForMonitor(monitor) }.map_err(CaptureError::os(
        "IGraphicsCaptureItemInterop::CreateForMonitor",
    ))
}

pub fn item_for_window(hwnd: HWND) -> Result<GraphicsCaptureItem, CaptureError> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(CaptureError::os("IGraphicsCaptureItemInterop factory"))?;
    unsafe { interop.CreateForWindow(hwnd) }.map_err(CaptureError::os(
        "IGraphicsCaptureItemInterop::CreateForWindow",
    ))
}

pub fn item_for_source(source: CaptureSource) -> Result<GraphicsCaptureItem, CaptureError> {
    match source {
        CaptureSource::Monitor(monitor) => item_for_monitor(monitor.hmonitor()),
        CaptureSource::Window(window) => item_for_window(window.hwnd()),
    }
}

pub fn request_borderless_access() -> Option<bool> {
    if !method_present(ACCESS_TYPE, "RequestAccessAsync") {
        return None;
    }
    let status = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
        .and_then(|operation| operation.join());
    Some(matches!(status, Ok(AppCapabilityAccessStatus::Allowed)))
}

pub fn configure_session(
    session: &GraphicsCaptureSession,
    cursor: bool,
    min_update_interval: Option<i64>,
) -> Result<SessionFeatures, CaptureError> {
    if property_present(SESSION_TYPE, "IsCursorCaptureEnabled") {
        session
            .SetIsCursorCaptureEnabled(cursor)
            .map_err(CaptureError::os("SetIsCursorCaptureEnabled"))?;
    }
    let border_disabled = property_present(SESSION_TYPE, "IsBorderRequired")
        && session.SetIsBorderRequired(false).is_ok();
    let min_update_interval_set = match min_update_interval {
        Some(duration) if property_present(SESSION_TYPE, "MinUpdateInterval") => {
            session.SetMinUpdateInterval(TimeSpan { duration }).is_ok()
        }
        _ => false,
    };
    Ok(SessionFeatures {
        border_disabled,
        min_update_interval_set,
        borderless_access: None,
    })
}

fn property_present(type_name: &str, property: &str) -> bool {
    ApiInformation::IsPropertyPresent(&HSTRING::from(type_name), &HSTRING::from(property))
        .unwrap_or(false)
}

fn method_present(type_name: &str, method: &str) -> bool {
    ApiInformation::IsMethodPresent(&HSTRING::from(type_name), &HSTRING::from(method))
        .unwrap_or(false)
}
