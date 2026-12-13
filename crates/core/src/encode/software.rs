use windows::Win32::Graphics::Direct3D11::{
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264EncoderMFT, IMFMediaBuffer, IMFSample, IMFTransform, MFCreateMemoryBuffer,
    MFCreateSample, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_END_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};

use super::error::{EncodeError, WinContext};
use super::mf::MfRuntime;
use super::settings::EncoderSettings;
use super::texture::{check_texture, copy_nv12_planes, staging_texture};
use super::transform::MftCore;
use super::{EncodedFrame, VideoEncoder};

pub const SOFTWARE_NAME: &str = "Microsoft H.264 Encoder MFT (software)";

pub struct SoftwareEncoder {
    core: MftCore,
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    settings: EncoderSettings,
    frame_bytes: usize,
    _runtime: MfRuntime,
}

unsafe impl Send for SoftwareEncoder {}

impl SoftwareEncoder {
    pub fn create(
        device: &ID3D11Device,
        settings: &EncoderSettings,
        runtime: MfRuntime,
    ) -> Result<Self, EncodeError> {
        let transform: IMFTransform =
            unsafe { CoCreateInstance(&CLSID_MSH264EncoderMFT, None, CLSCTX_INPROC_SERVER) }
                .ctx("create Microsoft H.264 encoder")?;
        let core = MftCore::configure(transform, settings, SOFTWARE_NAME.to_owned())?;
        core.begin_streaming()?;
        let context = unsafe { device.GetImmediateContext() }.ctx("GetImmediateContext")?;
        Ok(Self {
            core,
            context,
            staging: staging_texture(device, settings)?,
            settings: *settings,
            frame_bytes: settings.media_values().nv12_bytes,
            _runtime: runtime,
        })
    }

    fn upload(&self, texture: &ID3D11Texture2D) -> Result<IMFSample, EncodeError> {
        let buffer =
            unsafe { MFCreateMemoryBuffer(self.frame_bytes as u32) }.ctx("MFCreateMemoryBuffer")?;
        unsafe { self.context.CopyResource(&self.staging, texture) };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .ctx("map NV12 staging texture")?;
        let copied = self.copy_mapped(&mapped, &buffer);
        unsafe { self.context.Unmap(&self.staging, 0) };
        copied?;
        let sample = unsafe { MFCreateSample() }.ctx("MFCreateSample")?;
        unsafe { sample.AddBuffer(&buffer) }.ctx("AddBuffer")?;
        Ok(sample)
    }

    fn copy_mapped(
        &self,
        mapped: &D3D11_MAPPED_SUBRESOURCE,
        buffer: &IMFMediaBuffer,
    ) -> Result<(), EncodeError> {
        let width = self.settings.width as usize;
        let height = self.settings.height as usize;
        let pitch = mapped.RowPitch as usize;
        let rows = height + height / 2;
        if mapped.pData.is_null() || pitch < width {
            return Err(EncodeError::InvalidInput(
                "staging texture mapped without data".into(),
            ));
        }
        let src_len = pitch * (rows - 1) + width;
        let src = unsafe { core::slice::from_raw_parts(mapped.pData.cast::<u8>(), src_len) };
        let mut data = core::ptr::null_mut();
        let mut max_len = 0u32;
        unsafe { buffer.Lock(&mut data, Some(&mut max_len), None) }.ctx("lock input buffer")?;
        let copied = if data.is_null() || (max_len as usize) < self.frame_bytes {
            Err(EncodeError::InvalidInput(
                "input buffer is too small".into(),
            ))
        } else {
            let dst = unsafe { core::slice::from_raw_parts_mut(data, self.frame_bytes) };
            copy_nv12_planes(src, pitch, dst, width, height)
        };
        unsafe { buffer.Unlock() }.ctx("unlock input buffer")?;
        copied?;
        unsafe { buffer.SetCurrentLength(self.frame_bytes as u32) }.ctx("SetCurrentLength")
    }

    fn drain_outputs(&mut self, frames: &mut Vec<EncodedFrame>) -> Result<(), EncodeError> {
        while let Some(frame) = self.core.pull()? {
            frames.push(frame);
        }
        Ok(())
    }
}

impl VideoEncoder for SoftwareEncoder {
    fn name(&self) -> &str {
        &self.core.name
    }

    fn is_hardware(&self) -> bool {
        false
    }

    fn encode(
        &mut self,
        nv12: &ID3D11Texture2D,
        pts: i64,
        force_keyframe: bool,
    ) -> Result<Vec<EncodedFrame>, EncodeError> {
        check_texture(nv12, &self.settings)?;
        let sample = self.upload(nv12)?;
        let mut frames = Vec::new();
        self.core.submit(&sample, pts, force_keyframe)?;
        self.drain_outputs(&mut frames)?;
        Ok(frames)
    }

    fn flush(&mut self) -> Result<Vec<EncodedFrame>, EncodeError> {
        let mut frames = Vec::new();
        self.core
            .send(MFT_MESSAGE_NOTIFY_END_OF_STREAM, "end of stream")?;
        self.core.send(MFT_MESSAGE_COMMAND_DRAIN, "drain")?;
        self.drain_outputs(&mut frames)?;
        self.core.restart_gop();
        self.core
            .send(MFT_MESSAGE_NOTIFY_START_OF_STREAM, "restart stream")?;
        Ok(frames)
    }
}

impl Drop for SoftwareEncoder {
    fn drop(&mut self) {
        if let Err(err) = self
            .core
            .send(MFT_MESSAGE_NOTIFY_END_STREAMING, "end streaming")
        {
            tracing::debug!("{}: {err}", self.core.name);
        }
    }
}
