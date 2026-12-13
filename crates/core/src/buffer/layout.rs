use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::error::BufferError;
use super::index::{ChunkIndex, ChunkKey, ChunkMeta, TrackId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkFile {
    Video,
    Audio(u8),
    Index,
}

impl ChunkFile {
    pub fn for_track(track: TrackId) -> ChunkFile {
        match track {
            TrackId::Video => ChunkFile::Video,
            TrackId::Audio(n) => ChunkFile::Audio(n),
        }
    }

    fn extension(self) -> String {
        match self {
            ChunkFile::Video => "v".to_string(),
            ChunkFile::Audio(n) => format!("a{}", u16::from(n) + 1),
            ChunkFile::Index => "idx".to_string(),
        }
    }

    fn from_extension(ext: &str) -> Option<ChunkFile> {
        match ext {
            "v" => Some(ChunkFile::Video),
            "idx" => Some(ChunkFile::Index),
            _ => {
                let digits = ext.strip_prefix('a')?;
                let number: u8 = parse_digits(digits)?;
                number.checked_sub(1).map(ChunkFile::Audio)
            }
        }
    }
}

pub fn chunk_file_name(key: ChunkKey, file: ChunkFile) -> String {
    format!("e{:04}_{:08}.{}", key.epoch, key.seq, file.extension())
}

pub fn chunk_path(dir: &Path, key: ChunkKey, file: ChunkFile) -> PathBuf {
    dir.join(chunk_file_name(key, file))
}

pub fn index_temp_path(dir: &Path, key: ChunkKey) -> PathBuf {
    let mut name = chunk_file_name(key, ChunkFile::Index);
    name.push_str(".tmp");
    dir.join(name)
}

pub fn parse_chunk_name(name: &str) -> Option<(ChunkKey, ChunkFile)> {
    let rest = name.strip_prefix('e')?;
    let (epoch, rest) = rest.split_once('_')?;
    let (seq, ext) = rest.split_once('.')?;
    let key = ChunkKey {
        epoch: parse_digits(epoch)?,
        seq: parse_digits(seq)?,
    };
    Some((key, ChunkFile::from_extension(ext)?))
}

fn parse_digits<T: std::str::FromStr>(text: &str) -> Option<T> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

pub fn scan_sealed(dir: &Path) -> Result<Vec<ChunkKey>, BufferError> {
    let entries = fs::read_dir(dir).map_err(BufferError::io(dir))?;
    let mut keys = Vec::new();
    for entry in entries {
        let entry = entry.map_err(BufferError::io(dir))?;
        let name = entry.file_name();
        let parsed = name.to_str().and_then(parse_chunk_name);
        if let Some((key, ChunkFile::Index)) = parsed {
            keys.push(key);
        }
    }
    keys.sort_unstable();
    keys.dedup();
    Ok(keys)
}

pub fn read_index(dir: &Path, key: ChunkKey) -> Result<ChunkIndex, BufferError> {
    let path = chunk_path(dir, key, ChunkFile::Index);
    let bytes = fs::read(&path).map_err(BufferError::io(&path))?;
    Ok(ChunkIndex::decode(&bytes)?)
}

pub fn load_sealed_metas(dir: &Path) -> Result<Vec<ChunkMeta>, BufferError> {
    scan_sealed(dir)?
        .into_iter()
        .map(|key| read_index(dir, key).map(|index| index.meta()))
        .collect()
}

pub fn remove_chunk(dir: &Path, key: ChunkKey, audio_tracks: u8) -> Result<(), BufferError> {
    let files = std::iter::once(ChunkFile::Index)
        .chain(std::iter::once(ChunkFile::Video))
        .chain((0..audio_tracks).map(ChunkFile::Audio));
    for file in files {
        let path = chunk_path(dir, key, file);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(BufferError::io(&path)(e)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::test_support::TempDir;

    const KEY: ChunkKey = ChunkKey { epoch: 2, seq: 345 };

    #[test]
    fn names_follow_the_documented_format() {
        assert_eq!(chunk_file_name(KEY, ChunkFile::Video), "e0002_00000345.v");
        assert_eq!(
            chunk_file_name(KEY, ChunkFile::Audio(0)),
            "e0002_00000345.a1"
        );
        assert_eq!(
            chunk_file_name(KEY, ChunkFile::Audio(1)),
            "e0002_00000345.a2"
        );
        assert_eq!(chunk_file_name(KEY, ChunkFile::Index), "e0002_00000345.idx");
    }

    #[test]
    fn names_parse_back() {
        for file in [
            ChunkFile::Video,
            ChunkFile::Audio(0),
            ChunkFile::Audio(1),
            ChunkFile::Index,
        ] {
            let name = chunk_file_name(KEY, file);
            assert_eq!(parse_chunk_name(&name), Some((KEY, file)));
        }
    }

    #[test]
    fn large_numbers_round_trip() {
        let key = ChunkKey {
            epoch: 123_456,
            seq: 9_876_543_210,
        };
        let name = chunk_file_name(key, ChunkFile::Video);
        assert_eq!(parse_chunk_name(&name), Some((key, ChunkFile::Video)));
    }

    #[test]
    fn foreign_names_are_rejected() {
        for name in [
            "",
            "e0002_00000345",
            "e0002_00000345.",
            "e0002_00000345.txt",
            "e0002_00000345.a0",
            "e0002_00000345.a",
            "e0002_00000345.idx.tmp",
            "x0002_00000345.v",
            "e00x2_00000345.v",
            "e0002_-0000345.v",
            "e_00000345.v",
            "e0002_.v",
            "e0002_00000345.a999",
        ] {
            assert_eq!(parse_chunk_name(name), None, "{name}");
        }
    }

    #[test]
    fn temp_index_path_is_not_a_sealed_name() {
        let temp = index_temp_path(Path::new("d"), KEY);
        let name = temp.file_name().and_then(|n| n.to_str()).unwrap_or("");
        assert_eq!(parse_chunk_name(name), None);
    }

    #[test]
    fn scan_lists_only_sealed_chunks_sorted() {
        let dir = TempDir::new();
        let sealed = [
            ChunkKey { epoch: 1, seq: 5 },
            ChunkKey { epoch: 0, seq: 9 },
            ChunkKey { epoch: 1, seq: 2 },
        ];
        for key in sealed {
            fs::write(chunk_path(dir.path(), key, ChunkFile::Index), b"x").unwrap();
            fs::write(chunk_path(dir.path(), key, ChunkFile::Video), b"x").unwrap();
        }
        let live = ChunkKey { epoch: 1, seq: 6 };
        fs::write(chunk_path(dir.path(), live, ChunkFile::Video), b"x").unwrap();
        fs::write(index_temp_path(dir.path(), live), b"x").unwrap();
        fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        let found = scan_sealed(dir.path()).unwrap();
        assert_eq!(
            found,
            vec![
                ChunkKey { epoch: 0, seq: 9 },
                ChunkKey { epoch: 1, seq: 2 },
                ChunkKey { epoch: 1, seq: 5 },
            ]
        );
    }

    #[test]
    fn scan_of_missing_directory_is_an_error() {
        let dir = TempDir::new();
        assert!(scan_sealed(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn remove_chunk_deletes_all_files_and_tolerates_missing_ones() {
        let dir = TempDir::new();
        for file in [ChunkFile::Index, ChunkFile::Video, ChunkFile::Audio(0)] {
            fs::write(chunk_path(dir.path(), KEY, file), b"x").unwrap();
        }
        remove_chunk(dir.path(), KEY, 2).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        remove_chunk(dir.path(), KEY, 2).unwrap();
    }
}
