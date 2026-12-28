pub const SLOT_MS: u32 = 20;
pub const FLOOR_DB: f32 = -60.0;
const MAGIC: &[u8; 4] = b"HSLV";
const VERSION: u8 = 1;

pub type Peak = [u8; 2];

pub fn level_of(amplitude: f32) -> u8 {
    if !(amplitude > 0.0) {
        return 0;
    }
    let db = 20.0 * amplitude.min(1.0).log10();
    let scaled = (db - FLOOR_DB) / -FLOOR_DB * 255.0;
    scaled.round().clamp(0.0, 255.0) as u8
}

pub fn db_of(level: u8) -> f32 {
    FLOOR_DB + f32::from(level) / 255.0 * -FLOOR_DB
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackLevels {
    pub name: String,
    pub peaks: Vec<Peak>,
}

impl TrackLevels {
    pub fn max_between(&self, slot_ms: u32, start: f64, end: f64) -> Peak {
        let first = slot_index(slot_ms, start);
        let last = ((end.max(0.0) * 1000.0 / f64::from(slot_ms.max(1))).ceil() as usize).max(first + 1);
        let last = last.min(self.peaks.len());
        self.peaks.get(first..last).map_or([0, 0], |span| span.iter().fold([0, 0], |acc, p| louder(acc, *p)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelMap {
    pub slot_ms: u32,
    pub tracks: Vec<TrackLevels>,
}

impl LevelMap {
    pub fn combined_at(&self, seconds: f64) -> Peak {
        let slot = slot_index(self.slot_ms, seconds);
        self.tracks
            .iter()
            .filter_map(|t| t.peaks.get(slot))
            .fold([0, 0], |acc, p| louder(acc, *p))
    }

    pub fn combined_between(&self, start: f64, end: f64) -> Peak {
        self.tracks
            .iter()
            .map(|t| t.max_between(self.slot_ms, start, end))
            .fold([0, 0], louder)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.extend_from_slice(&self.slot_ms.to_le_bytes());
        out.push(u8::try_from(self.tracks.len()).unwrap_or(u8::MAX));
        for track in self.tracks.iter().take(usize::from(u8::MAX)) {
            let name = track.name.as_bytes();
            let name = &name[..name.len().min(usize::from(u16::MAX))];
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(name);
            out.extend_from_slice(&u32::try_from(track.peaks.len()).unwrap_or(u32::MAX).to_le_bytes());
            for peak in &track.peaks {
                out.extend_from_slice(peak);
            }
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<LevelMap> {
        let mut reader = Reader { bytes, at: 0 };
        if reader.take(4)? != MAGIC || reader.u8()? != VERSION {
            return None;
        }
        let slot_ms = u32::from_le_bytes(reader.take(4)?.try_into().ok()?);
        let count = reader.u8()?;
        let mut tracks = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let name_len = u16::from_le_bytes(reader.take(2)?.try_into().ok()?);
            let name = std::str::from_utf8(reader.take(usize::from(name_len))?).ok()?.to_string();
            let slots = u32::from_le_bytes(reader.take(4)?.try_into().ok()?) as usize;
            let data = reader.take(slots.checked_mul(2)?)?;
            let peaks = data.chunks_exact(2).map(|p| [p[0], p[1]]).collect();
            tracks.push(TrackLevels { name, peaks });
        }
        (reader.at == bytes.len() && slot_ms > 0).then_some(LevelMap { slot_ms, tracks })
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(len)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
}

fn slot_index(slot_ms: u32, seconds: f64) -> usize {
    (seconds.max(0.0) * 1000.0 / f64::from(slot_ms.max(1))).floor() as usize
}

fn louder(a: Peak, b: Peak) -> Peak {
    [a[0].max(b[0]), a[1].max(b[1])]
}

pub struct PeakAccumulator {
    channels: usize,
    frames_per_slot: u64,
    frames_in_slot: u64,
    current: [f32; 2],
    carry: Vec<f32>,
    peaks: Vec<Peak>,
}

impl PeakAccumulator {
    pub fn new(sample_rate: u32, channels: u16, slot_ms: u32) -> Self {
        let frames_per_slot = (u64::from(sample_rate) * u64::from(slot_ms) / 1000).max(1);
        Self {
            channels: usize::from(channels.max(1)),
            frames_per_slot,
            frames_in_slot: 0,
            current: [0.0, 0.0],
            carry: Vec::new(),
            peaks: Vec::new(),
        }
    }

    pub fn push(&mut self, interleaved: &[f32]) {
        let mut samples = std::mem::take(&mut self.carry);
        samples.extend_from_slice(interleaved);
        let whole = samples.len() - samples.len() % self.channels;
        for frame in samples[..whole].chunks_exact(self.channels) {
            let left = frame[0].abs();
            let right = frame.get(1).map_or(left, |r| r.abs());
            self.current = [self.current[0].max(left), self.current[1].max(right)];
            self.frames_in_slot += 1;
            if self.frames_in_slot == self.frames_per_slot {
                self.close_slot();
            }
        }
        self.carry = samples[whole..].to_vec();
    }

    pub fn finish(mut self) -> Vec<Peak> {
        if self.frames_in_slot > 0 {
            self.close_slot();
        }
        self.peaks
    }

    fn close_slot(&mut self) {
        self.peaks.push([level_of(self.current[0]), level_of(self.current[1])]);
        self.current = [0.0, 0.0];
        self.frames_in_slot = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_scale_ends() {
        assert_eq!(level_of(0.0), 0);
        assert_eq!(level_of(1.0), 255);
        assert_eq!(level_of(2.0), 255);
        assert_eq!(level_of(0.001), 0);
        assert!((db_of(level_of(0.5)) - (-6.02)).abs() < 0.3);
        assert_eq!(db_of(0), FLOOR_DB);
    }

    #[test]
    fn accumulator_takes_peak_per_slot_and_channel() {
        let mut acc = PeakAccumulator::new(1000, 2, 20);
        let mut pcm = vec![0.0f32; 40 * 2];
        pcm[0] = 0.5;
        pcm[3] = -1.0;
        pcm[2 * 25 + 1] = 0.25;
        acc.push(&pcm[..30]);
        acc.push(&pcm[30..]);
        assert_eq!(acc.finish(), vec![[level_of(0.5), level_of(1.0)], [0, level_of(0.25)]]);
    }

    #[test]
    fn mono_fills_both_channels_and_partial_slot_is_kept() {
        let mut acc = PeakAccumulator::new(1000, 1, 20);
        acc.push(&[0.5; 25]);
        assert_eq!(acc.finish(), vec![[level_of(0.5); 2], [level_of(0.5); 2]]);
    }

    #[test]
    fn combined_takes_the_louder_track_and_clamps() {
        let map = LevelMap {
            slot_ms: 20,
            tracks: vec![
                TrackLevels { name: "Desktop Audio".into(), peaks: vec![[10, 200], [50, 50]] },
                TrackLevels { name: "Microphone".into(), peaks: vec![[100, 20]] },
            ],
        };
        assert_eq!(map.combined_at(0.0), [100, 200]);
        assert_eq!(map.combined_at(0.03), [50, 50]);
        assert_eq!(map.combined_at(9.0), [0, 0]);
        assert_eq!(map.combined_at(-1.0), [100, 200]);
    }

    #[test]
    fn combined_between_catches_a_peak_between_frames() {
        let map = LevelMap {
            slot_ms: 20,
            tracks: vec![
                TrackLevels { name: "Desktop Audio".into(), peaks: vec![[0, 0], [0, 0], [200, 10], [0, 0]] },
                TrackLevels { name: "Microphone".into(), peaks: vec![[0, 90], [0, 0], [0, 0], [0, 0]] },
            ],
        };
        assert_eq!(map.combined_between(0.0, 0.07), [200, 90]);
        assert_eq!(map.combined_between(0.0, 0.03), [0, 90]);
        assert_eq!(map.combined_between(9.0, 10.0), [0, 0]);
    }

    #[test]
    fn max_between_spans_slots_and_clamps() {
        let t = TrackLevels { name: "x".into(), peaks: vec![[1, 9], [7, 2], [3, 3]] };
        assert_eq!(t.max_between(20, 0.0, 0.04), [7, 9]);
        assert_eq!(t.max_between(20, 0.05, 10.0), [3, 3]);
        assert_eq!(t.max_between(20, 5.0, 6.0), [0, 0]);
    }

    #[test]
    fn bytes_round_trip_and_reject_damage() {
        let map = LevelMap {
            slot_ms: 20,
            tracks: vec![TrackLevels { name: "Microphone".into(), peaks: vec![[1, 2], [3, 4]] }],
        };
        let bytes = map.to_bytes();
        assert_eq!(LevelMap::from_bytes(&bytes), Some(map));
        assert_eq!(LevelMap::from_bytes(&bytes[..bytes.len() - 1]), None);
        assert_eq!(LevelMap::from_bytes(&[bytes.as_slice(), &[0]].concat()), None);
        assert_eq!(LevelMap::from_bytes(b"NOPE"), None);
    }
}
