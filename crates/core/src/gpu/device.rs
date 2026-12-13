use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::{HMODULE, HWND, LUID, POINT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
};
use windows::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::core::Interface;

use super::error::{GpuError, WinContext};

const FEATURE_LEVELS: [D3D_FEATURE_LEVEL; 4] = [
    D3D_FEATURE_LEVEL_11_1,
    D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_10_0,
];

pub struct Device {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    multithread: ID3D11Multithread,
    adapter: IDXGIAdapter1,
    luid: LUID,
}

pub struct DeviceLock<'a> {
    multithread: &'a ID3D11Multithread,
}

impl Drop for DeviceLock<'_> {
    fn drop(&mut self) {
        unsafe { self.multithread.Leave() };
    }
}

impl Device {
    pub fn for_primary_monitor() -> Result<Self, GpuError> {
        Self::for_monitor(primary_monitor())
    }

    pub fn for_monitor(monitor: HMONITOR) -> Result<Self, GpuError> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ctx("CreateDXGIFactory1")?;
        let adapter = match find_adapter(&factory, monitor)? {
            Some(adapter) => adapter,
            None => fallback_adapter(&factory)?,
        };
        Self::on_adapter(adapter)
    }

    pub fn for_window(hwnd: HWND) -> Result<Self, GpuError> {
        Self::for_monitor(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
    }

    pub fn on_adapter(adapter: IDXGIAdapter1) -> Result<Self, GpuError> {
        let (device, context) = create_device(&adapter)?;
        let multithread = query_multithread(&device, &context)?;
        let _ = unsafe { multithread.SetMultithreadProtected(true) };
        let luid = unsafe { adapter.GetDesc1() }
            .ctx("IDXGIAdapter1::GetDesc1")?
            .AdapterLuid;
        Ok(Self {
            device,
            context,
            multithread,
            adapter,
            luid,
        })
    }

    pub fn d3d_device(&self) -> &ID3D11Device {
        &self.device
    }

    pub fn context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    pub fn adapter(&self) -> &IDXGIAdapter1 {
        &self.adapter
    }

    pub fn adapter_luid(&self) -> LUID {
        self.luid
    }

    pub fn adapter_luid_u64(&self) -> u64 {
        luid_to_u64(self.luid)
    }

    pub fn lock(&self) -> DeviceLock<'_> {
        unsafe { self.multithread.Enter() };
        DeviceLock {
            multithread: &self.multithread,
        }
    }

    pub fn winrt_device(&self) -> Result<IDirect3DDevice, GpuError> {
        let dxgi: IDXGIDevice = self.device.cast().ctx("ID3D11Device as IDXGIDevice")?;
        let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .ctx("CreateDirect3D11DeviceFromDXGIDevice")?;
        inspectable.cast().ctx("IInspectable as IDirect3DDevice")
    }

    pub fn check_lost(&self, context: &'static str) -> Result<(), GpuError> {
        match unsafe { self.device.GetDeviceRemovedReason() } {
            Ok(()) => Ok(()),
            Err(source) => Err(GpuError::DeviceLost { context, source }),
        }
    }

    pub fn classify(&self, err: GpuError) -> GpuError {
        if err.is_device_lost() {
            return err;
        }
        match self.check_lost("device check after failure") {
            Ok(()) => err,
            Err(lost) => lost,
        }
    }
}

pub fn luid_to_u64(luid: LUID) -> u64 {
    ((luid.HighPart as u32 as u64) << 32) | u64::from(luid.LowPart)
}

pub fn primary_monitor() -> HMONITOR {
    unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
}

fn create_device(adapter: &IDXGIAdapter1) -> Result<(ID3D11Device, ID3D11DeviceContext), GpuError> {
    let mut device = None;
    let mut context = None;
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&FEATURE_LEVELS),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }
    .ctx("D3D11CreateDevice")?;
    let device = device.ok_or(GpuError::Missing("D3D11CreateDevice device"))?;
    let context = context.ok_or(GpuError::Missing("D3D11CreateDevice context"))?;
    Ok((device, context))
}

fn query_multithread(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
) -> Result<ID3D11Multithread, GpuError> {
    match context.cast::<ID3D11Multithread>() {
        Ok(mt) => Ok(mt),
        Err(_) => device.cast().ctx("ID3D11Device as ID3D11Multithread"),
    }
}

fn adapters(factory: &IDXGIFactory1) -> Result<Vec<IDXGIAdapter1>, GpuError> {
    let mut found = Vec::new();
    loop {
        match unsafe { factory.EnumAdapters1(found.len() as u32) } {
            Ok(adapter) => found.push(adapter),
            Err(err) if err.code() == DXGI_ERROR_NOT_FOUND => return Ok(found),
            Err(err) => return Err(GpuError::from_windows("EnumAdapters1", err)),
        }
    }
}

fn find_adapter(
    factory: &IDXGIFactory1,
    monitor: HMONITOR,
) -> Result<Option<IDXGIAdapter1>, GpuError> {
    Ok(adapters(factory)?
        .into_iter()
        .find(|adapter| adapter_drives(adapter, monitor)))
}

fn fallback_adapter(factory: &IDXGIFactory1) -> Result<IDXGIAdapter1, GpuError> {
    if let Some(adapter) = find_adapter(factory, primary_monitor())? {
        return Ok(adapter);
    }
    adapters(factory)?
        .into_iter()
        .next()
        .ok_or(GpuError::Missing("EnumAdapters1"))
}

fn adapter_drives(adapter: &IDXGIAdapter1, monitor: HMONITOR) -> bool {
    (0..)
        .map_while(|i| unsafe { adapter.EnumOutputs(i) }.ok())
        .any(|output| unsafe { output.GetDesc() }.is_ok_and(|desc| desc.Monitor == monitor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luid_packs_high_and_low_parts() {
        let luid = LUID {
            LowPart: 0x1234_5678,
            HighPart: 0x0000_00ab,
        };
        assert_eq!(luid_to_u64(luid), 0x0000_00ab_1234_5678);
    }

    #[test]
    fn luid_negative_high_part_keeps_bits() {
        let luid = LUID {
            LowPart: 1,
            HighPart: -1,
        };
        assert_eq!(luid_to_u64(luid), 0xffff_ffff_0000_0001);
    }
}
