const CONTAINERS: [&[u8; 4]; 7] = [
    b"moov", b"trak", b"edts", b"mdia", b"minf", b"dinf", b"stbl",
];
const VISUAL_ENTRY_HEADER: usize = 78;
const AUDIO_ENTRY_HEADER: usize = 28;

#[derive(Clone, Copy, Debug)]
pub struct BoxRef {
    pub kind: [u8; 4],
    pub start: usize,
    pub header: usize,
    pub end: usize,
}

impl BoxRef {
    pub fn payload(&self) -> std::ops::Range<usize> {
        self.start + self.header..self.end
    }
}

pub fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

pub fn be64(data: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(data[at..at + 8].try_into().unwrap())
}

pub fn boxes_in(data: &[u8], start: usize, end: usize) -> Vec<BoxRef> {
    let mut out = Vec::new();
    let mut at = start;
    while at < end {
        assert!(at + 8 <= end, "box header overruns parent at {at}");
        let size = be32(data, at) as usize;
        let kind: [u8; 4] = data[at + 4..at + 8].try_into().unwrap();
        let (header, total) = match size {
            1 => (16, be64(data, at + 8) as usize),
            n => (8, n),
        };
        assert!(total >= header, "box {kind:?} too small at {at}");
        assert!(at + total <= end, "box {kind:?} overruns parent at {at}");
        out.push(BoxRef {
            kind,
            start: at,
            header,
            end: at + total,
        });
        at += total;
    }
    assert_eq!(at, end, "children do not fill parent exactly");
    out
}

pub fn child(data: &[u8], parent: &BoxRef, skip: usize, kind: &[u8; 4]) -> BoxRef {
    let range = parent.payload();
    boxes_in(data, range.start + skip, range.end)
        .into_iter()
        .find(|b| &b.kind == kind)
        .unwrap_or_else(|| panic!("missing {}", String::from_utf8_lossy(kind)))
}

pub fn validate_tree(data: &[u8], node: &BoxRef) {
    if !CONTAINERS.contains(&&node.kind) {
        return;
    }
    let range = node.payload();
    for inner in boxes_in(data, range.start, range.end) {
        validate_tree(data, &inner);
    }
}

#[derive(Debug, Default)]
pub struct ParsedTrack {
    pub track_id: u32,
    pub handler: [u8; 4],
    pub name: String,
    pub timescale: u32,
    pub mdhd_duration: u32,
    pub tkhd_duration: u32,
    pub width: u32,
    pub height: u32,
    pub volume: u16,
    pub language: u16,
    pub elst: Vec<(u32, i32)>,
    pub stts: Vec<(u32, u32)>,
    pub stss: Option<Vec<u32>>,
    pub stsc: Vec<(u32, u32)>,
    pub sizes: Vec<u32>,
    pub offsets: Vec<u64>,
    pub offset_kind: [u8; 4],
    pub entry_kind: [u8; 4],
    pub avcc: Vec<u8>,
    pub esds: Vec<u8>,
}

impl ParsedTrack {
    pub fn media_duration(&self) -> u64 {
        self.stts
            .iter()
            .map(|&(c, d)| u64::from(c) * u64::from(d))
            .sum()
    }

    pub fn deltas(&self) -> Vec<u32> {
        self.stts
            .iter()
            .flat_map(|&(count, delta)| std::iter::repeat_n(delta, count as usize))
            .collect()
    }

    pub fn sample_ranges(&self) -> Vec<(u64, u32)> {
        let mut ranges = Vec::new();
        let mut next_size = 0;
        for (index, &offset) in self.offsets.iter().enumerate() {
            let chunk_number = index as u32 + 1;
            let per_chunk = self
                .stsc
                .iter()
                .take_while(|&&(first, _)| first <= chunk_number)
                .last()
                .map_or(0, |&(_, n)| n);
            let mut at = offset;
            for _ in 0..per_chunk {
                let size = self.sizes[next_size];
                ranges.push((at, size));
                at += u64::from(size);
                next_size += 1;
            }
        }
        assert_eq!(
            next_size,
            self.sizes.len(),
            "stsc does not cover every sample"
        );
        ranges
    }
}

#[derive(Debug)]
pub struct ParsedMp4 {
    pub brands: Vec<[u8; 4]>,
    pub top_level: Vec<[u8; 4]>,
    pub mvhd_timescale: u32,
    pub mvhd_duration: u32,
    pub next_track_id: u32,
    pub mdat: std::ops::Range<usize>,
    pub tracks: Vec<ParsedTrack>,
}

