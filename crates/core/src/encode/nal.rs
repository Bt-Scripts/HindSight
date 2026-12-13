pub const NAL_SLICE: u8 = 1;
pub const NAL_IDR: u8 = 5;
pub const NAL_SEI: u8 = 6;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;
pub const NAL_AUD: u8 = 9;

const START_CODE: [u8; 4] = [0, 0, 0, 1];
const NAL_TYPE_MASK: u8 = 0x1f;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nal<'a> {
    pub offset: usize,
    pub data: &'a [u8],
}

impl Nal<'_> {
    pub fn nal_type(&self) -> Option<u8> {
        nal_type(self.data)
    }
}

pub struct NalUnits<'a> {
    data: &'a [u8],
    next: Option<(usize, usize)>,
}

impl<'a> Iterator for NalUnits<'a> {
    type Item = Nal<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (offset, payload_start) = self.next?;
            let following = find_start_code(self.data, payload_start);
            let payload_end = following.map_or(self.data.len(), |(pos, _)| pos);
            self.next = following;
            let data = trim_trailing_zeros(&self.data[payload_start..payload_end]);
            if !data.is_empty() {
                return Some(Nal { offset, data });
            }
        }
    }
}

pub fn nal_units(data: &[u8]) -> NalUnits<'_> {
    NalUnits {
        data,
        next: find_start_code(data, 0),
    }
}

pub fn nal_type(nal: &[u8]) -> Option<u8> {
    nal.first().map(|byte| byte & NAL_TYPE_MASK)
}

pub fn is_annexb(data: &[u8]) -> bool {
    data.starts_with(&START_CODE) || data.starts_with(&START_CODE[1..])
}

fn find_start_code(data: &[u8], from: usize) -> Option<(usize, usize)> {
    let tail = data.get(from..)?;
    let rel = tail.windows(3).position(|w| w == [0, 0, 1])?;
    let three_byte = from + rel;
    let offset = if three_byte > from && data[three_byte - 1] == 0 {
        three_byte - 1
    } else {
        three_byte
    };
    Some((offset, three_byte + 3))
}

