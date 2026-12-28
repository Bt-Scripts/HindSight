use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use crossbeam_channel::{Receiver, Sender, unbounded};

use super::error::{LibraryError, LibraryResult};
use super::level_decode::decode_levels;
use super::levels::LevelMap;
use super::scan::ClipEntry;
use super::thumb_key::{cache_key, key_for_file};

pub type Decode = Arc<dyn Fn(&Path, &AtomicBool) -> LibraryResult<LevelMap> + Send + Sync>;

const MEMORY_CAPACITY: usize = 4;
const EXTENSION: &str = "levels";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelsReady(pub PathBuf);

struct Remembered {
    path: PathBuf,
    key: u64,
    map: Arc<LevelMap>,
}

#[derive(Default)]
struct State {
    pending: Option<PathBuf>,
    in_flight: Option<PathBuf>,
    memory: VecDeque<Remembered>,
    failed: HashSet<(PathBuf, u64)>,
    prune: Option<HashSet<u64>>,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    cancel: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

enum Job {
    Make(PathBuf),
    Prune(HashSet<u64>),
}

pub struct LevelCache {
    shared: Arc<Shared>,
    events: Receiver<LevelsReady>,
    thread: Option<JoinHandle<()>>,
}

impl LevelCache {
    pub fn new(dir: &Path) -> LibraryResult<LevelCache> {
        Self::with_decoder(dir, Arc::new(|path: &Path, cancel: &AtomicBool| decode_levels(path, cancel)))
    }

    pub(crate) fn with_decoder(dir: &Path, decode: Decode) -> LibraryResult<LevelCache> {
        fs::create_dir_all(dir).map_err(LibraryError::io(dir))?;
        let shared = Arc::new(Shared { state: Mutex::new(State::default()), wake: Condvar::new(), cancel: AtomicBool::new(false) });
        let (sender, events) = unbounded();
        let worker = Worker { shared: Arc::clone(&shared), sender, dir: dir.to_path_buf(), decode };
        let thread = thread::Builder::new()
            .name("hindsight-levels".into())
            .spawn(move || worker.run())
            .map_err(LibraryError::Spawn)?;
        Ok(LevelCache { shared, events, thread: Some(thread) })
    }

    pub fn get(&self, path: &Path) -> Option<Arc<LevelMap>> {
        let key = key_for_file(path).ok()?;
        let mut state = self.shared.lock();
        if let Some(at) = state.memory.iter().position(|r| r.path == path && r.key == key) {
            let found = state.memory.remove(at)?;
            let map = Arc::clone(&found.map);
            state.memory.push_front(found);
            return Some(map);
        }
        let busy = state.in_flight.as_deref() == Some(path);
        if state.in_flight.is_some() && !busy {
            self.shared.cancel.store(true, Ordering::SeqCst);
        }
        if !busy && !state.failed.contains(&(path.to_path_buf(), key)) {
            state.pending = Some(path.to_path_buf());
            drop(state);
            self.shared.wake.notify_one();
        }
        None
    }

    pub fn release(&self, path: &Path) {
        let mut state = self.shared.lock();
        if state.pending.as_deref() == Some(path) {
            state.pending = None;
        }
        if state.in_flight.as_deref() != Some(path) {
            return;
        }
        self.shared.cancel.store(true, Ordering::SeqCst);
        let _released = self
            .shared
            .wake
            .wait_while(state, |s| s.in_flight.as_deref() == Some(path))
            .unwrap_or_else(PoisonError::into_inner);
    }

    pub fn events(&self) -> Receiver<LevelsReady> {
        self.events.clone()
    }

