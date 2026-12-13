use windows::Win32::Foundation::LUID;
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, MFCreateAttributes, MFMediaType_Video, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_ENUM_FLAG_SYNCMFT, MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, MFT_FRIENDLY_NAME_Attribute,
    MFT_REGISTER_TYPE_INFO, MFTEnum2, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::GUID;

use super::EncoderInfo;
use super::error::{EncodeError, WinContext};
use super::mf::MfRuntime;

const LUID_BYTES: usize = 8;
const UNNAMED: &str = "Unnamed H.264 encoder MFT";

pub(crate) struct Candidate {
    pub activate: IMFActivate,
    pub info: EncoderInfo,
}

pub(crate) fn list_encoders(target: LUID) -> Vec<EncoderInfo> {
    let _runtime = match MfRuntime::acquire() {
        Ok(runtime) => runtime,
        Err(err) => {
            tracing::warn!("cannot list encoders: {err}");
            return Vec::new();
        }
    };
    let mut infos: Vec<EncoderInfo> = match hardware_candidates(target) {
        Ok(list) => list.into_iter().map(|c| c.info).collect(),
        Err(err) => {
            tracing::warn!("hardware encoder enumeration failed: {err}");
            Vec::new()
        }
    };
    match software_infos(target) {
        Ok(list) => infos.extend(list),
        Err(err) => tracing::warn!("software encoder enumeration failed: {err}"),
    }
    infos
}

pub(crate) fn hardware_candidates(target: LUID) -> Result<Vec<Candidate>, EncodeError> {
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
    let mut candidates = match adapter_filtered(flags, target) {
        Ok(list) => list,
        Err(err) => {
            tracing::debug!("MFTEnum2 with adapter LUID failed: {err}");
            Vec::new()
        }
    };
    for activate in enumerate(flags, None)? {
        let info = describe(&activate, target, true, false);
        let duplicate = candidates
            .iter()
            .any(|c| c.info.name == info.name && same_adapter(&c.info, &info));
        if !duplicate {
            candidates.push(Candidate { activate, info });
        }
    }
    candidates.sort_by_key(|c| !c.info.on_adapter);
    Ok(candidates)
}

fn same_adapter(a: &EncoderInfo, b: &EncoderInfo) -> bool {
    a.adapter_luid == b.adapter_luid || (a.on_adapter && b.on_adapter)
}

fn software_infos(target: LUID) -> Result<Vec<EncoderInfo>, EncodeError> {
    let flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER;
    Ok(enumerate(flags, None)?
        .iter()
        .map(|activate| describe(activate, target, false, false))
        .collect())
}

fn adapter_filtered(flags: MFT_ENUM_FLAG, target: LUID) -> Result<Vec<Candidate>, EncodeError> {
    let mut attributes: Option<IMFAttributes> = None;
    unsafe { MFCreateAttributes(&mut attributes, 1) }.ctx("MFCreateAttributes")?;
    let attributes = attributes
        .ok_or_else(|| EncodeError::NoEncoder("MFCreateAttributes returned nothing".into()))?;
    unsafe { attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, &luid_to_bytes(target)) }
        .ctx("set MFT_ENUM_ADAPTER_LUID")?;
    Ok(enumerate(flags, Some(&attributes))?
        .into_iter()
        .map(|activate| {
            let info = describe(&activate, target, true, true);
            Candidate { activate, info }
        })
        .collect())
}

fn enumerate(
    flags: MFT_ENUM_FLAG,
    attributes: Option<&IMFAttributes>,
) -> Result<Vec<IMFActivate>, EncodeError> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut raw: *mut Option<IMFActivate> = core::ptr::null_mut();
    let mut count = 0u32;
    let input_ptr: *const MFT_REGISTER_TYPE_INFO = &input;
    let output_ptr: *const MFT_REGISTER_TYPE_INFO = &output;
    let result = match attributes {
        Some(attrs) => unsafe {
            MFTEnum2(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                Some(input_ptr),
                Some(output_ptr),
                attrs,
                &mut raw,
                &mut count,
            )
        },
        None => unsafe {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                Some(input_ptr),
                Some(output_ptr),
                &mut raw,
                &mut count,
            )
        },
    };
    result.ctx("enumerate H.264 encoder MFTs")?;
    Ok(unsafe { take_activates(raw, count) })
}