fn trim_trailing_zeros(nal: &[u8]) -> &[u8] {
    let end = nal.iter().rposition(|&b| b != 0).map_or(0, |p| p + 1);
    &nal[..end]
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AccessUnitInfo {
    pub has_idr: bool,
    pub has_sps: bool,
    pub has_pps: bool,
    pub nal_count: usize,
}

pub fn inspect(data: &[u8]) -> AccessUnitInfo {
    nal_units(data).fold(AccessUnitInfo::default(), |info, nal| {
        let kind = nal.nal_type();
        AccessUnitInfo {
            has_idr: info.has_idr || kind == Some(NAL_IDR),
            has_sps: info.has_sps || kind == Some(NAL_SPS),
            has_pps: info.has_pps || kind == Some(NAL_PPS),
            nal_count: info.nal_count + 1,
        }
    })
}

#[derive(Debug, Clone, Default)]
pub struct ParameterSets {
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
}

impl ParameterSets {
    pub fn observe(&mut self, data: &[u8]) {
        for nal in nal_units(data) {
            match nal.nal_type() {
                Some(NAL_SPS) => self.sps = Some(nal.data.to_vec()),
                Some(NAL_PPS) => self.pps = Some(nal.data.to_vec()),
                _ => {}
            }
        }
    }

    pub fn is_complete(&self) -> bool {
        self.sps.is_some() && self.pps.is_some()
    }

    pub fn process(&mut self, data: Vec<u8>) -> (Vec<u8>, AccessUnitInfo) {
        self.observe(&data);
        let info = inspect(&data);
        if !info.has_idr || (info.has_sps && info.has_pps) {
            return (data, info);
        }
        let (Some(sps), Some(pps)) = (&self.sps, &self.pps) else {
            return (data, info);
        };
        let mut prefix = Vec::with_capacity(sps.len() + pps.len() + 2 * START_CODE.len());
        if !info.has_sps {
            prefix.extend_from_slice(&START_CODE);
            prefix.extend_from_slice(sps);
        }
        if !info.has_pps {
            prefix.extend_from_slice(&START_CODE);
            prefix.extend_from_slice(pps);
        }
        let at = insertion_offset(&data);
        let mut out = Vec::with_capacity(data.len() + prefix.len());
        out.extend_from_slice(&data[..at]);
        out.extend_from_slice(&prefix);
        out.extend_from_slice(&data[at..]);
        let info = AccessUnitInfo {
            has_sps: true,
            has_pps: true,
            nal_count: inspect(&out).nal_count,
            ..info
        };
        (out, info)
    }
}

fn insertion_offset(data: &[u8]) -> usize {
    let mut units = nal_units(data);
    match units.next() {
        Some(first) if first.nal_type() == Some(NAL_AUD) => {
            units.next().map_or(data.len(), |second| second.offset)
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPS: [u8; 4] = [0x67, 0x64, 0x00, 0x28];
    const PPS: [u8; 3] = [0x68, 0xee, 0x3c];
    const IDR: [u8; 3] = [0x65, 0x88, 0x84];
    const P_SLICE: [u8; 3] = [0x41, 0x9a, 0x02];
    const AUD: [u8; 2] = [0x09, 0xf0];

    fn annexb(units: &[&[u8]]) -> Vec<u8> {
        units
            .iter()
            .flat_map(|u| START_CODE.iter().chain(u.iter()).copied())
            .collect()
    }

    #[test]
    fn splits_four_and_three_byte_start_codes() {
        let mut data = annexb(&[&SPS]);
        data.extend_from_slice(&[0, 0, 1]);
        data.extend_from_slice(&PPS);
        let units: Vec<_> = nal_units(&data).collect();
        assert_eq!(units.len(), 2);
        assert_eq!(
            units[0],
            Nal {
                offset: 0,
                data: &SPS
            }
        );
        assert_eq!(units[1].data, &PPS);
        assert_eq!(units[1].offset, 8);
    }

    #[test]
    fn trailing_zero_bytes_are_trimmed() {
        let mut data = annexb(&[&P_SLICE]);
        data.extend_from_slice(&[0, 0]);
        data.extend_from_slice(&annexb(&[&IDR]));
        let units: Vec<_> = nal_units(&data).map(|n| n.data).collect();
        assert_eq!(units, vec![&P_SLICE[..], &IDR[..]]);
    }

    #[test]
    fn detects_idr_with_parameter_sets() {
        let info = inspect(&annexb(&[&SPS, &PPS, &IDR]));
        assert_eq!(
            info,
            AccessUnitInfo {
                has_idr: true,
                has_sps: true,
                has_pps: true,
                nal_count: 3
            }
        );
    }

    #[test]
    fn p_slice_is_not_idr() {
        let info = inspect(&annexb(&[&P_SLICE]));
        assert!(!info.has_idr && !info.has_sps && !info.has_pps);
        assert_eq!(nal_type(&P_SLICE), Some(NAL_SLICE));
    }

    #[test]
    fn non_annexb_input_yields_nothing() {
        assert_eq!(nal_units(&[0x65, 0x01, 0x02]).count(), 0);
        assert!(!is_annexb(&[0, 0, 2, 1]));
        assert!(is_annexb(&[0, 0, 1, 0x65]));
        assert!(is_annexb(&annexb(&[&IDR])));
    }

    #[test]
    fn missing_parameter_sets_are_inserted_before_idr() {
        let mut sets = ParameterSets::default();
        let (first, _) = sets.process(annexb(&[&SPS, &PPS, &IDR]));
        assert_eq!(first, annexb(&[&SPS, &PPS, &IDR]));
        assert!(sets.is_complete());
        let (bare, info) = sets.process(annexb(&[&IDR]));
        assert_eq!(bare, annexb(&[&SPS, &PPS, &IDR]));
        assert!(info.has_idr && info.has_sps && info.has_pps);
        assert_eq!(info.nal_count, 3);
    }

    #[test]
    fn insertion_goes_after_access_unit_delimiter() {
        let mut sets = ParameterSets::default();
        sets.observe(&annexb(&[&SPS, &PPS]));
        let (out, _) = sets.process(annexb(&[&AUD, &IDR]));
        assert_eq!(out, annexb(&[&AUD, &SPS, &PPS, &IDR]));
    }

    #[test]
    fn non_idr_frames_are_untouched() {
        let mut sets = ParameterSets::default();
        sets.observe(&annexb(&[&SPS, &PPS]));
        let input = annexb(&[&P_SLICE]);
        let (out, info) = sets.process(input.clone());
        assert_eq!(out, input);
        assert!(!info.has_idr);
    }

    #[test]
    fn idr_without_cached_sets_is_left_alone() {
        let mut sets = ParameterSets::default();
        let input = annexb(&[&IDR]);
        let (out, info) = sets.process(input.clone());
        assert_eq!(out, input);
        assert!(info.has_idr && !info.has_sps);
    }

    #[test]
    fn newer_parameter_sets_replace_older_ones() {
        let mut sets = ParameterSets::default();
        sets.observe(&annexb(&[&SPS, &PPS]));
        let newer_sps = [0x67, 0x4d, 0x00, 0x1f];
        sets.observe(&annexb(&[&newer_sps]));
        let (out, _) = sets.process(annexb(&[&IDR]));
        assert_eq!(out, annexb(&[&newer_sps, &PPS, &IDR]));
    }

    #[test]
    fn sei_and_slice_types_are_reported() {
        let sei = [0x06, 0x05, 0x01];
        let types: Vec<_> = nal_units(&annexb(&[&sei, &P_SLICE]))
            .filter_map(|n| n.nal_type())
            .collect();
        assert_eq!(types, vec![NAL_SEI, NAL_SLICE]);
    }
}
