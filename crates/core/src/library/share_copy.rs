use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use super::error::{LibraryError, LibraryResult};
use super::thumb_key::key_for_file;
use crate::mp4::Mp4Error;
use crate::mp4::mixdown::{can_mix, mix_clip};
use crate::mp4::read::read_clip;

const KEEP_COPIES: usize = 3;
const KEEP_FOR: Duration = Duration::from_secs(24 * 60 * 60);

pub struct ShareCopies {
    dir: PathBuf,
    working: Mutex<()>,
    on_clipboard: Mutex<Option<PathBuf>>,
}

impl ShareCopies {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, working: Mutex::new(()), on_clipboard: Mutex::new(None) }
    }

    pub fn prepare(&self, clip: &Path) -> LibraryResult<PathBuf> {
        let _one_at_a_time = self.working.lock().unwrap_or_else(PoisonError::into_inner);
        if !needs_mix(clip)? {
            return Ok(clip.to_path_buf());
        }
        let name = clip.file_name().ok_or_else(|| LibraryError::BadPath(clip.to_path_buf()))?;
        let key = key_for_file(clip)?;
        let folder = self.folder(key);
        let copy = folder.join(name);
        if copy.is_file() {
            touch(&copy);
            return Ok(copy);
        }
        self.prune(KEEP_COPIES - 1, SystemTime::now());
        fs::create_dir_all(&folder).map_err(LibraryError::io(&folder))?;
        let made = mix_clip(clip, &copy).map_err(LibraryError::Mix).and_then(|_| match key_for_file(clip)? {
            now if now == key => Ok(copy),
            _ => Err(LibraryError::ClipChanged),
        });
        if made.is_err() {
            let _ = fs::remove_dir_all(&folder);
        }
        made
    }

    pub fn keep_for_clipboard(&self, file: &Path) {
        *self.on_clipboard.lock().unwrap_or_else(PoisonError::into_inner) = file.parent().map(Path::to_path_buf);
    }

    pub fn forget(&self, clip: &Path) {
        let Ok(_idle) = self.working.try_lock() else {
            return;
        };
        let Ok(folder) = key_for_file(clip).map(|key| self.folder(key)) else {
            return;
        };
        if folder.is_dir() && !self.is_on_clipboard(&folder) {
            remove(&folder);
        }
    }

    fn folder(&self, key: u64) -> PathBuf {
        self.dir.join(format!("{key:016x}"))
    }

    fn is_on_clipboard(&self, folder: &Path) -> bool {
        self.on_clipboard.lock().unwrap_or_else(PoisonError::into_inner).as_deref() == Some(folder)
    }

    pub fn prune_old(&self) {
        let _one_at_a_time = self.working.lock().unwrap_or_else(PoisonError::into_inner);
        self.prune(KEEP_COPIES, SystemTime::now());
    }

    fn prune(&self, keep: usize, now: SystemTime) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut folders: Vec<(SystemTime, PathBuf)> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| is_copy_folder(path) && !self.is_on_clipboard(path))
            .map(|path| (last_used(&path), path))
            .collect();
        folders.sort_by_key(|(used, _)| std::cmp::Reverse(*used));
        for (index, (used, folder)) in folders.iter().enumerate() {
            let old = now.duration_since(*used).is_ok_and(|age| age > KEEP_FOR);
            if index >= keep || old {
                remove(folder);
            }
        }
    }
}

fn remove(folder: &Path) {
    if let Err(e) = fs::remove_dir_all(folder) {
        tracing::warn!("removing share copy {}: {e}", folder.display());
    }
}

fn needs_mix(clip: &Path) -> LibraryResult<bool> {
    match read_clip(clip) {
        Ok(source) => Ok(can_mix(&source)),
        Err(e @ Mp4Error::Io { .. }) => Err(LibraryError::Mix(e)),
        Err(e) => {
            tracing::warn!("sharing {} as it is: {e}", clip.display());
            Ok(false)
        }
    }
}

fn is_copy_folder(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    name.len() == 16 && name.chars().all(|c| c.is_ascii_hexdigit()) && path.is_dir()
}

