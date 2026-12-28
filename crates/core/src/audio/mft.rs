use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFMediaType, IMFSample, IMFTransform, MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION,
    MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_MT_USER_DATA, MFAudioFormat_AAC, MFAudioFormat_PCM,
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Audio,
    MFT_CATEGORY_AUDIO_ENCODER, MFT_ENUM_FLAG_LOCALMFT, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_ENUM_FLAG_SYNCMFT, MFT_REGISTER_TYPE_INFO, MFTEnumEx,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::core::GUID;

use super::error::{AudioError, AudioResult, WinContext};
use super::{CHANNELS, SAMPLE_RATE};

const CLSID_AAC_MFT_ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);
const CLSID_AAC_MFT_DECODER: GUID = GUID::from_u128(0x32d186a7_218f_4c75_8876_dd77273a8999);
const AAC_WAVE_INFO_BYTES: usize = 12;
const AAC_LC_PROFILE_LEVEL: u32 = 0x29;
const BITS_PER_SAMPLE: u32 = 16;
const BLOCK_ALIGN: u32 = (CHANNELS as u32) * BITS_PER_SAMPLE / 8;

pub fn create_aac_transform() -> AudioResult<IMFTransform> {
    let direct: windows::core::Result<IMFTransform> =
        unsafe { CoCreateInstance(&CLSID_AAC_MFT_ENCODER, None, CLSCTX_INPROC_SERVER) };
    match direct {
        Ok(transform) => Ok(transform),
        Err(_) => enumerate_aac_transform(),
    }
}

fn enumerate_aac_transform() -> AudioResult<IMFTransform> {
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Audio,
        guidSubtype: MFAudioFormat_AAC,
    };
    let flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER;
    let mut array: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_AUDIO_ENCODER,
            flags,
            None,
            Some(&output),
            &mut array,
            &mut count,
        )
    }
    .ctx("MFTEnumEx")?;
    if array.is_null() {
        return Err(AudioError::EncoderUnavailable);
    }
    let activates: Vec<Option<IMFActivate>> = (0..count as usize)
        .map(|i| unsafe { array.add(i).read() })
        .collect();
    unsafe { CoTaskMemFree(Some(array.cast_const().cast())) };
    let first = activates
        .into_iter()
        .flatten()
        .next()
        .ok_or(AudioError::EncoderUnavailable)?;
    unsafe { first.ActivateObject::<IMFTransform>() }.ctx("IMFActivate::ActivateObject")
}

fn audio_type(subtype: &GUID) -> AudioResult<IMFMediaType> {
    let media_type = unsafe { MFCreateMediaType() }.ctx("MFCreateMediaType")?;
    unsafe {
        media_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .ctx("set major type")?;
        media_type
            .SetGUID(&MF_MT_SUBTYPE, subtype)
            .ctx("set subtype")?;
        media_type
            .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, BITS_PER_SAMPLE)
            .ctx("set bits per sample")?;
        media_type
            .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE)
            .ctx("set sample rate")?;
        media_type
            .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)
            .ctx("set channel count")?;
    }
    Ok(media_type)
}

pub fn pcm_type() -> AudioResult<IMFMediaType> {
    let media_type = audio_type(&MFAudioFormat_PCM)?;
    unsafe {
        media_type
            .SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, BLOCK_ALIGN)
            .ctx("set block alignment")?;
        media_type
            .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, BLOCK_ALIGN * SAMPLE_RATE)
            .ctx("set PCM byte rate")?;
    }
    Ok(media_type)
}

pub fn aac_output_type(bitrate_kbps: u32) -> AudioResult<IMFMediaType> {
    let media_type = audio_type(&MFAudioFormat_AAC)?;
    unsafe {
        media_type
            .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bitrate_kbps * 125)
            .ctx("set AAC bitrate")?;
        media_type
            .SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)
            .ctx("set AAC payload type")?;
        media_type
            .SetUINT32(
                &MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION,
                AAC_LC_PROFILE_LEVEL,
            )
            .ctx("set AAC profile level")?;
    }
    Ok(media_type)
}