pub fn parse_mp4(data: &[u8]) -> ParsedMp4 {
    let top = boxes_in(data, 0, data.len());
    let ftyp = top.iter().find(|b| &b.kind == b"ftyp").expect("ftyp");
    let moov = *top.iter().find(|b| &b.kind == b"moov").expect("moov");
    let mdat = top.iter().find(|b| &b.kind == b"mdat").expect("mdat");
    validate_tree(data, &moov);
    let mvhd = child(data, &moov, 0, b"mvhd").payload();
    let tracks = boxes_in(data, moov.payload().start, moov.end)
        .iter()
        .filter(|b| &b.kind == b"trak")
        .map(|b| parse_track(data, b))
        .collect();
    ParsedMp4 {
        brands: data[ftyp.payload().start + 8..ftyp.end]
            .chunks(4)
            .map(|c| c.try_into().unwrap())
            .collect(),
        top_level: top.iter().map(|b| b.kind).collect(),
        mvhd_timescale: be32(data, mvhd.start + 12),
        mvhd_duration: be32(data, mvhd.start + 16),
        next_track_id: be32(data, mvhd.end - 4),
        mdat: mdat.payload(),
        tracks,
    }
}

fn parse_track(data: &[u8], trak: &BoxRef) -> ParsedTrack {
    let mut track = ParsedTrack::default();
    let tkhd = child(data, trak, 0, b"tkhd").payload();
    track.track_id = be32(data, tkhd.start + 12);
    track.tkhd_duration = be32(data, tkhd.start + 20);
    track.volume = u16::from_be_bytes([data[tkhd.start + 36], data[tkhd.start + 37]]);
    track.width = be32(data, tkhd.end - 8) >> 16;
    track.height = be32(data, tkhd.end - 4) >> 16;
    let elst = child(data, &child(data, trak, 0, b"edts"), 0, b"elst").payload();
    for n in 0..be32(data, elst.start + 4) as usize {
        let at = elst.start + 8 + n * 12;
        track.elst.push((be32(data, at), be32(data, at + 4) as i32));
    }
    let mdia = child(data, trak, 0, b"mdia");
    let mdhd = child(data, &mdia, 0, b"mdhd").payload();
    track.timescale = be32(data, mdhd.start + 12);
    track.mdhd_duration = be32(data, mdhd.start + 16);
    track.language = u16::from_be_bytes([data[mdhd.start + 20], data[mdhd.start + 21]]);
    let hdlr = child(data, &mdia, 0, b"hdlr").payload();
    track.handler = data[hdlr.start + 8..hdlr.start + 12].try_into().unwrap();
    let name = &data[hdlr.start + 24..hdlr.end];
    assert_eq!(name.last(), Some(&0));
    track.name = String::from_utf8_lossy(&name[..name.len() - 1]).to_string();
    let minf = child(data, &mdia, 0, b"minf");
    parse_stbl(data, &child(data, &minf, 0, b"stbl"), &mut track);
    track
}

fn table_words(data: &[u8], node: &BoxRef, skip: usize) -> Vec<u32> {
    let range = node.payload();
    data[range.start + skip..range.end]
        .chunks(4)
        .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
        .collect()
}

fn parse_stbl(data: &[u8], stbl: &BoxRef, track: &mut ParsedTrack) {
    let all = boxes_in(data, stbl.payload().start, stbl.end);
    let find = |kind: &[u8; 4]| all.iter().find(|b| &b.kind == kind).copied();
    let stsd = find(b"stsd").expect("stsd");
    let entry = boxes_in(data, stsd.payload().start + 8, stsd.end)[0];
    track.entry_kind = entry.kind;
    let skip = if &entry.kind == b"avc1" {
        VISUAL_ENTRY_HEADER
    } else {
        AUDIO_ENTRY_HEADER
    };
    let inner = boxes_in(data, entry.payload().start + skip, entry.end);
    let config = &inner[0];
    let bytes = data[config.payload()].to_vec();
    if &entry.kind == b"avc1" {
        track.avcc = bytes;
    } else {
        track.esds = bytes;
    }
    let stts = table_words(data, &find(b"stts").expect("stts"), 8);
    track.stts = stts.chunks(2).map(|c| (c[0], c[1])).collect();
    track.stss = find(b"stss").map(|b| table_words(data, &b, 8));
    let stsc = table_words(data, &find(b"stsc").expect("stsc"), 8);
    track.stsc = stsc.chunks(3).map(|c| (c[0], c[1])).collect();
    track.sizes = table_words(data, &find(b"stsz").expect("stsz"), 12);
    let offsets = find(b"stco")
        .or_else(|| find(b"co64"))
        .expect("stco or co64");
    track.offset_kind = offsets.kind;
    let at = offsets.payload().start + 8;
    track.offsets = if &offsets.kind == b"co64" {
        data[at..offsets.end]
            .chunks(8)
            .map(|c| u64::from_be_bytes(c.try_into().unwrap()))
            .collect()
    } else {
        table_words(data, &offsets, 8)
            .into_iter()
            .map(u64::from)
            .collect()
    };
}
