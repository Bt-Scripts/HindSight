use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use super::enumerate::{Candidate, hardware_candidates};
use super::error::EncodeError;
use super::hardware::HardwareEncoder;
use super::mf::MfRuntime;
use super::settings::EncoderSettings;
use super::software::SoftwareEncoder;
use super::texture::black_texture;
use super::{EncoderPreference, VideoEncoder};

const SMOKE_FRAMES: i64 = 8;

pub fn create_encoder(
    device: &ID3D11Device,
    adapter_luid: LUID,
    settings: &EncoderSettings,
    preference: EncoderPreference,
) -> Result<Box<dyn VideoEncoder>, EncodeError> {
    settings.validate()?;
    let runtime = MfRuntime::acquire()?;
    match preference {
        EncoderPreference::Software => software(device, settings, runtime),
        EncoderPreference::Hardware => hardware(device, adapter_luid, settings, &runtime),
        EncoderPreference::Auto => match hardware(device, adapter_luid, settings, &runtime) {
            Ok(encoder) => Ok(encoder),
            Err(err) if err.is_device_lost() => Err(err),
            Err(err) => {
                tracing::warn!(
                    "hardware H.264 encoding unavailable ({err}); falling back to software"
                );
                software(device, settings, runtime)
            }
        },
    }
}

fn software(
    device: &ID3D11Device,
    settings: &EncoderSettings,
    runtime: MfRuntime,
) -> Result<Box<dyn VideoEncoder>, EncodeError> {
    let encoder = SoftwareEncoder::create(device, settings, runtime)?;
    tracing::info!("video encoder: {}", encoder.name());
    Ok(Box::new(encoder))
}

fn hardware(
    device: &ID3D11Device,
    adapter_luid: LUID,
    settings: &EncoderSettings,
    runtime: &MfRuntime,
) -> Result<Box<dyn VideoEncoder>, EncodeError> {
    let candidates = hardware_candidates(adapter_luid)?;
    if candidates.is_empty() {
        return Err(EncodeError::NoEncoder(
            "no hardware H.264 encoder MFT is registered".into(),
        ));
    }
    let mut failures = Vec::new();
    for candidate in &candidates {
        match try_candidate(candidate, device, settings, runtime) {
            Ok(encoder) => {
                tracing::info!("video encoder: {} (hardware)", encoder.name());
                return Ok(Box::new(encoder));
            }
            Err(err) => {
                if let Some(lost) = device_lost(device) {
                    return Err(lost);
                }
                tracing::warn!("hardware encoder {} failed: {err}", candidate.info.name);
                failures.push(format!("{}: {err}", candidate.info.name));
            }
        }
    }
    Err(EncodeError::NoEncoder(failures.join("; ")))
}

fn try_candidate(
    candidate: &Candidate,
    device: &ID3D11Device,
    settings: &EncoderSettings,
    runtime: &MfRuntime,
) -> Result<HardwareEncoder, EncodeError> {
    let mut probe = HardwareEncoder::create(candidate, device, settings, runtime.clone())?;
    smoke_test(&mut probe, device, settings)?;
    drop(probe);
    HardwareEncoder::create(candidate, device, settings, runtime.clone())
}

fn smoke_test(
    encoder: &mut dyn VideoEncoder,
    device: &ID3D11Device,
    settings: &EncoderSettings,
) -> Result<(), EncodeError> {
    let texture = black_texture(device, settings)?;
    let duration = settings.frame_duration();
    let mut produced = 0usize;
    let mut saw_idr = false;
    for index in 0..SMOKE_FRAMES {
        let frames = encoder.encode(&texture, index * duration, false)?;
        saw_idr |= frames.iter().any(|f| f.keyframe);
        produced += frames.len();
    }
    let rest = encoder.flush()?;
    saw_idr |= rest.iter().any(|f| f.keyframe);
    produced += rest.len();
    if produced == 0 || !saw_idr {
        return Err(EncodeError::SmokeTestFailed);
    }
    Ok(())
}

fn device_lost(device: &ID3D11Device) -> Option<EncodeError> {
    unsafe { device.GetDeviceRemovedReason() }
        .err()
        .map(|err| EncodeError::from_windows("device check", err))
        .filter(EncodeError::is_device_lost)
}