pub fn create_aac_decoder() -> AudioResult<IMFTransform> {
    unsafe { CoCreateInstance(&CLSID_AAC_MFT_DECODER, None, CLSCTX_INPROC_SERVER) }.ctx("creating the AAC decoder")
}

pub fn aac_input_type(audio_specific_config: &[u8]) -> AudioResult<IMFMediaType> {
    if audio_specific_config.is_empty() {
        return Err(AudioError::InvalidUserData("empty AudioSpecificConfig"));
    }
    let media_type = audio_type(&MFAudioFormat_AAC)?;
    let mut blob = vec![0u8; AAC_WAVE_INFO_BYTES];
    blob[2] = AAC_LC_PROFILE_LEVEL as u8;
    blob.extend_from_slice(audio_specific_config);
    unsafe {
        media_type
            .SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)
            .ctx("set AAC payload type")?;
        media_type
            .SetBlob(&MF_MT_USER_DATA, &blob)
            .ctx("set AAC user data")?;
    }
    Ok(media_type)
}

pub fn user_data(media_type: &IMFMediaType) -> AudioResult<Vec<u8>> {
    let size =
        unsafe { media_type.GetBlobSize(&MF_MT_USER_DATA) }.ctx("GetBlobSize MF_MT_USER_DATA")?;
    let mut blob = vec![0u8; size as usize];
    unsafe { media_type.GetBlob(&MF_MT_USER_DATA, &mut blob, None) }
        .ctx("GetBlob MF_MT_USER_DATA")?;
    Ok(blob)
}

pub fn input_sample(samples: &[i16], pts: i64, duration: i64) -> AudioResult<IMFSample> {
    let bytes = unsafe { std::slice::from_raw_parts(samples.as_ptr().cast::<u8>(), std::mem::size_of_val(samples)) };
    byte_sample(bytes, pts, duration)
}

pub fn byte_sample(data: &[u8], pts: i64, duration: i64) -> AudioResult<IMFSample> {
    let len = u32::try_from(data.len()).map_err(|_| AudioError::OddSampleCount(data.len()))?;
    let buffer = unsafe { MFCreateMemoryBuffer(len) }.ctx("MFCreateMemoryBuffer")?;
    let mut ptr = std::ptr::null_mut();
    unsafe { buffer.Lock(&mut ptr, None, None) }.ctx("IMFMediaBuffer::Lock")?;
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
    unsafe { buffer.Unlock() }.ctx("IMFMediaBuffer::Unlock")?;
    unsafe { buffer.SetCurrentLength(len) }.ctx("IMFMediaBuffer::SetCurrentLength")?;
    let sample = unsafe { MFCreateSample() }.ctx("MFCreateSample")?;
    unsafe {
        sample.AddBuffer(&buffer).ctx("IMFSample::AddBuffer")?;
        sample.SetSampleTime(pts).ctx("IMFSample::SetSampleTime")?;
        sample
            .SetSampleDuration(duration)
            .ctx("IMFSample::SetSampleDuration")?;
    }
    Ok(sample)
}

pub fn output_sample(capacity: u32) -> AudioResult<IMFSample> {
    let buffer = unsafe { MFCreateMemoryBuffer(capacity) }.ctx("MFCreateMemoryBuffer output")?;
    let sample = unsafe { MFCreateSample() }.ctx("MFCreateSample output")?;
    unsafe { sample.AddBuffer(&buffer) }.ctx("IMFSample::AddBuffer output")?;
    Ok(sample)
}

pub fn sample_bytes(sample: &IMFSample) -> AudioResult<Vec<u8>> {
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }.ctx("ConvertToContiguousBuffer")?;
    let mut ptr = std::ptr::null_mut();
    let mut len = 0u32;
    unsafe { buffer.Lock(&mut ptr, None, Some(&mut len)) }.ctx("IMFMediaBuffer::Lock output")?;
    let data = if ptr.is_null() || len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec()
    };
    unsafe { buffer.Unlock() }.ctx("IMFMediaBuffer::Unlock output")?;
    Ok(data)
}
