use super::bits::{BitReader, unescape_rbsp};
use super::boxes::Be;
use super::error::Mp4Error;

const NAL_SLICE_IDR: u8 = 5;
const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;
const NAL_AUD: u8 = 9;
const HIGH_PROFILES: [u8; 4] = [100, 110, 122, 144];
const CHROMA_FORMAT_PROFILES: [u8; 13] =
    [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135];
const LENGTH_SIZE: usize = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessUnit {
    pub data_avcc: Vec<u8>,
    pub is_idr: bool,
    pub sps: Option<Vec<u8>>,
    pub pps: Option<Vec<u8>>,
}

pub fn nal_type(nal: &[u8]) -> Option<u8> {
    nal.first().map(|b| b & 0x1F)
}

pub fn annexb_to_avcc(data: &[u8]) -> AccessUnit {
    let mut unit = AccessUnit::default();
    for nal in split_annexb(data) {
        match nal_type(nal) {
            Some(NAL_SPS) => {
                unit.sps.get_or_insert_with(|| nal.to_vec());
            }
            Some(NAL_PPS) => {
                unit.pps.get_or_insert_with(|| nal.to_vec());
            }
            Some(NAL_AUD) | None => {}
            Some(kind) => {
                unit.is_idr |= kind == NAL_SLICE_IDR;
                push_length_prefixed(&mut unit.data_avcc, nal);
            }
        }
    }
    unit
}