unsafe fn take_activates(raw: *mut Option<IMFActivate>, count: u32) -> Vec<IMFActivate> {
    if raw.is_null() {
        return Vec::new();
    }
    let slots = unsafe { core::slice::from_raw_parts_mut(raw, count as usize) };
    let list = slots.iter_mut().filter_map(Option::take).collect();
    unsafe { CoTaskMemFree(Some(raw.cast_const().cast())) };
    list
}

fn describe(activate: &IMFActivate, target: LUID, hardware: bool, filtered: bool) -> EncoderInfo {
    let adapter_luid = if hardware { read_luid(activate) } else { None };
    EncoderInfo {
        name: string_attr(activate, &MFT_FRIENDLY_NAME_Attribute)
            .unwrap_or_else(|| UNNAMED.to_owned()),
        hardware,
        vendor: string_attr(activate, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute),
        adapter_luid,
        on_adapter: hardware && (filtered || adapter_luid == Some(target)),
    }
}

fn read_luid(attrs: &IMFAttributes) -> Option<LUID> {
    let mut bytes = [0u8; LUID_BYTES];
    let mut size = 0u32;
    if unsafe { attrs.GetBlob(&MFT_ENUM_ADAPTER_LUID, &mut bytes, Some(&mut size)) }.is_ok()
        && size as usize == LUID_BYTES
    {
        return Some(luid_from_bytes(bytes));
    }
    unsafe { attrs.GetUINT64(&MFT_ENUM_ADAPTER_LUID) }
        .ok()
        .map(|packed| luid_from_bytes(packed.to_le_bytes()))
}

fn string_attr(attrs: &IMFAttributes, key: &GUID) -> Option<String> {
    let len = unsafe { attrs.GetStringLength(key) }.ok()? as usize;
    let mut buffer = vec![0u16; len + 1];
    unsafe { attrs.GetString(key, &mut buffer, None) }.ok()?;
    Some(String::from_utf16_lossy(&buffer[..len]))
}

pub(crate) fn luid_to_bytes(luid: LUID) -> [u8; LUID_BYTES] {
    let mut bytes = [0u8; LUID_BYTES];
    bytes[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
    bytes[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
    bytes
}

pub(crate) fn luid_from_bytes(bytes: [u8; LUID_BYTES]) -> LUID {
    let [l0, l1, l2, l3, h0, h1, h2, h3] = bytes;
    LUID {
        LowPart: u32::from_le_bytes([l0, l1, l2, l3]),
        HighPart: i32::from_le_bytes([h0, h1, h2, h3]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luid_round_trips_through_blob_bytes() {
        let luid = LUID {
            LowPart: 0x0001_2345,
            HighPart: -2,
        };
        let bytes = luid_to_bytes(luid);
        assert_eq!(bytes, [0x45, 0x23, 0x01, 0x00, 0xfe, 0xff, 0xff, 0xff]);
        assert_eq!(luid_from_bytes(bytes), luid);
    }

    #[test]
    fn luid_matches_uint64_little_endian_layout() {
        let luid = LUID {
            LowPart: 0xdead_beef,
            HighPart: 7,
        };
        let packed = u64::from_le_bytes(luid_to_bytes(luid));
        assert_eq!(packed, (7u64 << 32) | 0xdead_beef);
    }

    #[test]
    fn listing_never_panics_for_unknown_adapter() {
        let infos = list_encoders(LUID {
            LowPart: 0xffff_ffff,
            HighPart: -1,
        });
        assert!(infos.iter().all(|i| !i.on_adapter));
    }
}
