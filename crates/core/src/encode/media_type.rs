use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFTransform, MF_E_NO_MORE_TYPES, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MFCreateMediaType, MFMediaType_Video,
    MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive, eAVEncH264VProfile_High,
    eAVEncH264VProfile_Main,
};

use super::error::{EncodeError, WinContext};
use super::settings::EncoderSettings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum H264Profile {
    High,
    Main,
}

impl H264Profile {
    pub const PREFERENCE: [H264Profile; 2] = [H264Profile::High, H264Profile::Main];

    pub fn mf_value(self) -> u32 {
        match self {
            H264Profile::High => eAVEncH264VProfile_High.0 as u32,
            H264Profile::Main => eAVEncH264VProfile_Main.0 as u32,
        }
    }
}

fn set_common(media: &IMFMediaType, settings: &EncoderSettings) -> windows::core::Result<()> {
    let values = settings.media_values();
    unsafe {
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media.SetUINT64(&MF_MT_FRAME_SIZE, values.frame_size)?;
        media.SetUINT64(&MF_MT_FRAME_RATE, values.frame_rate)?;
        media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, values.pixel_aspect)?;
        media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
    }
}

fn output_type(
    settings: &EncoderSettings,
    profile: H264Profile,
) -> windows::core::Result<IMFMediaType> {
    let media = unsafe { MFCreateMediaType() }?;
    set_common(&media, settings)?;
    unsafe {
        media.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        media.SetUINT32(&MF_MT_AVG_BITRATE, settings.media_values().avg_bitrate)?;
        media.SetUINT32(&MF_MT_MPEG2_PROFILE, profile.mf_value())?;
    }
    Ok(media)
}

fn input_type(settings: &EncoderSettings) -> windows::core::Result<IMFMediaType> {
    let media = unsafe { MFCreateMediaType() }?;
    set_common(&media, settings)?;
    unsafe { media.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)? };
    Ok(media)
}

pub fn set_types(
    transform: &IMFTransform,
    settings: &EncoderSettings,
    input_id: u32,
    output_id: u32,
) -> Result<H264Profile, EncodeError> {
    let profile = set_output(transform, settings, output_id)?;
    set_input(transform, settings, input_id)?;
    Ok(profile)
}

fn set_output(
    transform: &IMFTransform,
    settings: &EncoderSettings,
    output_id: u32,
) -> Result<H264Profile, EncodeError> {
    let mut last_error = None;
    for profile in H264Profile::PREFERENCE {
        let media = output_type(settings, profile).ctx("build H.264 output type")?;
        match unsafe { transform.SetOutputType(output_id, &media, 0) } {
            Ok(()) => return Ok(profile),
            Err(err) => {
                tracing::info!("output type with profile {profile:?} rejected: {err}");
                last_error = Some(err);
            }
        }
    }
    let err = last_error.unwrap_or_else(windows::core::Error::empty);
    Err(EncodeError::from_windows("SetOutputType", err))
}

fn set_input(
    transform: &IMFTransform,
    settings: &EncoderSettings,
    input_id: u32,
) -> Result<(), EncodeError> {
    let media = input_type(settings).ctx("build NV12 input type")?;
    let Err(first) = (unsafe { transform.SetInputType(input_id, &media, 0) }) else {
        return Ok(());
    };
    tracing::info!("own NV12 input type rejected ({first}); trying the encoder's offered types");
    let offered = find_offered_nv12(transform, input_id)?
        .ok_or_else(|| EncodeError::from_windows("SetInputType", first))?;
    set_common(&offered, settings).ctx("adjust offered input type")?;
    unsafe { transform.SetInputType(input_id, &offered, 0) }.ctx("SetInputType")
}

fn find_offered_nv12(
    transform: &IMFTransform,
    input_id: u32,
) -> Result<Option<IMFMediaType>, EncodeError> {
    for index in 0.. {
        let media = match unsafe { transform.GetInputAvailableType(input_id, index) } {
            Ok(media) => media,
            Err(err) if err.code() == MF_E_NO_MORE_TYPES => return Ok(None),
            Err(err) => return Err(EncodeError::from_windows("GetInputAvailableType", err)),
        };
        if unsafe { media.GetGUID(&MF_MT_SUBTYPE) }
            .is_ok_and(|subtype| subtype == MFVideoFormat_NV12)
        {
            return Ok(Some(media));
        }
    }
    Ok(None)
}

pub fn renegotiate_output(transform: &IMFTransform, output_id: u32) -> Result<(), EncodeError> {
    let media =
        unsafe { transform.GetOutputAvailableType(output_id, 0) }.ctx("GetOutputAvailableType")?;
    unsafe { transform.SetOutputType(output_id, &media, 0) }
        .ctx("SetOutputType after stream change")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_map_to_h264_profile_idc() {
        assert_eq!(H264Profile::High.mf_value(), 100);
        assert_eq!(H264Profile::Main.mf_value(), 77);
        assert_eq!(H264Profile::PREFERENCE[0], H264Profile::High);
    }
}
