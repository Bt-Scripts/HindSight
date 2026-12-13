use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFSample, MFCreateDXGISurfaceBuffer, MFCreateSample,
};
use windows::core::Interface;

use super::error::{EncodeError, WinContext};
use super::settings::{EncoderSettings, nv12_frame_bytes};

pub const BLACK_LUMA: u8 = 16;
pub const NEUTRAL_CHROMA: u8 = 128;

pub fn nv12_desc(
    settings: &EncoderSettings,
    usage: D3D11_USAGE,
    bind: u32,
    cpu: u32,
) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: settings.width,
        Height: settings.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: usage,
        BindFlags: bind,
        CPUAccessFlags: cpu,
        MiscFlags: 0,
    }
}

pub fn check_texture(
    texture: &ID3D11Texture2D,
    settings: &EncoderSettings,
) -> Result<(), EncodeError> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    if desc.Format != DXGI_FORMAT_NV12 {
        return Err(EncodeError::InvalidInput(format!(
            "format {:?} is not NV12",
            desc.Format
        )));
    }
    if desc.Width != settings.width || desc.Height != settings.height {
        return Err(EncodeError::InvalidInput(format!(
            "texture is {}x{}, encoder expects {}x{}",
            desc.Width, desc.Height, settings.width, settings.height
        )));
    }
    Ok(())
}

pub fn black_frame(width: u32, height: u32) -> Vec<u8> {
    let luma = width as usize * height as usize;
    let mut frame = vec![NEUTRAL_CHROMA; nv12_frame_bytes(width, height)];
    frame[..luma].fill(BLACK_LUMA);
    frame
}

pub fn black_texture(
    device: &ID3D11Device,
    settings: &EncoderSettings,
) -> Result<ID3D11Texture2D, EncodeError> {
    let pixels = black_frame(settings.width, settings.height);
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: settings.width,
        SysMemSlicePitch: 0,
    };
    let mut last = None;
    for bind in [D3D11_BIND_RENDER_TARGET.0 as u32, 0] {
        let desc = nv12_desc(settings, D3D11_USAGE_DEFAULT, bind, 0);
        let mut texture = None;
        match unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut texture)) } {
            Ok(()) => {
                if let Some(texture) = texture {
                    return Ok(texture);
                }
            }
            Err(err) => last = Some(err),
        }
    }
    Err(EncodeError::from_windows(
        "create NV12 test texture",
        last.unwrap_or_else(windows::core::Error::empty),
    ))
}

pub fn staging_texture(
    device: &ID3D11Device,
    settings: &EncoderSettings,
) -> Result<ID3D11Texture2D, EncodeError> {
    let desc = nv12_desc(
        settings,
        D3D11_USAGE_STAGING,
        0,
        D3D11_CPU_ACCESS_READ.0 as u32,
    );
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
        .ctx("create NV12 staging texture")?;
    texture.ok_or_else(|| {
        EncodeError::InvalidInput("staging texture creation returned nothing".into())
    })
}

pub fn copy_nv12_planes(
    src: &[u8],
    pitch: usize,
    dst: &mut [u8],
    width: usize,
    height: usize,
) -> Result<(), EncodeError> {
    let rows = height + height / 2;
    let needed_src = pitch * rows.saturating_sub(1) + width;
    if pitch < width || src.len() < needed_src || dst.len() < width * rows {
        return Err(EncodeError::InvalidInput(format!(
            "NV12 copy of {width}x{height} does not fit (pitch {pitch}, src {}, dst {})",
            src.len(),
            dst.len()
        )));
    }
    for (row, out) in dst.chunks_exact_mut(width).take(rows).enumerate() {
        let start = row * pitch;
        out.copy_from_slice(&src[start..start + width]);
    }
    Ok(())
}

pub fn surface_sample(texture: &ID3D11Texture2D) -> Result<IMFSample, EncodeError> {
    let buffer = unsafe { MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false) }
        .ctx("MFCreateDXGISurfaceBuffer")?;
    if let Ok(planar) = buffer.cast::<IMF2DBuffer>() {
        let length = unsafe { planar.GetContiguousLength() }.ctx("GetContiguousLength")?;
        unsafe { buffer.SetCurrentLength(length) }.ctx("SetCurrentLength")?;
    }
    let sample = unsafe { MFCreateSample() }.ctx("MFCreateSample")?;
    unsafe { sample.AddBuffer(&buffer) }.ctx("AddBuffer")?;
    Ok(sample)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_frame_has_limited_range_black_and_neutral_chroma() {
        let frame = black_frame(4, 2);
        assert_eq!(frame.len(), 12);
        assert!(frame[..8].iter().all(|&b| b == BLACK_LUMA));
        assert!(frame[8..].iter().all(|&b| b == NEUTRAL_CHROMA));
    }

    #[test]
    fn plane_copy_strips_row_padding() -> Result<(), EncodeError> {
        let (width, height, pitch) = (4, 2, 6);
        let src: Vec<u8> = (0..(pitch * 3) as u8).collect();
        let mut dst = vec![0u8; width * 3];
        copy_nv12_planes(&src, pitch, &mut dst, width, height)?;
        assert_eq!(dst, vec![0, 1, 2, 3, 6, 7, 8, 9, 12, 13, 14, 15]);
        Ok(())
    }

    #[test]
    fn plane_copy_rejects_short_buffers() {
        let src = vec![0u8; 10];
        let mut dst = vec![0u8; 12];
        assert!(copy_nv12_planes(&src, 6, &mut dst, 4, 2).is_err());
        assert!(copy_nv12_planes(&[0u8; 64], 2, &mut dst, 4, 2).is_err());
    }

    #[test]
    fn desc_is_single_mip_nv12() {
        let settings = EncoderSettings {
            width: 64,
            height: 32,
            fps: 30,
            bitrate_kbps: 1000,
            gop_frames: 30,
        };
        let desc = nv12_desc(
            &settings,
            D3D11_USAGE_STAGING,
            0,
            D3D11_CPU_ACCESS_READ.0 as u32,
        );
        assert_eq!(
            (desc.Width, desc.Height, desc.MipLevels, desc.ArraySize),
            (64, 32, 1, 1)
        );
        assert_eq!(desc.Format, DXGI_FORMAT_NV12);
    }
}
