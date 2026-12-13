use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFDXGIDeviceManager, IMFMediaEventGenerator, IMFTransform, MEError,
    METransformDrainComplete, METransformHaveOutput, METransformNeedInput,
    MF_E_NO_EVENTS_AVAILABLE, MF_EVENT_FLAG_NO_WAIT, MF_SA_D3D11_AWARE, MF_TRANSFORM_ASYNC,
    MF_TRANSFORM_ASYNC_UNLOCK, MFCreateDXGIDeviceManager, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_END_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER,
};
use windows::core::Interface;

use super::enumerate::Candidate;
use super::error::{EncodeError, WinContext};
use super::mf::MfRuntime;
use super::settings::EncoderSettings;
use super::texture::{check_texture, surface_sample};
use super::transform::MftCore;
use super::{EncodedFrame, VideoEncoder};

const INPUT_TIMEOUT: Duration = Duration::from_secs(2);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
const POLL_INTERVAL: Duration = Duration::from_micros(250);
const NANOS_PER_HNS: u64 = 100;

pub struct HardwareEncoder {
    core: MftCore,
    events: IMFMediaEventGenerator,
    activate: IMFActivate,
    device: ID3D11Device,
    _manager: IMFDXGIDeviceManager,
    settings: EncoderSettings,
    credits: u32,
    drained: bool,
    output_wait: Duration,
    _runtime: MfRuntime,
}

unsafe impl Send for HardwareEncoder {}

impl HardwareEncoder {
    pub fn create(
        candidate: &Candidate,
        device: &ID3D11Device,
        settings: &EncoderSettings,
        runtime: MfRuntime,
    ) -> Result<Self, EncodeError> {
        let transform: IMFTransform =
            unsafe { candidate.activate.ActivateObject() }.ctx("activate hardware MFT")?;
        let built = Self::build(transform, candidate, device, settings, runtime);
        if built.is_err() {
            shutdown(&candidate.activate);
        }
        built
    }

    fn build(
        transform: IMFTransform,
        candidate: &Candidate,
        device: &ID3D11Device,
        settings: &EncoderSettings,
        runtime: MfRuntime,
    ) -> Result<Self, EncodeError> {
        unlock_async(&transform)?;
        let manager = attach_device(&transform, device)?;
        let core = MftCore::configure(transform, settings, candidate.info.name.clone())?;
        let events = core
            .transform
            .cast::<IMFMediaEventGenerator>()
            .ctx("query IMFMediaEventGenerator")?;
        core.begin_streaming()?;
        let half_frame = settings.frame_duration().unsigned_abs() * NANOS_PER_HNS / 2;
        Ok(Self {
            core,
            events,
            activate: candidate.activate.clone(),
            device: device.clone(),
            _manager: manager,
            settings: *settings,
            credits: 0,
            drained: false,
            output_wait: Duration::from_nanos(half_frame),
            _runtime: runtime,
        })
    }

    fn poll(&mut self, frames: &mut Vec<EncodedFrame>) -> Result<bool, EncodeError> {
        let event = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
            Ok(event) => event,
            Err(err) if err.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(false),
            Err(err) => return Err(EncodeError::from_windows("GetEvent", err)),
        };
        let kind = unsafe { event.GetType() }.ctx("IMFMediaEvent::GetType")?;
        let status = unsafe { event.GetStatus() }.ctx("IMFMediaEvent::GetStatus")?;
        if kind == MEError.0 as u32 || status.is_err() {
            let code = if status.is_err() { status } else { E_FAIL };
            return Err(EncodeError::from_hresult("encoder error event", code));
        }
        if kind == METransformNeedInput.0 as u32 {
            self.credits += 1;
        } else if kind == METransformHaveOutput.0 as u32 {
            frames.extend(self.core.pull()?);
        } else if kind == METransformDrainComplete.0 as u32 {
            self.drained = true;
        }
        Ok(true)
    }

    fn wait_until(
        &mut self,
        frames: &mut Vec<EncodedFrame>,
        timeout: Duration,
        done: impl Fn(&Self, &[EncodedFrame]) -> bool,
    ) -> Result<bool, EncodeError> {
        let deadline = Instant::now() + timeout;
        loop {
            if done(self, frames) {
                return Ok(true);
            }
            if !self.poll(frames)? {
                if Instant::now() >= deadline {
                    return Ok(false);
                }
                thread::sleep(POLL_INTERVAL);
            }
        }
    }

    fn drain_ready(&mut self, frames: &mut Vec<EncodedFrame>) -> Result<(), EncodeError> {
        while self.poll(frames)? {}
        Ok(())
    }

    fn stall_error(&self, context: &'static str) -> EncodeError {
        match unsafe { self.device.GetDeviceRemovedReason() } {
            Err(err) => EncodeError::from_windows(context, err),
            Ok(()) => EncodeError::Timeout(context),
        }
    }
}

