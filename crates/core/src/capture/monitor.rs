use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::{IInspectable, Interface};

use super::error::CaptureError;
use super::latest::LatestFrame;
use super::session::{
    SessionFeatures, configure_session, ensure_supported, init_winrt, item_for_source,
    request_borderless_access,
};
use super::source::CaptureSource;
use crate::gpu::{Device, GpuError, WinContext};

const PIXEL_FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const BUFFER_COUNT: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureOptions {
    pub cursor: bool,
    pub min_update_interval: Option<i64>,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            cursor: true,
            min_update_interval: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureStatus {
    Running,
    CaptureClosed,
    DeviceLost,
}

impl CaptureStatus {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => CaptureStatus::CaptureClosed,
            2 => CaptureStatus::DeviceLost,
            _ => CaptureStatus::Running,
        }
    }

    fn as_u8(self) -> u8 {
        match self {
            CaptureStatus::Running => 0,
            CaptureStatus::CaptureClosed => 1,
            CaptureStatus::DeviceLost => 2,
        }
    }
}

#[derive(Default)]
pub struct CaptureShared {
    latest: LatestFrame,
    status: AtomicU8,
    frames: AtomicU64,
    errors: AtomicU64,
    last_error: Mutex<Option<String>>,
    fault: Mutex<Option<GpuError>>,
}

impl CaptureShared {
    pub fn latest(&self) -> &LatestFrame {
        &self.latest
    }

    pub fn status(&self) -> CaptureStatus {
        CaptureStatus::from_u8(self.status.load(Ordering::Acquire))
    }