    pub fn prune(&self, clips: &[ClipEntry]) {
        let live_paths: HashSet<&Path> = clips.iter().map(|c| c.path.as_path()).collect();
        let live_keys: HashSet<u64> = clips.iter().map(|c| cache_key(&c.path, c.bytes, c.modified)).collect();
        let mut state = self.shared.lock();
        state.memory.retain(|r| live_paths.contains(r.path.as_path()));
        state.failed.retain(|(p, _)| live_paths.contains(p.as_path()));
        state.prune = Some(live_keys);
        drop(state);
        self.shared.wake.notify_one();
    }
}

impl Drop for LevelCache {
    fn drop(&mut self) {
        self.shared.lock().shutdown = true;
        self.shared.cancel.store(true, Ordering::SeqCst);
        self.shared.wake.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    shared: Arc<Shared>,
    sender: Sender<LevelsReady>,
    dir: PathBuf,
    decode: Decode,
}

impl Worker {
    fn run(self) {
        while let Some(job) = self.next_job() {
            match job {
                Job::Make(path) => {
                    let result = self.make(&path);
                    self.finish(path, result);
                }
                Job::Prune(live) => prune_files(&self.dir, &live),
            }
        }
    }

    fn next_job(&self) -> Option<Job> {
        let mut state = self.shared.lock();
        loop {
            if state.shutdown {
                return None;
            }
            if let Some(path) = state.pending.take() {
                self.shared.cancel.store(false, Ordering::SeqCst);
                state.in_flight = Some(path.clone());
                return Some(Job::Make(path));
            }
            if let Some(live) = state.prune.take() {
                return Some(Job::Prune(live));
            }
            state = self.shared.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn make(&self, path: &Path) -> LibraryResult<(u64, LevelMap)> {
        let key = key_for_file(path)?;
        let file = self.dir.join(format!("{key:016x}.{EXTENSION}"));
        if let Some(map) = fs::read(&file).ok().and_then(|bytes| LevelMap::from_bytes(&bytes)) {
            return Ok((key, map));
        }
        let map = (self.decode)(path, &self.shared.cancel)?;
        let tmp = file.with_extension("levels.tmp");
        let written = fs::write(&tmp, map.to_bytes()).and_then(|()| fs::rename(&tmp, &file));
        if let Err(e) = written {
            tracing::warn!("saving audio levels for {}: {e}", path.display());
            let _ = fs::remove_file(&tmp);
        }
        Ok((key, map))
    }

    fn finish(&self, path: PathBuf, result: LibraryResult<(u64, LevelMap)>) {
        let mut state = self.shared.lock();
        state.in_flight = None;
        match result {
            Ok((key, map)) => {
                state.memory.retain(|r| r.path != path);
                state.memory.push_front(Remembered { path: path.clone(), key, map: Arc::new(map) });
                state.memory.truncate(MEMORY_CAPACITY);
                drop(state);
                self.shared.wake.notify_all();
                let _ = self.sender.send(LevelsReady(path));
            }
            Err(LibraryError::Aborted) => {
                drop(state);
                self.shared.wake.notify_all();
            }
            Err(e) => {
                tracing::warn!("reading audio levels for {}: {e}", path.display());
                if let Ok(key) = key_for_file(&path) {
                    state.failed.insert((path, key));
                }
                drop(state);
                self.shared.wake.notify_all();
            }
        }
    }
}

fn prune_files(dir: &Path, live: &HashSet<u64>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let stale = path.extension().is_some_and(|e| e == EXTENSION)
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| u64::from_str_radix(s, 16).ok())
                .is_some_and(|key| !live.contains(&key));
        if stale {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use crate::library::levels::TrackLevels;

    const WAIT: Duration = Duration::from_secs(5);

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hindsight-levels-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("cache")).expect("dir");
        dir
    }

    fn sample_map() -> LevelMap {
        LevelMap { slot_ms: 20, tracks: vec![TrackLevels { name: "Desktop Audio".into(), peaks: vec![[10, 20], [30, 40]] }] }
    }

