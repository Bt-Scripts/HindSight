pub struct BitReader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        BitReader { data, position: 0 }
    }

    pub fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.position / 8)?;
        let shift = 7 - (self.position % 8);
        self.position += 1;
        Some(u32::from((byte >> shift) & 1))
    }

    pub fn bits(&mut self, count: u32) -> Option<u32> {
        if count > 32 {
            return None;
        }
        let mut value: u64 = 0;
        for _ in 0..count {
            value = (value << 1) | u64::from(self.bit()?);
        }
        u32::try_from(value).ok()
    }

    pub fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let suffix = self.bits(zeros)?;
        Some(((1u32 << zeros) - 1) + suffix)
    }
}

pub fn unescape_rbsp(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0;
    for &byte in data {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_bits_msb_first() {
        let mut reader = BitReader::new(&[0b1010_0000, 0xFF]);
        assert_eq!(reader.bits(3), Some(0b101));
        assert_eq!(reader.bits(5), Some(0));
        assert_eq!(reader.bits(8), Some(0xFF));
        assert_eq!(reader.bit(), None);
    }

    #[test]
    fn exp_golomb_values() {
        let mut reader = BitReader::new(&[0b1010_0110, 0b0100_0010, 0b1000_0000]);
        assert_eq!(reader.ue(), Some(0));
        assert_eq!(reader.ue(), Some(1));
        assert_eq!(reader.ue(), Some(2));
        assert_eq!(reader.ue(), Some(3));
        assert_eq!(reader.ue(), Some(4));
    }

    #[test]
    fn exp_golomb_truncation_and_overflow_are_none() {
        assert_eq!(BitReader::new(&[0]).ue(), None);
        assert_eq!(BitReader::new(&[0, 0, 0, 0, 0xFF]).ue(), None);
        assert_eq!(BitReader::new(&[0b0000_0001]).ue(), None);
    }

    #[test]
    fn rejects_oversized_bit_reads() {
        assert_eq!(BitReader::new(&[0; 8]).bits(33), None);
    }

    #[test]
    fn unescape_removes_emulation_prevention_bytes() {
        assert_eq!(
            unescape_rbsp(&[1, 0, 0, 3, 1, 0, 0, 3, 0, 3, 5]),
            vec![1, 0, 0, 1, 0, 0, 0, 3, 5]
        );
        assert_eq!(unescape_rbsp(&[0, 3, 0]), vec![0, 3, 0]);
    }
}