    pub fn frames_arrived(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    pub fn errors(&self) -> u64 {
        self.errors.load(Ordering::Relaxed)
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn take_fault(&self) -> Option<GpuError> {
        self.fault
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn set_status(&self, status: CaptureStatus) {
        let _ = self.status.compare_exchange(
            CaptureStatus::Running.as_u8(),
            status.as_u8(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    fn record_error(&self, err: GpuError) {
        self.errors.fetch_add(1, Ordering::Relaxed);
        *self
            .last_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(err.to_string());
        if err.is_device_lost() {
            *self.fault.lock().unwrap_or_else(PoisonError::into_inner) = Some(err);
            self.set_status(CaptureStatus::DeviceLost);
        }
    }
}

pub struct MonitorCapture {
    shared: Arc<CaptureShared>,
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    frame_token: i64,
    closed_token: i64,
    features: SessionFeatures,
    source: CaptureSource,
}

impl MonitorCapture {
    pub fn primary(device: Arc<Device>, options: CaptureOptions) -> Result<Self, CaptureError> {
        Self::open(device, CaptureSource::primary(), options)
    }

    pub fn open(
        device: Arc<Device>,
        source: CaptureSource,
        options: CaptureOptions,
    ) -> Result<Self, CaptureError> {
        init_winrt()?;
        ensure_supported()?;
        let borderless_access = request_borderless_access();
        let item = item_for_source(source)?;
        let size = item
            .Size()
            .map_err(CaptureError::os("GraphicsCaptureItem::Size"))?;
        let winrt = device.winrt_device()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt,
            PIXEL_FORMAT,
            BUFFER_COUNT,
            size,
        )
        .ctx("Direct3D11CaptureFramePool::CreateFreeThreaded")?;
        let session = pool
            .CreateCaptureSession(&item)
            .ctx("CreateCaptureSession")?;
        let mut features =
            configure_session(&session, options.cursor, options.min_update_interval)?;
        features.borderless_access = borderless_access;
        let shared = Arc::new(CaptureShared::default());
        let frame_token = pool
            .FrameArrived(&frame_handler(device, Arc::clone(&shared), size))
            .ctx("FrameArrived")?;
        let closed_token = item
            .Closed(&closed_handler(Arc::clone(&shared)))
            .map_err(CaptureError::os("GraphicsCaptureItem::Closed"))?;
        let capture = Self {
            shared,
            item,
            pool,
            session,
            frame_token,
            closed_token,
            features,
            source,
        };
        capture.session.StartCapture().ctx("StartCapture")?;
        Ok(capture)
    }

    pub fn shared(&self) -> &Arc<CaptureShared> {
        &self.shared
    }

    pub fn latest(&self) -> &LatestFrame {
        self.shared.latest()
    }

    pub fn status(&self) -> CaptureStatus {
        self.shared.status()
    }

    pub fn features(&self) -> SessionFeatures {
        self.features
    }

    pub fn poll_source(&self) -> CaptureStatus {
        if let CaptureSource::Window(window) = self.source
            && !unsafe { IsWindow(Some(window.hwnd())) }.as_bool()
        {
            self.shared.set_status(CaptureStatus::CaptureClosed);
        }
        self.shared.status()
    }
}

impl Drop for MonitorCapture {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.frame_token);
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

type PoolHandler = TypedEventHandler<Direct3D11CaptureFramePool, IInspectable>;

fn frame_handler(device: Arc<Device>, shared: Arc<CaptureShared>, size: SizeInt32) -> PoolHandler {
    let pool_size = Mutex::new(size);
    TypedEventHandler::new(
        move |pool: windows::core::Ref<Direct3D11CaptureFramePool>, _| {
            if let Some(pool) = pool.as_ref()
                && let Err(err) = on_frame(pool, &device, &shared, &pool_size)
            {
                shared.record_error(err);
            }
            Ok(())
        },
    )
}

fn closed_handler(
    shared: Arc<CaptureShared>,
) -> TypedEventHandler<GraphicsCaptureItem, IInspectable> {
    TypedEventHandler::new(move |_, _| {
        shared.set_status(CaptureStatus::CaptureClosed);
        Ok(())
    })
}

fn on_frame(
    pool: &Direct3D11CaptureFramePool,
    device: &Device,
    shared: &CaptureShared,
    pool_size: &Mutex<SizeInt32>,
) -> Result<(), GpuError> {
    let frame = match pool.TryGetNextFrame() {
        Ok(frame) => frame,
        Err(err) if err.code().is_ok() => return Ok(()),
        Err(err) => return Err(GpuError::from_windows("TryGetNextFrame", err)),
    };
    let content = frame.ContentSize().ctx("ContentSize")?;
    let time = frame
        .SystemRelativeTime()
        .ctx("SystemRelativeTime")?
        .duration;
    let texture = frame_texture(&frame)?;
    let stored = shared
        .latest()
        .store(device, &texture, size_tuple(content), time);
    drop(texture);
    frame.Close().ctx("Direct3D11CaptureFrame::Close")?;
    stored?;
    shared.frames.fetch_add(1, Ordering::Relaxed);
    recreate_if_resized(pool, device, pool_size, content)
}

fn frame_texture(
    frame: &windows::Graphics::Capture::Direct3D11CaptureFrame,
) -> Result<ID3D11Texture2D, GpuError> {
    let surface = frame.Surface().ctx("Direct3D11CaptureFrame::Surface")?;
    let access: IDirect3DDxgiInterfaceAccess = surface
        .cast()
        .ctx("IDirect3DSurface as IDirect3DDxgiInterfaceAccess")?;
    unsafe { access.GetInterface::<ID3D11Texture2D>() }
        .ctx("IDirect3DDxgiInterfaceAccess::GetInterface")
}

fn recreate_if_resized(
    pool: &Direct3D11CaptureFramePool,
    device: &Device,
    pool_size: &Mutex<SizeInt32>,
    content: SizeInt32,
) -> Result<(), GpuError> {
    let mut current = pool_size.lock().unwrap_or_else(PoisonError::into_inner);
    if *current == content || content.Width <= 0 || content.Height <= 0 {
        return Ok(());
    }
    let winrt = device.winrt_device()?;
    pool.Recreate(&winrt, PIXEL_FORMAT, BUFFER_COUNT, content)
        .ctx("Direct3D11CaptureFramePool::Recreate")?;
    *current = content;
    Ok(())
}

fn size_tuple(size: SizeInt32) -> (u32, u32) {
    (size.Width.max(0) as u32, size.Height.max(0) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_round_trips_through_u8() {
        for status in [
            CaptureStatus::Running,
            CaptureStatus::CaptureClosed,
            CaptureStatus::DeviceLost,
        ] {
            assert_eq!(CaptureStatus::from_u8(status.as_u8()), status);
        }
    }

    #[test]
    fn first_terminal_status_wins() {
        let shared = CaptureShared::default();
        shared.set_status(CaptureStatus::CaptureClosed);
        shared.set_status(CaptureStatus::DeviceLost);
        assert_eq!(shared.status(), CaptureStatus::CaptureClosed);
    }

    #[test]
    fn negative_sizes_clamp_to_zero() {
        assert_eq!(
            size_tuple(SizeInt32 {
                Width: -4,
                Height: 720
            }),
            (0, 720)
        );
    }
}
