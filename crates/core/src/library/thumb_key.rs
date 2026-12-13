use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::error::{LibraryError, LibraryResult};

pub const THUMB_WIDTH: u32 = 384;
pub const THUMB_HEIGHT: u32 = 216;
const CACHE_EXTENSION: &str = "jpg";
const TEMP_SUFFIX: &str = ".jpg.tmp";
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
const KEY_HEX_DIGITS: usize = 16;

fn fnv1a(hash: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(hash, |h, &b| (h ^ u64::from(b)).wrapping_mul(FNV_PRIME))
}

pub fn cache_key(path: &Path, bytes: u64, modified: SystemTime) -> u64 {
    let lowered = path.to_string_lossy().to_lowercase();
    let mut hash = lowered
        .encode_utf16()
        .fold(FNV_OFFSET, |h, unit| fnv1a(h, &unit.to_le_bytes()));
    let nanos = modified
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    hash = fnv1a(hash, &bytes.to_le_bytes());
    hash = fnv1a(hash, &nanos.to_le_bytes());
    hash = fnv1a(hash, &THUMB_WIDTH.to_le_bytes());
    fnv1a(hash, &THUMB_HEIGHT.to_le_bytes())
}

pub fn key_for_file(path: &Path) -> LibraryResult<u64> {
    let metadata = fs::metadata(path).map_err(LibraryError::io(path))?;
    let modified = metadata.modified().map_err(LibraryError::io(path))?;
    Ok(cache_key(path, metadata.len(), modified))
}

pub fn cache_path(cache_dir: &Path, key: u64) -> PathBuf {
    cache_dir.join(format!("{key:016x}.{CACHE_EXTENSION}"))
}

pub fn temp_path(cache_dir: &Path, key: u64) -> PathBuf {
    cache_dir.join(format!("{key:016x}{TEMP_SUFFIX}"))
}

pub fn key_from_name(name: &str) -> Option<u64> {
    let stem = name.strip_suffix(".jpg")?;
    if stem.len() != KEY_HEX_DIGITS {
        return None;
    }
    u64::from_str_radix(stem, 16).ok()
}

pub fn stale_files(names: &[String], live: &HashSet<u64>) -> Vec<String> {
    names
        .iter()
        .filter(|name| {
            if name.ends_with(TEMP_SUFFIX) {
                return true;
            }
            key_from_name(name).is_some_and(|key| !live.contains(&key))
        })
        .cloned()
        .collect()
}

pub fn prune_cache(cache_dir: &Path, live: &HashSet<u64>) -> LibraryResult<usize> {
    let names: Vec<String> = match fs::read_dir(cache_dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(LibraryError::io(cache_dir)(error)),
    };
    let stale = stale_files(&names, live);
    let removed = stale
        .iter()
        .filter(|name| fs::remove_file(cache_dir.join(name)).is_ok())
        .count();
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::test_support::TempDir;
    use std::time::Duration;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn key_changes_with_path_size_and_mtime() {
        let base = cache_key(Path::new("C:\\Clips\\a.mp4"), 100, at(5));
        assert_eq!(base, cache_key(Path::new("C:\\Clips\\a.mp4"), 100, at(5)));
        assert_eq!(base, cache_key(Path::new("c:\\clips\\A.MP4"), 100, at(5)));
        assert_ne!(base, cache_key(Path::new("C:\\Clips\\b.mp4"), 100, at(5)));
        assert_ne!(base, cache_key(Path::new("C:\\Clips\\a.mp4"), 101, at(5)));
        assert_ne!(base, cache_key(Path::new("C:\\Clips\\a.mp4"), 100, at(6)));
    }

    #[test]
    fn key_is_stable_across_runs() {
        assert_eq!(
            cache_key(Path::new("C:\\x.mp4"), 1, UNIX_EPOCH),
            0x03e6_c97b_236c_2d79
        );
    }

    #[test]
    fn cache_names_round_trip() {
        let path = cache_path(Path::new("cache"), 0xAB);
        let name = path.file_name().unwrap().to_str().unwrap();
        assert_eq!(name, "00000000000000ab.jpg");
        assert_eq!(key_from_name(name), Some(0xAB));
        assert_eq!(key_from_name("ab.jpg"), None);
        assert_eq!(key_from_name("zzzzzzzzzzzzzzzz.jpg"), None);
        assert_eq!(key_from_name("00000000000000ab.png"), None);
    }

    #[test]
    fn stale_files_keep_live_keys_and_foreign_files() {
        let live: HashSet<u64> = [1u64, 2].into_iter().collect();
        let names: Vec<String> = [
            "0000000000000001.jpg",
            "0000000000000002.jpg",
            "0000000000000003.jpg",
            "0000000000000004.jpg.tmp",
            "desktop.ini",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            stale_files(&names, &live),
            vec!["0000000000000003.jpg", "0000000000000004.jpg.tmp"]
        );
    }

    #[test]
    fn prune_removes_only_stale_entries_on_disk() {
        let dir = TempDir::new();
        let keep = cache_path(dir.path(), 7);
        let drop_me = cache_path(dir.path(), 8);
        let other = dir.path().join("readme.txt");
        for path in [&keep, &drop_me, &other] {
            fs::write(path, b"x").unwrap();
        }
        let live: HashSet<u64> = [7u64].into_iter().collect();
        assert_eq!(prune_cache(dir.path(), &live).unwrap(), 1);
        assert!(keep.exists() && other.exists() && !drop_me.exists());
        assert_eq!(prune_cache(&dir.path().join("none"), &live).unwrap(), 0);
    }
}
