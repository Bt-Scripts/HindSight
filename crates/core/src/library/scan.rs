use std::fs::{self, DirEntry, Metadata};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::error::{LibraryError, LibraryResult};
use super::probe::probe_file;

const CLIP_EXTENSION: &str = "mp4";
const HIDDEN_PREFIXES: [char; 2] = ['.', '~'];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipEntry {
    pub path: PathBuf,
    pub title: String,
    pub created: SystemTime,
    pub modified: SystemTime,
    pub bytes: u64,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
}

pub fn is_clip_name(name: &str) -> bool {
    if name.starts_with(HIDDEN_PREFIXES) {
        return false;
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) => !stem.is_empty() && ext.eq_ignore_ascii_case(CLIP_EXTENSION),
        None => false,
    }
}

pub fn scan_clips(dir: &Path) -> LibraryResult<Vec<ClipEntry>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(LibraryError::io(dir)(error)),
    };
    let mut clips: Vec<ClipEntry> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| clip_from_entry(&entry))
        .collect();
    sort_newest_first(&mut clips);
    Ok(clips)
}

pub fn clip_entry(path: &Path) -> LibraryResult<ClipEntry> {
    let metadata = fs::metadata(path).map_err(LibraryError::io(path))?;
    Ok(build_entry(path.to_path_buf(), &metadata))
}

pub fn sort_newest_first(clips: &mut [ClipEntry]) {
    clips.sort_by(|a, b| {
        b.created
            .cmp(&a.created)
            .then_with(|| a.title.cmp(&b.title))
    });
}

fn clip_from_entry(entry: &DirEntry) -> Option<ClipEntry> {
    let name = entry.file_name();
    if !is_clip_name(name.to_str()?) {
        return None;
    }
    let metadata = entry.metadata().ok()?;
    metadata
        .is_file()
        .then(|| build_entry(entry.path(), &metadata))
}

fn build_entry(path: PathBuf, metadata: &Metadata) -> ClipEntry {
    let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let created = metadata.created().unwrap_or(modified);
    let info = probe_file(&path).unwrap_or_default();
    let title = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    ClipEntry {
        title,
        created,
        modified,
        bytes: metadata.len(),
        duration_ms: info.duration_ms,
        width: info.width,
        height: info.height,
        path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::test_support::TempDir;
    use crate::library::fixtures::{HEIGHT, WIDTH, expected_duration_ms, write_synthetic_clip};

    #[test]
    fn clip_names_need_an_mp4_extension() {
        assert!(is_clip_name("Valorant 2026-01-01 12-00-00.mp4"));
        assert!(is_clip_name("SHOUT.MP4"));
        assert!(is_clip_name("a.b.Mp4"));
        assert!(!is_clip_name("clip.mp4.partial"));
        assert!(!is_clip_name("clip.mov"));
        assert!(!is_clip_name("clip.tmp"));
        assert!(!is_clip_name("mp4"));
        assert!(!is_clip_name(".mp4"));
        assert!(!is_clip_name(".hidden.mp4"));
        assert!(!is_clip_name("~temp.mp4"));
    }

    #[test]
    fn scan_lists_only_finished_clips_with_probe_data() {
        let dir = TempDir::new();
        let clip = write_synthetic_clip(dir.path(), "Match point.mp4", 1, 3);
        fs::write(dir.path().join("Next.mp4.partial"), b"half written").unwrap();
        fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        fs::write(dir.path().join("~lock.mp4"), b"x").unwrap();
        fs::create_dir(dir.path().join("folder.mp4")).unwrap();
        let clips = scan_clips(dir.path()).unwrap();
        assert_eq!(clips.len(), 1);
        let entry = &clips[0];
        assert_eq!(entry.path, clip);
        assert_eq!(entry.title, "Match point");
        assert_eq!(entry.bytes, fs::metadata(&clip).unwrap().len());
        assert_eq!(entry.duration_ms, expected_duration_ms(3));
        assert_eq!((entry.width, entry.height), (WIDTH, HEIGHT));
        assert!(entry.created <= SystemTime::now());
    }

    #[test]
    fn unreadable_mp4_is_listed_with_zero_probe_fields() {
        let dir = TempDir::new();
        fs::write(dir.path().join("broken.mp4"), b"not an mp4 at all").unwrap();
        let clips = scan_clips(dir.path()).unwrap();
        assert_eq!(clips.len(), 1);
        assert_eq!((clips[0].duration_ms, clips[0].width), (0, 0));
        assert_eq!(clips[0].bytes, 17);
    }

    #[test]
    fn missing_folder_is_empty_not_an_error() {
        let dir = TempDir::new();
        let clips = scan_clips(&dir.path().join("absent")).unwrap();
        assert!(clips.is_empty());
    }

    #[test]
    fn newest_clips_come_first() {
        let base = SystemTime::UNIX_EPOCH;
        let entry = |title: &str, secs: u64| ClipEntry {
            path: PathBuf::from(format!("{title}.mp4")),
            title: title.to_string(),
            created: base + std::time::Duration::from_secs(secs),
            modified: base,
            bytes: 0,
            duration_ms: 0,
            width: 0,
            height: 0,
        };
        let mut clips = vec![entry("old", 1), entry("new", 9), entry("mid", 5)];
        sort_newest_first(&mut clips);
        let titles: Vec<&str> = clips.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, vec!["new", "mid", "old"]);
    }
}
