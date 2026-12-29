use anyhow::{Context, Result};
use hindsight_core::library::{
    ClipEntry, ClipWatcher, LevelCache, LevelMap, Player, RemoteThumb, ShareCopies, ThumbnailCache,
    delete_to_recycle_bin, reveal_in_explorer, scan_clips,
};
use std::cell::RefCell;
use std::sync::Arc;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HWND;

use crate::app::AppEvent;
use crate::gui::{ClipItem, ClipsBackend, Thumb, Upload, VideoFactory, VideoSurface};
use crate::share::{RemoteClip, Sharer};
use crate::ui::UiNotifier;

pub struct ClipLibrary {
    dir: RefCell<PathBuf>,
    cache: ThumbnailCache,
    levels: LevelCache,
    copies: Arc<ShareCopies>,
    sharer: Arc<Sharer>,
    watcher: RefCell<Option<ClipWatcher>>,
    notifier: UiNotifier<AppEvent>,
}

impl ClipLibrary {
    pub fn new(
        dir: PathBuf,
        cache_dir: &Path,
        levels_dir: &Path,
        copies: Arc<ShareCopies>,
        sharer: Arc<Sharer>,
        notifier: UiNotifier<AppEvent>,
    ) -> Result<Self> {
        std::fs::create_dir_all(cache_dir).with_context(|| format!("creating {}", cache_dir.display()))?;
        let cache = ThumbnailCache::new(cache_dir).context("starting the thumbnail cache")?;
        forward_thumbnails(&cache, notifier.clone());
        let levels = LevelCache::new(levels_dir).context("starting the audio level cache")?;
        forward_levels(&levels, notifier.clone());
        let library = Self {
            dir: RefCell::new(dir),
            cache,
            levels,
            copies,
            sharer,
            watcher: RefCell::new(None),
            notifier,
        };
        library.watch();
        Ok(library)
    }

    pub fn set_dir(&self, dir: PathBuf) {
        if *self.dir.borrow() == dir {
            return;
        }
        *self.dir.borrow_mut() = dir;
        self.watch();
    }

    fn watch(&self) {
        let dir = self.dir.borrow().clone();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            tracing::warn!("creating clips folder {}: {e}", dir.display());
        }
        let watcher = match ClipWatcher::new(&dir) {
            Ok(watcher) => {
                let events = watcher.events();
                let notifier = self.notifier.clone();
                let spawned = std::thread::Builder::new().name("clips-watch".into()).spawn(move || {
                    for _ in events.iter() {
                        notifier.send(AppEvent::ClipsChanged);
                    }
                });
                if let Err(e) = spawned {
                    tracing::warn!("starting clips watcher relay: {e}");
                }
                Some(watcher)
            }
            Err(e) => {
                tracing::warn!("watching {}: {e}", dir.display());
                None
            }
        };
        *self.watcher.borrow_mut() = watcher;
    }
}

fn forward_thumbnails(cache: &ThumbnailCache, notifier: UiNotifier<AppEvent>) {
    let events = cache.events();
    let spawned = std::thread::Builder::new().name("thumbs-relay".into()).spawn(move || {
        for _ in events.iter() {
            notifier.send(AppEvent::ThumbnailsReady);
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("starting thumbnail relay: {e}");
    }
}

fn forward_levels(levels: &LevelCache, notifier: UiNotifier<AppEvent>) {
    let events = levels.events();
    let spawned = std::thread::Builder::new().name("levels-relay".into()).spawn(move || {
        for _ in events.iter() {
            notifier.send(AppEvent::LevelsReady);
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("starting audio level relay: {e}");
    }
}

fn to_item(entry: &ClipEntry, expires_at: Option<u64>) -> ClipItem {
    ClipItem {
        path: entry.path.clone(),
        title: entry.title.clone(),
        created: entry.created,
        bytes: entry.bytes,
        duration_ms: entry.duration_ms,
        upload: expires_at.map(|expires_at| Upload { expires_at, local: true }),
    }
}

fn to_remote_item(clip: &RemoteClip) -> ClipItem {
    ClipItem {
        path: clip.path.clone(),
        title: clip.title.clone(),
        created: clip.created,
        bytes: clip.bytes,
        duration_ms: clip.duration_ms,
        upload: Some(Upload { expires_at: clip.expires_at, local: false }),
    }
}

impl ClipsBackend for ClipLibrary {
    fn list(&self) -> Vec<ClipItem> {
        let dir = self.dir.borrow().clone();
        match scan_clips(&dir) {
            Ok(entries) => {
                let catalog = self.sharer.catalog(&dir, &entries);
                let thumbs: Vec<RemoteThumb> = catalog.remote.iter().map(|clip| clip.thumb.clone()).collect();
                self.cache.prune(&entries, &thumbs);
                self.levels.prune(&entries);
                let local = entries.iter().map(|entry| to_item(entry, catalog.uploaded.get(&entry.path).copied()));
                local.chain(catalog.remote.iter().map(to_remote_item)).collect()
            }
            Err(e) => {
                tracing::warn!("scanning {}: {e}", dir.display());
                Vec::new()
            }
        }
    }

    fn thumbnail(&self, path: &Path) -> Option<Thumb> {
        self.cache.get(path).map(|t| Thumb {
            width: t.width,
            height: t.height,
            bgra: t.bgra,
        })
    }

    fn delete(&self, path: &Path) -> Result<()> {
        self.levels.release(path);
        self.copies.forget(path);
        delete_to_recycle_bin(path).with_context(|| format!("deleting {}", path.display()))?;
        self.cache.forget(path);
        Ok(())
    }

    fn forget_upload(&self, path: &Path) {
        self.sharer.forget_upload(path);
    }

    fn reveal(&self, path: &Path) {
        if let Err(e) = reveal_in_explorer(path) {
            tracing::warn!("showing {} in Explorer: {e}", path.display());
        }
    }

    fn levels(&self, path: &Path) -> Option<Arc<LevelMap>> {
        self.levels.get(path)
    }

    fn release(&self, path: &Path) {
        self.levels.release(path);
    }
}

pub struct PlayerFactory;

impl VideoFactory for PlayerFactory {
    fn open(&self, parent: HWND, path: &Path) -> Result<Box<dyn VideoSurface>> {
        let player = Player::open(parent, path).with_context(|| format!("opening {}", path.display()))?;
        Ok(Box::new(PlayerSurface(player)))
    }
}

struct PlayerSurface(Player);

fn log_player(what: &str, result: hindsight_core::library::LibraryResult<()>) {
    if let Err(e) = result {
        tracing::warn!("player {what}: {e}");
    }
}

impl VideoSurface for PlayerSurface {
    fn set_bounds(&mut self, x: i32, y: i32, width: i32, height: i32) {
        log_player("resize", self.0.set_bounds(x, y, width, height));
    }

    fn play(&mut self) {
        log_player("play", self.0.play());
    }

    fn pause(&mut self) {
        log_player("pause", self.0.pause());
    }

    fn is_playing(&self) -> bool {
        self.0.is_playing()
    }

    fn seek(&mut self, seconds: f64) {
        log_player("seek", self.0.seek(seconds));
    }

    fn position(&self) -> f64 {
        self.0.position()
    }

    fn duration(&self) -> f64 {
        self.0.duration()
    }

    fn set_volume(&mut self, volume: f32) {
        log_player("volume", self.0.set_volume(f64::from(volume)));
    }

    fn volume(&self) -> f32 {
        self.0.volume() as f32
    }
}