    fn counting(calls: Arc<AtomicUsize>, result: fn() -> LibraryResult<LevelMap>) -> Decode {
        Arc::new(move |_: &Path, _: &AtomicBool| {
            calls.fetch_add(1, Ordering::SeqCst);
            result()
        })
    }

    fn slow(started: Arc<AtomicUsize>, saw_cancel: Arc<AtomicBool>) -> Decode {
        Arc::new(move |_: &Path, cancel: &AtomicBool| {
            started.fetch_add(1, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if cancel.load(Ordering::SeqCst) {
                    saw_cancel.store(true, Ordering::SeqCst);
                    return Err(LibraryError::Aborted);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(sample_map())
        })
    }

    #[test]
    fn dropping_the_cache_cancels_a_running_decode() {
        let dir = temp_dir("drop");
        let clip = dir.join("clip.mp4");
        fs::write(&clip, b"long clip").expect("clip");
        let (started, saw_cancel) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let cache = LevelCache::with_decoder(&dir.join("cache"), slow(started.clone(), saw_cancel.clone())).expect("cache");
        let _ = cache.get(&clip);
        wait_calls(&started, 1);
        let began = Instant::now();
        drop(cache);
        assert!(began.elapsed() < Duration::from_secs(1), "drop took {:?}", began.elapsed());
        assert!(saw_cancel.load(Ordering::SeqCst));
    }

    #[test]
    fn release_cancels_a_running_decode_of_that_clip_and_waits_for_it() {
        let dir = temp_dir("release");
        let clip = dir.join("clip.mp4");
        fs::write(&clip, b"long clip").expect("clip");
        let (started, saw_cancel) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let cache = LevelCache::with_decoder(&dir.join("cache"), slow(started.clone(), saw_cancel.clone())).expect("cache");
        let _ = cache.get(&clip);
        wait_calls(&started, 1);
        let began = Instant::now();
        cache.release(&clip);
        assert!(began.elapsed() < Duration::from_secs(1), "release took {:?}", began.elapsed());
        assert!(saw_cancel.load(Ordering::SeqCst));
        let _ = cache.get(&clip);
        wait_calls(&started, 2);
        assert_eq!(started.load(Ordering::SeqCst), 2, "a cancelled decode is not remembered as failed");
    }

    #[test]
    fn opening_another_clip_cancels_the_running_decode() {
        let dir = temp_dir("switch");
        let (first, second) = (dir.join("a.mp4"), dir.join("b.mp4"));
        fs::write(&first, b"a").expect("a");
        fs::write(&second, b"b").expect("b");
        let (started, saw_cancel) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let cache = LevelCache::with_decoder(&dir.join("cache"), slow(started.clone(), saw_cancel.clone())).expect("cache");
        let _ = cache.get(&first);
        wait_calls(&started, 1);
        let began = Instant::now();
        let _ = cache.get(&second);
        wait_calls(&started, 2);
        assert!(began.elapsed() < Duration::from_secs(1));
        assert!(saw_cancel.load(Ordering::SeqCst));
    }

    fn wait_ready(cache: &LevelCache, path: &Path) {
        let events = cache.events();
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if let Ok(LevelsReady(ready)) = events.recv_timeout(Duration::from_millis(100))
                && ready == path
            {
                return;
            }
        }
        panic!("no LevelsReady for {}", path.display());
    }

    fn wait_calls(calls: &AtomicUsize, at_least: usize) {
        let deadline = Instant::now() + WAIT;
        while calls.load(Ordering::SeqCst) < at_least && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn decodes_once_then_serves_from_memory_and_disk() {
        let dir = temp_dir("once");
        let clip = dir.join("clip.mp4");
        fs::write(&clip, b"clip bytes").expect("clip");
        let calls = Arc::new(AtomicUsize::new(0));
        let cache = LevelCache::with_decoder(&dir.join("cache"), counting(calls.clone(), || Ok(sample_map()))).expect("cache");
        assert!(cache.get(&clip).is_none());
        wait_ready(&cache, &clip);
        assert_eq!(cache.get(&clip).as_deref(), Some(&sample_map()));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        drop(cache);

        let fresh_calls = Arc::new(AtomicUsize::new(0));
        let fresh = LevelCache::with_decoder(&dir.join("cache"), counting(fresh_calls.clone(), || Ok(sample_map()))).expect("cache");
        let _ = fresh.get(&clip);
        wait_ready(&fresh, &clip);
        assert_eq!(fresh.get(&clip).as_deref(), Some(&sample_map()));
        assert_eq!(fresh_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_failed_decode_is_not_retried() {
        let dir = temp_dir("failed");
        let clip = dir.join("clip.mp4");
        fs::write(&clip, b"not really a clip").expect("clip");
        let calls = Arc::new(AtomicUsize::new(0));
        let cache = LevelCache::with_decoder(&dir.join("cache"), counting(calls.clone(), || Err(LibraryError::Probe("no audio")))).expect("cache");
        assert!(cache.get(&clip).is_none());
        wait_calls(&calls, 1);
        std::thread::sleep(Duration::from_millis(100));
        for _ in 0..5 {
            assert!(cache.get(&clip).is_none());
        }
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_clip_without_audio_gives_an_empty_map() {
        let dir = temp_dir("silent");
        let clip = dir.join("clip.mp4");
        fs::write(&clip, b"video only").expect("clip");
        let calls = Arc::new(AtomicUsize::new(0));
        let empty = || Ok(LevelMap { slot_ms: 20, tracks: Vec::new() });
        let cache = LevelCache::with_decoder(&dir.join("cache"), counting(calls, empty)).expect("cache");
        let _ = cache.get(&clip);
        wait_ready(&cache, &clip);
        assert!(cache.get(&clip).expect("map").tracks.is_empty());
    }

    #[test]
    fn a_changed_file_gets_a_new_map() {
        let dir = temp_dir("changed");
        let clip = dir.join("clip.mp4");
        fs::write(&clip, b"first").expect("clip");
        let calls = Arc::new(AtomicUsize::new(0));
        let cache = LevelCache::with_decoder(&dir.join("cache"), counting(calls.clone(), || Ok(sample_map()))).expect("cache");
        let _ = cache.get(&clip);
        wait_ready(&cache, &clip);
        fs::write(&clip, b"trimmed and much longer").expect("rewrite");
        assert!(cache.get(&clip).is_none());
        wait_ready(&cache, &clip);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_damaged_cache_file_is_decoded_again() {
        let dir = temp_dir("damaged");
        let clip = dir.join("clip.mp4");
        fs::write(&clip, b"clip").expect("clip");
        let key = key_for_file(&clip).expect("key");
        fs::write(dir.join("cache").join(format!("{key:016x}.levels")), b"garbage").expect("garbage");
        let calls = Arc::new(AtomicUsize::new(0));
        let cache = LevelCache::with_decoder(&dir.join("cache"), counting(calls.clone(), || Ok(sample_map()))).expect("cache");
        let _ = cache.get(&clip);
        wait_ready(&cache, &clip);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(cache.get(&clip).as_deref(), Some(&sample_map()));
    }

    #[test]
    fn prune_removes_files_for_clips_that_are_gone() {
        let dir = temp_dir("prune");
        let clip = dir.join("clip.mp4");
        fs::write(&clip, b"clip").expect("clip");
        let cache = LevelCache::with_decoder(&dir.join("cache"), counting(Arc::new(AtomicUsize::new(0)), || Ok(sample_map()))).expect("cache");
        let _ = cache.get(&clip);
        wait_ready(&cache, &clip);
        let file = dir.join("cache").join(format!("{:016x}.levels", key_for_file(&clip).expect("key")));
        assert!(file.exists());
        cache.prune(&[]);
        let deadline = Instant::now() + WAIT;
        while file.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!file.exists());
    }
}
