mod api;
mod config;
mod encoder;
mod library;
mod registry;
mod session;
mod status;
mod structs;

#[cfg(test)]
mod hardware_tests;

use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::Interface;

use super::error::{EncodeError, WinContext};

pub use encoder::NvencEncoder;

pub const NVIDIA_VENDOR_ID: u32 = 0x10de;

pub fn is_nvidia_adapter(device: &ID3D11Device) -> bool {
    match adapter_vendor_id(device) {
        Ok(vendor) => vendor == NVIDIA_VENDOR_ID,
        Err(err) => {
            tracing::debug!("cannot read the adapter vendor: {err}");
            false
        }
    }
}

fn adapter_vendor_id(device: &ID3D11Device) -> Result<u32, EncodeError> {
    let dxgi = device.cast::<IDXGIDevice>().ctx("query IDXGIDevice")?;
    let adapter = unsafe { dxgi.GetAdapter() }.ctx("IDXGIDevice::GetAdapter")?;
    let desc = unsafe { adapter.GetDesc() }.ctx("IDXGIAdapter::GetDesc")?;
    Ok(desc.VendorId)
}
