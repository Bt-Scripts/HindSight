use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use crate::gpu::{Device, GpuError, create_texture, texture_desc};

pub struct FrameView<'a> {
    pub texture: &'a ID3D11Texture2D,
    pub content: (u32, u32),
    pub time: i64,
    pub seq: u64,
}

#[derive(Default)]
struct SlotState {
    texture: Option<ID3D11Texture2D>,
    size: (u32, u32),
    content: (u32, u32),
    time: i64,
    seq: u64,
}

#[derive(Default)]
pub struct LatestFrame {
    state: Mutex<SlotState>,
}

impl LatestFrame {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn store(
        &self,
        device: &Device,
        surface: &ID3D11Texture2D,
        content: (u32, u32),
        time: i64,
    ) -> Result<(), GpuError> {
        let desc = texture_desc(surface);
        let size = (desc.Width, desc.Height);
        let mut state = self.lock();
        let _device_lock = device.lock();
        if state.texture.is_none() || state.size != size {
            state.texture = Some(create_texture(device.d3d_device(), &slot_desc(&desc))?);
            state.size = size;
        }
        if let Some(texture) = &state.texture {
            unsafe { device.context().CopyResource(texture, surface) };
        }
        state.content = content;
        state.time = time;
        state.seq += 1;
        Ok(())
    }

    pub fn with_latest<R>(&self, f: impl FnOnce(Option<FrameView<'_>>) -> R) -> R {
        let state = self.lock();
        let view = state.texture.as_ref().map(|texture| FrameView {
            texture,
            content: state.content,
            time: state.time,
            seq: state.seq,
        });
        f(view)
    }

    pub fn latest_seq(&self) -> Option<u64> {
        let state = self.lock();
        state.texture.as_ref().map(|_| state.seq)
    }

    fn lock(&self) -> MutexGuard<'_, SlotState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn slot_desc(surface: &D3D11_TEXTURE2D_DESC) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: surface.Width,
        Height: surface.Height,
        MipLevels: 1,
        ArraySize: 1,
        Format: surface.Format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32 | D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_slot_has_no_frame() {
        let latest = LatestFrame::new();
        assert_eq!(latest.latest_seq(), None);
        assert!(latest.with_latest(|view| view.is_none()));
    }
}