fn push_length_prefixed(out: &mut Vec<u8>, nal: &[u8]) {
    let length = u32::try_from(nal.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(nal);
}

fn split_annexb(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .filter_map(|(n, &begin)| {
            let end = starts.get(n + 1).map_or(data.len(), |next| next - 3);
            let nal = trim_trailing_zeros(&data[begin..end]);
            (!nal.is_empty()).then_some(nal)
        })
        .collect()
}

fn trim_trailing_zeros(mut nal: &[u8]) -> &[u8] {
    while let Some((&0, rest)) = nal.split_last() {
        nal = rest;
    }
    nal
}

pub fn avcc_nals(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut position = 0usize;
    std::iter::from_fn(move || {
        let header_end = position.checked_add(LENGTH_SIZE)?;
        let header = data.get(position..header_end)?;
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let end = header_end.checked_add(length)?;
        let nal = data.get(header_end..end)?;
        position = end;
        Some(nal)
    })
}

pub fn is_idr_avcc(data: &[u8]) -> bool {
    avcc_nals(data).any(|nal| nal_type(nal) == Some(NAL_SLICE_IDR))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChromaInfo {
    chroma_format: u8,
    luma_depth_minus8: u8,
    chroma_depth_minus8: u8,
}

const DEFAULT_CHROMA: ChromaInfo = ChromaInfo {
    chroma_format: 1,
    luma_depth_minus8: 0,
    chroma_depth_minus8: 0,
};

fn parse_chroma_info(sps: &[u8]) -> Result<ChromaInfo, Mp4Error> {
    if !CHROMA_FORMAT_PROFILES.contains(&sps[1]) {
        return Ok(DEFAULT_CHROMA);
    }
    let rbsp = unescape_rbsp(&sps[4..]);
    let mut reader = BitReader::new(&rbsp);
    let truncated = || Mp4Error::InvalidSps("truncated");
    reader.ue().ok_or_else(truncated)?;
    let chroma_format = reader.ue().ok_or_else(truncated)?;
    if chroma_format == 3 {
        reader.bit().ok_or_else(truncated)?;
    }
    let luma = reader.ue().ok_or_else(truncated)?;
    let chroma = reader.ue().ok_or_else(truncated)?;
    let bounded = |value: u32, max: u8| {
        u8::try_from(value)
            .ok()
            .filter(|v| *v <= max)
            .ok_or(Mp4Error::InvalidSps("out of range"))
    };
    Ok(ChromaInfo {
        chroma_format: bounded(chroma_format, 3)?,
        luma_depth_minus8: bounded(luma, 7)?,
        chroma_depth_minus8: bounded(chroma, 7)?,
    })
}

pub fn validate_parameter_sets(sps: &[u8], pps: &[u8]) -> Result<(), Mp4Error> {
    if sps.len() < 4 || nal_type(sps) != Some(NAL_SPS) {
        return Err(Mp4Error::InvalidSps("not an SPS NAL unit"));
    }
    if pps.is_empty() || nal_type(pps) != Some(NAL_PPS) {
        return Err(Mp4Error::InvalidPps("not a PPS NAL unit"));
    }
    if u16::try_from(sps.len()).is_err() || u16::try_from(pps.len()).is_err() {
        return Err(Mp4Error::OutOfRange("parameter set length"));
    }
    Ok(())
}

pub fn avcc_record(sps: &[u8], pps: &[u8]) -> Result<Vec<u8>, Mp4Error> {
    validate_parameter_sets(sps, pps)?;
    let mut record = Be::new();
    record.u8(1).u8(sps[1]).u8(sps[2]).u8(sps[3]);
    record.u8(0xFC | (LENGTH_SIZE as u8 - 1));
    record.u8(0xE1).u16(sps.len() as u16).bytes(sps);
    record.u8(1).u16(pps.len() as u16).bytes(pps);
    if HIGH_PROFILES.contains(&sps[1]) {
        let chroma = parse_chroma_info(sps)?;
        record.u8(0xFC | chroma.chroma_format);
        record.u8(0xF8 | chroma.luma_depth_minus8);
        record.u8(0xF8 | chroma.chroma_depth_minus8);
        record.u8(0);
    }
    Ok(record.into_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const HIGH_SPS: [u8; 26] = [
        0x67, 0x64, 0x00, 0x28, 0xAC, 0xD9, 0x40, 0x78, 0x02, 0x27, 0xE5, 0xC0, 0x44, 0x00, 0x00,
        0x03, 0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0xF0, 0x3C, 0x60, 0xC6,
    ];
    const PPS: [u8; 4] = [0x68, 0xEE, 0x3C, 0x80];

    fn annexb(parts: &[(&[u8], &[u8])]) -> Vec<u8> {
        parts
            .iter()
            .flat_map(|(start, nal)| start.iter().chain(nal.iter()).copied())
            .collect()
    }

    #[test]
    fn converts_idr_access_unit_and_extracts_parameter_sets() {
        let slice = [0x65, 0x88, 0x84, 0x00, 0x33];
        let data = annexb(&[
            (&[0, 0, 0, 1], &[0x09, 0xF0]),
            (&[0, 0, 0, 1], &HIGH_SPS),
            (&[0, 0, 1], &PPS[..3]),
            (&[0, 0, 0, 1], &slice),
        ]);
        let unit = annexb_to_avcc(&data);
        assert!(unit.is_idr);
        assert_eq!(unit.sps.as_deref(), Some(&HIGH_SPS[..]));
        assert_eq!(unit.pps.as_deref(), Some(&PPS[..3]));
        let mut expected = vec![0, 0, 0, 5];
        expected.extend_from_slice(&slice);
        assert_eq!(unit.data_avcc, expected);
        assert!(is_idr_avcc(&unit.data_avcc));
    }

    #[test]
    fn p_frame_is_not_idr_and_keeps_sei() {
        let sei = [0x06, 0x05, 0x01, 0xAA, 0x80];
        let slice = [0x41, 0x9A, 0x24, 0x6C];
        let data = annexb(&[(&[0, 0, 0, 1], &sei), (&[0, 0, 1], &slice)]);
        let unit = annexb_to_avcc(&data);
        assert!(!unit.is_idr);
        assert_eq!(unit.sps, None);
        assert_eq!(unit.data_avcc.len(), 4 + sei.len() + 4 + slice.len());
        assert!(!is_idr_avcc(&unit.data_avcc));
    }

    #[test]
    fn trailing_zero_bytes_are_stripped_from_nal_units() {
        let data = [
            0, 0, 0, 1, 0x41, 0x11, 0x22, 0, 0, 0, 0, 0, 1, 0x41, 0x33, 0, 0,
        ];
        let unit = annexb_to_avcc(&data);
        assert_eq!(
            unit.data_avcc,
            vec![0, 0, 0, 3, 0x41, 0x11, 0x22, 0, 0, 0, 2, 0x41, 0x33]
        );
    }

    #[test]
    fn data_without_start_codes_yields_an_empty_unit() {
        assert_eq!(annexb_to_avcc(&[1, 2, 3, 4]), AccessUnit::default());
        assert_eq!(annexb_to_avcc(&[]), AccessUnit::default());
        assert_eq!(annexb_to_avcc(&[0, 0, 1]), AccessUnit::default());
    }

    #[test]
    fn first_parameter_set_wins() {
        let other = [0x67, 0x42, 0x00, 0x1E];
        let data = annexb(&[(&[0, 0, 1], &HIGH_SPS), (&[0, 0, 1], &other)]);
        assert_eq!(annexb_to_avcc(&data).sps.as_deref(), Some(&HIGH_SPS[..]));
    }

    #[test]
    fn idr_detection_in_avcc_stops_on_malformed_lengths() {
        assert!(!is_idr_avcc(&[]));
        assert!(!is_idr_avcc(&[0, 0, 0]));
        assert!(!is_idr_avcc(&[0, 0, 0, 9, 0x65]));
        assert!(is_idr_avcc(&[0, 0, 0, 1, 0x65]));
        assert!(is_idr_avcc(&[0, 0, 0, 2, 0x41, 0, 0, 0, 0, 1, 0x65]));
    }

    #[test]
    fn avcc_record_for_high_profile_has_chroma_extension() {
        let record = avcc_record(&HIGH_SPS, &PPS).unwrap();
        let mut expected = vec![1, 0x64, 0x00, 0x28, 0xFF, 0xE1, 0, HIGH_SPS.len() as u8];
        expected.extend_from_slice(&HIGH_SPS);
        expected.extend_from_slice(&[1, 0, PPS.len() as u8]);
        expected.extend_from_slice(&PPS);
        expected.extend_from_slice(&[0xFD, 0xF8, 0xF8, 0]);
        assert_eq!(record, expected);
    }

    #[test]
    fn avcc_record_for_main_profile_has_no_extension() {
        let sps = [0x67, 0x4D, 0x40, 0x1F, 0xAA];
        let record = avcc_record(&sps, &PPS).unwrap();
        assert_eq!(&record[..4], &[1, 0x4D, 0x40, 0x1F]);
        assert_eq!(record.len(), 6 + 2 + sps.len() + 1 + 2 + PPS.len());
    }

    #[test]
    fn avcc_record_rejects_bad_parameter_sets() {
        assert!(matches!(
            avcc_record(&[0x68, 0, 0, 0], &PPS),
            Err(Mp4Error::InvalidSps(_))
        ));
        assert!(matches!(
            avcc_record(&[0x67, 0x64], &PPS),
            Err(Mp4Error::InvalidSps(_))
        ));
        assert!(matches!(
            avcc_record(&HIGH_SPS, &[]),
            Err(Mp4Error::InvalidPps(_))
        ));
        assert!(matches!(
            avcc_record(&HIGH_SPS, &[0x67]),
            Err(Mp4Error::InvalidPps(_))
        ));
    }

    #[test]
    fn avcc_record_rejects_truncated_high_profile_sps() {
        let sps = [0x67, 0x64, 0x00, 0x28];
        assert!(matches!(
            avcc_record(&sps, &PPS),
            Err(Mp4Error::InvalidSps(_))
        ));
    }
}
