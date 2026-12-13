pub const IDENTITY_MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

#[derive(Default)]
pub struct Be {
    buf: Vec<u8>,
}

impl Be {
    pub fn new() -> Be {
        Be::default()
    }

    pub fn u8(&mut self, value: u8) -> &mut Self {
        self.buf.push(value);
        self
    }

    pub fn u16(&mut self, value: u16) -> &mut Self {
        self.bytes(&value.to_be_bytes())
    }

    pub fn i16(&mut self, value: i16) -> &mut Self {
        self.bytes(&value.to_be_bytes())
    }

    pub fn u32(&mut self, value: u32) -> &mut Self {
        self.bytes(&value.to_be_bytes())
    }

    pub fn i32(&mut self, value: i32) -> &mut Self {
        self.bytes(&value.to_be_bytes())
    }

    pub fn u64(&mut self, value: u64) -> &mut Self {
        self.bytes(&value.to_be_bytes())
    }

    pub fn bytes(&mut self, value: &[u8]) -> &mut Self {
        self.buf.extend_from_slice(value);
        self
    }

    pub fn zeros(&mut self, count: usize) -> &mut Self {
        self.buf.resize(self.buf.len() + count, 0);
        self
    }

    pub fn matrix(&mut self) -> &mut Self {
        for value in IDENTITY_MATRIX {
            self.u32(value);
        }
        self
    }

    pub fn into_vec(self) -> Vec<u8> {
        self.buf
    }
}

pub fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let size = u32::try_from(body.len() + 8).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

pub fn full_box(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut inner = Be::new();
    inner.u32((u32::from(version) << 24) | (flags & 0x00FF_FFFF));
    inner.bytes(body);
    mp4_box(kind, &inner.into_vec())
}

pub fn container(kind: &[u8; 4], children: &[Vec<u8>]) -> Vec<u8> {
    mp4_box(kind, &children.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_box_has_size_and_type() {
        assert_eq!(
            mp4_box(b"free", &[1, 2, 3]),
            vec![0, 0, 0, 11, b'f', b'r', b'e', b'e', 1, 2, 3]
        );
    }

    #[test]
    fn full_box_prefixes_version_and_flags() {
        let bytes = full_box(b"vmhd", 1, 0x000001, &[9]);
        assert_eq!(&bytes[8..], &[1, 0, 0, 1, 9]);
        assert_eq!(&bytes[..4], &13u32.to_be_bytes());
    }

    #[test]
    fn container_concatenates_children() {
        let child = mp4_box(b"abcd", &[]);
        let parent = container(b"moov", &[child.clone(), child.clone()]);
        assert_eq!(parent.len(), 8 + 16);
        assert_eq!(&parent[8..16], child.as_slice());
    }

    #[test]
    fn builder_writes_big_endian() {
        let mut b = Be::new();
        b.u8(1).u16(0x0203).u32(0x0405_0607).i16(-2).zeros(2).u64(1);
        assert_eq!(
            b.into_vec(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 0xFF, 0xFE, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1
            ]
        );
    }
}