fn last_used(folder: &Path) -> SystemTime {
    let files = fs::read_dir(folder).into_iter().flatten().filter_map(Result::ok);
    files
        .filter_map(|file| file.metadata().and_then(|m| m.modified()).ok())
        .max()
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

fn touch(path: &Path) {
    let touched = File::options().write(true).open(path).and_then(|file| file.set_modified(SystemTime::now()));
    if let Err(e) = touched {
        tracing::debug!("refreshing {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::fixtures::write_synthetic_clip;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hindsight-copies-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_copy(dir: &Path, key: u64, age: Duration) -> PathBuf {
        let folder = dir.join(format!("{key:016x}"));
        fs::create_dir_all(&folder).unwrap();
        let file = File::create(folder.join("clip.mp4")).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
        folder
    }

    #[test]
    fn a_clip_with_one_track_or_none_is_shared_as_it_is() {
        let dir = temp_dir("single");
        let copies = ShareCopies::new(dir.join("share"));
        for tracks in [0, 1] {
            let clip = write_synthetic_clip(&dir, &format!("{tracks}.mp4"), tracks, 1);
            assert_eq!(copies.prepare(&clip).unwrap(), clip);
        }
        let other = dir.join("other.mp4");
        fs::write(&other, b"not an mp4").unwrap();
        assert_eq!(copies.prepare(&other).unwrap(), other);
        assert!(!dir.join("share").exists());
    }

    #[test]
    fn a_ready_copy_is_reused_until_the_clip_changes() {
        let dir = temp_dir("reuse");
        let copies = ShareCopies::new(dir.join("share"));
        let clip = write_synthetic_clip(&dir, "clip.mp4", 2, 1);
        let folder = dir.join("share").join(format!("{:016x}", key_for_file(&clip).unwrap()));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("clip.mp4"), b"ready").unwrap();
        assert_eq!(copies.prepare(&clip).unwrap(), folder.join("clip.mp4"));
        File::options().write(true).open(&clip).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
        assert_ne!(copies.prepare(&clip).ok(), Some(folder.join("clip.mp4")));
    }

    #[test]
    fn pruning_keeps_only_a_few_recent_copies_and_nothing_else_is_touched() {
        let dir = temp_dir("prune");
        let minute = Duration::from_secs(60);
        let newest = fake_copy(&dir, 1, minute);
        let recent = fake_copy(&dir, 2, minute * 2);
        let crowded_out = fake_copy(&dir, 3, minute * 3);
        let unrelated = dir.join("notes");
        fs::create_dir_all(&unrelated).unwrap();
        let copies = ShareCopies::new(dir.clone());
        copies.prune(2, SystemTime::now());
        assert!(newest.exists() && recent.exists() && unrelated.exists());
        assert!(!crowded_out.exists());
        copies.prune(2, SystemTime::now() + KEEP_FOR);
        assert!(!newest.exists() && !recent.exists() && unrelated.exists());
    }

    #[test]
    fn the_copy_on_the_clipboard_survives_until_another_replaces_it() {
        let dir = temp_dir("clipboard");
        let hour = Duration::from_secs(60 * 60);
        let pasted_later = fake_copy(&dir, 1, hour * 30);
        let next = fake_copy(&dir, 2, hour);
        let copies = ShareCopies::new(dir.clone());
        copies.keep_for_clipboard(&pasted_later.join("clip.mp4"));
        copies.prune(1, SystemTime::now());
        assert!(pasted_later.exists() && next.exists());
        copies.keep_for_clipboard(&next.join("clip.mp4"));
        copies.prune(1, SystemTime::now());
        assert!(!pasted_later.exists() && next.exists());
    }

    #[test]
    fn deleting_a_clip_removes_its_copy_unless_it_is_on_the_clipboard() {
        let dir = temp_dir("forget");
        let clip = dir.join("clip.mp4");
        fs::write(&clip, b"clip").unwrap();
        let copies = ShareCopies::new(dir.join("share"));
        let folder = fake_copy(&dir.join("share"), key_for_file(&clip).unwrap(), Duration::ZERO);
        copies.keep_for_clipboard(&folder.join("clip.mp4"));
        copies.forget(&clip);
        assert!(folder.exists());
        copies.keep_for_clipboard(&dir.join("other").join("clip.mp4"));
        copies.forget(&clip);
        assert!(!folder.exists() && clip.exists());
    }

    #[test]
    fn a_clip_that_cannot_be_opened_is_an_error_and_not_shared_unmixed() {
        let dir = temp_dir("unreadable");
        let copies = ShareCopies::new(dir.join("share"));
        assert!(copies.prepare(&dir.join("gone.mp4")).is_err());
    }

    #[test]
    #[ignore = "needs a real clip: set HINDSIGHT_TEST_CLIP and HINDSIGHT_TEST_OUT"]
    fn mixes_a_real_clip() {
        let clip = PathBuf::from(std::env::var("HINDSIGHT_TEST_CLIP").expect("HINDSIGHT_TEST_CLIP"));
        let out = PathBuf::from(std::env::var("HINDSIGHT_TEST_OUT").expect("HINDSIGHT_TEST_OUT"));
        let started = std::time::Instant::now();
        let copy = ShareCopies::new(out).prepare(&clip).expect("mix");
        println!("{} in {:?}", copy.display(), started.elapsed());
        assert_ne!(copy, clip);
    }
}
