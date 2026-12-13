use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use crossbeam_channel::{Receiver, Sender, unbounded};
use windows::Win32::Graphics::Imaging::IWICImagingFactory;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
};

use super::error::{LibraryError, LibraryResult};
use super::frame_grab::grab_frame;
use super::probe::probe_file;
use super::scan::ClipEntry;
use super::thumb_key::{
    THUMB_HEIGHT, THUMB_WIDTH, cache_key, cache_path, key_for_file, prune_cache, temp_path,
};
use super::thumb_queue::{MEMORY_CAPACITY, MemoryStore, QUEUE_CAPACITY, RequestQueue, Thumbnail};
use super::wic::{imaging_factory, load_jpeg, save_jpeg, scale_cover};
use super::win::ComScope;
use crate::audio::MfRuntime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbnailReady(pub PathBuf);

struct State {
    queue: RequestQueue,
    memory: MemoryStore,
    failed: HashSet<PathBuf>,
    in_flight: Option<PathBuf>,
    prune: Option<HashSet<u64>>,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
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

pub struct ThumbnailCache {
    shared: Arc<Shared>,
    events: Receiver<ThumbnailReady>,
    thread: Option<JoinHandle<()>>,
}

impl ThumbnailCache {
    pub fn new(cache_dir: &Path) -> LibraryResult<ThumbnailCache> {
        fs::create_dir_all(cache_dir).map_err(LibraryError::io(cache_dir))?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                queue: RequestQueue::new(QUEUE_CAPACITY),
                memory: MemoryStore::new(MEMORY_CAPACITY),
                failed: HashSet::new(),
                in_flight: None,
                prune: None,
                shutdown: false,
            }),
            wake: Condvar::new(),
        });
        let (sender, events) = unbounded();
        let worker = Worker {
            shared: Arc::clone(&shared),
            sender,
            cache_dir: cache_dir.to_path_buf(),
        };
        let thread = thread::Builder::new()
            .name("hindsight-thumbnails".into())
            .spawn(move || worker.run())
            .map_err(LibraryError::Spawn)?;
        Ok(ThumbnailCache {
            shared,
            events,
            thread: Some(thread),
        })
    }

    pub fn get(&self, path: &Path) -> Option<Thumbnail> {
        let mut state = self.shared.lock();
        if let Some(found) = state.memory.get(path) {
            return Some(found);
        }
        let busy = state.in_flight.as_deref() == Some(path);
        if !busy && !state.failed.contains(path) {
            state.queue.push(path);
            drop(state);
            self.shared.wake.notify_one();
        }
        None
    }

    pub fn events(&self) -> Receiver<ThumbnailReady> {
        self.events.clone()
    }

    pub fn prune(&self, clips: &[ClipEntry]) {
        let live_paths: HashSet<&Path> = clips.iter().map(|c| c.path.as_path()).collect();
        let live_keys: HashSet<u64> = clips
            .iter()
            .map(|c| cache_key(&c.path, c.bytes, c.modified))
            .collect();
        let mut state = self.shared.lock();
        state.memory.retain(|p| live_paths.contains(p));
        state.queue.retain(|p| live_paths.contains(p));
        state.failed.retain(|p| live_paths.contains(p.as_path()));
        state.prune = Some(live_keys);
        drop(state);
        self.shared.wake.notify_one();
    }

    pub fn forget(&self, path: &Path) {
        let mut state = self.shared.lock();
        state.memory.retain(|p| p != path);
        state.queue.retain(|p| p != path);
        state.failed.remove(path);
    }
}

impl Drop for ThumbnailCache {
    fn drop(&mut self) {
        self.shared.lock().shutdown = true;
        self.shared.wake.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    shared: Arc<Shared>,
    sender: Sender<ThumbnailReady>,
    cache_dir: PathBuf,
}

impl Worker {
    fn run(self) {
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
        let _com = ComScope::multi_threaded();
        let mut engine = Engine::new(self.cache_dir.clone());
        while let Some(job) = self.next_job() {
            match job {
                Job::Make(path) => {
                    let result = engine.thumbnail(&path);
                    self.finish(path, result);
                }
                Job::Prune(live) => {
                    let _ = prune_cache(&self.cache_dir, &live);
                }
            }
        }
    }

    fn next_job(&self) -> Option<Job> {
        let mut state = self.shared.lock();
        loop {
            if state.shutdown {
                return None;
            }
            if let Some(path) = state.queue.pop() {
                state.in_flight = Some(path.clone());
                return Some(Job::Make(path));
            }
            if let Some(live) = state.prune.take() {
                return Some(Job::Prune(live));
            }
            state = self
                .shared
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn finish(&self, path: PathBuf, result: LibraryResult<Thumbnail>) {
        let mut state = self.shared.lock();
        state.in_flight = None;
        match result {
            Ok(thumbnail) => {
                state.memory.insert(path.clone(), thumbnail);
                drop(state);
                let _ = self.sender.send(ThumbnailReady(path));
            }
            Err(_) => {
                state.failed.insert(path);
            }
        }
    }
}

struct Engine {
    cache_dir: PathBuf,
    runtime: Option<MfRuntime>,
    factory: Option<IWICImagingFactory>,
}

impl Engine {
    fn new(cache_dir: PathBuf) -> Engine {
        Engine {
            cache_dir,
            runtime: None,
            factory: None,
        }
    }

    fn factory(&mut self) -> LibraryResult<IWICImagingFactory> {
        if let Some(factory) = &self.factory {
            return Ok(factory.clone());
        }
        let factory = imaging_factory()?;
        self.factory = Some(factory.clone());
        Ok(factory)
    }

    fn thumbnail(&mut self, path: &Path) -> LibraryResult<Thumbnail> {
        let key = key_for_file(path)?;
        let cached = cache_path(&self.cache_dir, key);
        let factory = self.factory()?;
        if cached.is_file()
            && let Ok(thumbnail) = load_jpeg(&factory, &cached)
        {
            return Ok(thumbnail);
        }
        let thumbnail = self.generate(&factory, path)?;
        let temp = temp_path(&self.cache_dir, key);
        let _ = save_jpeg(&factory, &thumbnail, &temp, &cached);
        Ok(thumbnail)
    }

    fn generate(&mut self, factory: &IWICImagingFactory, path: &Path) -> LibraryResult<Thumbnail> {
        if self.runtime.is_none() {
            self.runtime = Some(MfRuntime::acquire()?);
        }
        let info = probe_file(path)?;
        let frame = grab_frame(path, info.duration_ms, (info.width, info.height))?;
        scale_cover(factory, &frame, (THUMB_WIDTH, THUMB_HEIGHT))
    }
}