impl VideoEncoder for HardwareEncoder {
    fn name(&self) -> &str {
        &self.core.name
    }

    fn is_hardware(&self) -> bool {
        true
    }

    fn encode(
        &mut self,
        nv12: &ID3D11Texture2D,
        pts: i64,
        force_keyframe: bool,
    ) -> Result<Vec<EncodedFrame>, EncodeError> {
        check_texture(nv12, &self.settings)?;
        let mut frames = Vec::new();
        if !self.wait_until(&mut frames, INPUT_TIMEOUT, |enc, _| enc.credits > 0)? {
            return Err(self.stall_error("waiting for the encoder to request input"));
        }
        let sample = surface_sample(nv12)?;
        self.core.submit(&sample, pts, force_keyframe)?;
        self.credits -= 1;
        let before = frames.len();
        self.wait_until(&mut frames, self.output_wait, |enc, out| {
            out.len() > before || enc.core.pending() == 0
        })?;
        self.drain_ready(&mut frames)?;
        Ok(frames)
    }

    fn flush(&mut self) -> Result<Vec<EncodedFrame>, EncodeError> {
        let mut frames = Vec::new();
        self.core
            .send(MFT_MESSAGE_NOTIFY_END_OF_STREAM, "end of stream")?;
        self.drained = false;
        self.core.send(MFT_MESSAGE_COMMAND_DRAIN, "drain")?;
        if !self.wait_until(&mut frames, DRAIN_TIMEOUT, |enc, _| enc.drained)? {
            return Err(self.stall_error("draining"));
        }
        self.core.restart_gop();
        self.core
            .send(MFT_MESSAGE_NOTIFY_START_OF_STREAM, "restart stream")?;
        Ok(frames)
    }
}

impl Drop for HardwareEncoder {
    fn drop(&mut self) {
        if let Err(err) = self
            .core
            .send(MFT_MESSAGE_NOTIFY_END_STREAMING, "end streaming")
        {
            tracing::debug!("{}: {err}", self.core.name);
        }
        shutdown(&self.activate);
    }
}

fn shutdown(activate: &IMFActivate) {
    if let Err(err) = unsafe { activate.ShutdownObject() } {
        tracing::debug!("IMFActivate::ShutdownObject failed: {err}");
    }
}

fn unlock_async(transform: &IMFTransform) -> Result<(), EncodeError> {
    let attributes = unsafe { transform.GetAttributes() }.ctx("IMFTransform::GetAttributes")?;
    let is_async = unsafe { attributes.GetUINT32(&MF_TRANSFORM_ASYNC) }.is_ok_and(|v| v != 0);
    if !is_async {
        return Err(EncodeError::Unsupported(
            "hardware MFT is not asynchronous".into(),
        ));
    }
    unsafe { attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }
        .ctx("set MF_TRANSFORM_ASYNC_UNLOCK")
}

fn attach_device(
    transform: &IMFTransform,
    device: &ID3D11Device,
) -> Result<IMFDXGIDeviceManager, EncodeError> {
    let attributes = unsafe { transform.GetAttributes() }.ctx("IMFTransform::GetAttributes")?;
    let aware = unsafe { attributes.GetUINT32(&MF_SA_D3D11_AWARE) }.is_ok_and(|v| v != 0);
    if !aware {
        return Err(EncodeError::Unsupported(
            "hardware MFT is not Direct3D 11 aware".into(),
        ));
    }
    let mut token = 0u32;
    let mut manager = None;
    unsafe { MFCreateDXGIDeviceManager(&mut token, &mut manager) }
        .ctx("MFCreateDXGIDeviceManager")?;
    let manager = manager
        .ok_or_else(|| EncodeError::Unsupported("no DXGI device manager returned".into()))?;
    unsafe { manager.ResetDevice(device, token) }.ctx("IMFDXGIDeviceManager::ResetDevice")?;
    unsafe { transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize) }
        .ctx("MFT_MESSAGE_SET_D3D_MANAGER")?;
    Ok(manager)
}
