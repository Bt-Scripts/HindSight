use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice,
};

use super::super::enumerate::hardware_candidates;
use super::super::hardware::HardwareEncoder;
use super::super::mf::MfRuntime;
use super::super::nal;
use super::super::settings::EncoderSettings;
use super::super::texture::black_texture;
use super::super::{EncodedFrame, EncoderPreference, VideoEncoder, create_encoder};
use super::*;

const SESSION_PROBE_LIMIT: usize = 32;

static GPU: Mutex<()> = Mutex::new(());

fn exclusive_gpu() -> MutexGuard<'static, ()> {
    GPU.lock().unwrap_or_else(PoisonError::into_inner)
}

fn small() -> EncoderSettings {
    EncoderSettings {
        width: 640,
        height: 360,
        fps: 60,
        bitrate_kbps: 2_000,
        gop_frames: 30,
    }
}

fn nvidia_device() -> Option<ID3D11Device> {
    let mut device = None;
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    let created = unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
    };
    let device = created.ok().and(device)?;
    (is_nvidia_adapter(&device) && library::api().is_ok()).then_some(device)
}

fn adapter_luid(device: &ID3D11Device) -> Result<windows::Win32::Foundation::LUID, EncodeError> {
    let dxgi = device.cast::<IDXGIDevice>().ctx("query IDXGIDevice")?;
    let adapter = unsafe { dxgi.GetAdapter() }.ctx("GetAdapter")?;
    Ok(unsafe { adapter.GetDesc() }.ctx("GetDesc")?.AdapterLuid)
}

fn encode_run(
    encoder: &mut NvencEncoder,
    device: &ID3D11Device,
    settings: &EncoderSettings,
    count: i64,
    force_at: Option<i64>,
) -> Result<Vec<EncodedFrame>, EncodeError> {
    let texture = black_texture(device, settings)?;
    let base = 123_456_789_i64;
    let mut frames = Vec::new();
    for index in 0..count {
        let pts = base + index * settings.frame_duration();
        frames.extend(encoder.encode(&texture, pts, force_at == Some(index))?);
    }
    frames.extend(encoder.flush()?);
    Ok(frames)
}

#[test]
fn encodes_with_idr_every_gop_and_passes_pts_through() -> Result<(), EncodeError> {
    let _gpu = exclusive_gpu();
    let Some(device) = nvidia_device() else {
        return Ok(());
    };
    let settings = small();
    let mut encoder = NvencEncoder::create(&device, &settings)?;
    let frames = encode_run(&mut encoder, &device, &settings, 75, Some(40))?;
    assert_eq!(frames.len(), 75);
    let keyframes: Vec<usize> = frames
        .iter()
        .enumerate()
        .filter(|(_, f)| f.keyframe)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(keyframes, vec![0, 30, 40, 70]);
    for (index, frame) in frames.iter().enumerate() {
        let expected = 123_456_789 + index as i64 * settings.frame_duration();
        assert_eq!(frame.pts, expected);
        assert!(nal::is_annexb(&frame.annexb));
        let info = nal::inspect(&frame.annexb);
        assert_eq!(info.has_idr, frame.keyframe);
        if frame.keyframe {
            assert!(info.has_sps && info.has_pps, "IDR {index} lacks SPS/PPS");
        }
    }
    Ok(())
}

#[test]
fn flush_keeps_the_session_usable_and_restarts_with_idr() -> Result<(), EncodeError> {
    let _gpu = exclusive_gpu();
    let Some(device) = nvidia_device() else {
        return Ok(());
    };
    let settings = small();
    let mut encoder = NvencEncoder::create(&device, &settings)?;
    encode_run(&mut encoder, &device, &settings, 5, None)?;
    let after = encode_run(&mut encoder, &device, &settings, 3, None)?;
    assert_eq!(after.len(), 3);
    assert!(after[0].keyframe);
    assert!(!after[1].keyframe);
    Ok(())
}

#[test]
fn wrong_texture_size_is_rejected() -> Result<(), EncodeError> {
    let _gpu = exclusive_gpu();
    let Some(device) = nvidia_device() else {
        return Ok(());
    };
    let mut encoder = NvencEncoder::create(&device, &small())?;
    let other = EncoderSettings {
        width: 320,
        height: 180,
        ..small()
    };
    let texture = black_texture(&device, &other)?;
    let err = encoder.encode(&texture, 0, false).err();
    assert!(matches!(err, Some(EncodeError::InvalidInput(_))));
    Ok(())
}

#[test]
#[ignore = "opens NVENC sessions until the driver refuses; run manually"]
fn session_limit_maps_to_a_fallback_error() -> Result<(), EncodeError> {
    let _gpu = exclusive_gpu();
    let Some(device) = nvidia_device() else {
        return Ok(());
    };
    let mut open = Vec::new();
    let mut refusal = None;
    while open.len() < SESSION_PROBE_LIMIT {
        match NvencEncoder::create(&device, &small()) {
            Ok(encoder) => open.push(encoder),
            Err(err) => {
                refusal = Some(err);
                break;
            }
        }
    }
    println!("opened {} concurrent NVENC sessions", open.len());
    if let Some(err) = refusal {
        println!("next session refused: {err}");
        assert!(!err.is_device_lost());
        assert!(matches!(err, EncodeError::NoEncoder(_)), "{err}");
        let fallback = create_encoder(
            &device,
            adapter_luid(&device)?,
            &small(),
            EncoderPreference::Auto,
        )?;
        println!("Auto with sessions exhausted picked: {}", fallback.name());
    }
    open.clear();
    let reopened = NvencEncoder::create(&device, &small());
    println!(
        "after closing: {:?}",
        reopened.as_ref().err().map(ToString::to_string)
    );
    assert!(reopened.is_ok());
    Ok(())
}

#[test]
fn direct_sessions_survive_the_nvidia_mft_in_process() -> Result<(), EncodeError> {
    let _gpu = exclusive_gpu();
    let Some(device) = nvidia_device() else {
        return Ok(());
    };
    let settings = small();
    let runtime = MfRuntime::acquire()?;
    let candidates = hardware_candidates(adapter_luid(&device)?)?;
    let Some(candidate) = candidates.iter().find(|c| c.info.on_adapter) else {
        return Ok(());
    };
    let mut mft = HardwareEncoder::create(candidate, &device, &settings, runtime)?;
    let mut direct = NvencEncoder::create(&device, &settings)?;
    let texture = black_texture(&device, &settings)?;
    let mut produced = (0, 0);
    for index in 0..10 {
        let pts = index * settings.frame_duration();
        produced.0 += mft.encode(&texture, pts, false)?.len();
        produced.1 += direct.encode(&texture, pts, false)?.len();
    }
    produced.0 += mft.flush()?.len();
    assert_eq!(produced, (10, 10));
    drop(mft);
    drop(direct);
    assert!(NvencEncoder::create(&device, &settings).is_ok());
    Ok(())
}
