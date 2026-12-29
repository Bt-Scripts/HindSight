use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::scan::clip_entry;
use super::thumb_cache::{RemoteThumb, ThumbnailCache, ThumbnailReady};
use super::thumb_key::{cache_path, key_for_file, temp_path};
use super::thumb_queue::Thumbnail;
use super::wic::{imaging_factory, save_jpeg};
use super::win::ComScope;
use crate::buffer::test_support::TempDir;

const WAIT: Duration = Duration::from_secs(10);

fn solid(width: u32, height: u32, bgr: [u8; 3]) -> Thumbnail {
    let pixels: Vec<u8> = (0..width * height)
        .flat_map(|_| [bgr[0], bgr[1], bgr[2], 255])
        .collect();
    Thumbnail {
        width,
        height,
        bgra: Arc::from(pixels),
    }
}

fn seed_cache(cache: &std::path::Path, clip: &std::path::Path, thumb: &Thumbnail) {
    let _com = ComScope::multi_threaded().unwrap();
    let factory = imaging_factory().unwrap();
    let key = key_for_file(clip).unwrap();
    save_jpeg(
        &factory,
        thumb,
        &temp_path(cache, key),
        &cache_path(cache, key),
    )
    .unwrap();
}

fn wait_until(mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < WAIT {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn cached_jpeg_is_loaded_by_the_worker_and_announced() {
    let dir = TempDir::new();
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let clip = dir.path().join("clip.mp4");
    fs::write(&clip, b"placeholder clip bytes").unwrap();
    seed_cache(&cache_dir, &clip, &solid(384, 216, [200, 40, 10]));
    let cache = ThumbnailCache::new(&cache_dir).unwrap();
    let events = cache.events();
    assert!(cache.get(&clip).is_none());
    assert!(cache.get(&clip).is_none());
    assert_eq!(events.recv_timeout(WAIT), Ok(ThumbnailReady(clip.clone())));
    let thumb = cache.get(&clip).unwrap();
    assert_eq!((thumb.width, thumb.height), (384, 216));
    assert_eq!(thumb.bgra.len(), 384 * 216 * 4);
    let centre = (108 * 384 + 192) * 4;
    let pixel = &thumb.bgra[centre..centre + 4];
    assert!(pixel[0] > 180 && pixel[1] < 70 && pixel[2] < 40 && pixel[3] == 255);
    assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn undecodable_clip_fails_once_without_an_event() {
    let dir = TempDir::new();
    let clip = dir.path().join("broken.mp4");
    fs::write(&clip, b"not a video").unwrap();
    let cache = ThumbnailCache::new(&dir.path().join("cache")).unwrap();
    let events = cache.events();
    assert!(cache.get(&clip).is_none());
    assert!(events.recv_timeout(Duration::from_millis(1500)).is_err());
    assert!(cache.get(&clip).is_none());
    cache.forget(&clip);
    assert!(cache.get(&clip).is_none());
}

#[test]
fn prune_removes_jpegs_of_deleted_clips_in_the_background() {
    let dir = TempDir::new();
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let kept = dir.path().join("kept.mp4");
    let gone = dir.path().join("gone.mp4");
    fs::write(&kept, b"kept").unwrap();
    fs::write(&gone, b"gone").unwrap();
    let thumb = solid(8, 8, [1, 2, 3]);
    seed_cache(&cache_dir, &kept, &thumb);
    seed_cache(&cache_dir, &gone, &thumb);
    let kept_jpeg = cache_path(&cache_dir, key_for_file(&kept).unwrap());
    let gone_jpeg = cache_path(&cache_dir, key_for_file(&gone).unwrap());
    fs::remove_file(&gone).unwrap();
    let cache = ThumbnailCache::new(&cache_dir).unwrap();
    cache.prune(&[clip_entry(&kept).unwrap()], &[]);
    assert!(wait_until(|| !gone_jpeg.exists()));
    assert!(kept_jpeg.exists());
}

#[test]
fn a_clip_only_on_the_server_keeps_the_thumbnail_it_had_on_disk() {
    let dir = TempDir::new();
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let clip = dir.path().join("clip.mp4");
    fs::write(&clip, b"clip").unwrap();
    seed_cache(&cache_dir, &clip, &solid(8, 8, [1, 2, 3]));
    let key = key_for_file(&clip).unwrap();
    fs::remove_file(&clip).unwrap();
    let cache = ThumbnailCache::new(&cache_dir).unwrap();
    let url = "http://127.0.0.1:9/never-asked.mp4".to_string();
    cache.prune(&[], &[RemoteThumb { path: clip.clone(), key, url }]);
    assert!(cache.get(&clip).is_none());
    assert_eq!(cache.events().recv_timeout(WAIT), Ok(ThumbnailReady(clip.clone())));
    assert_eq!(cache.get(&clip).unwrap().width, 8);
    assert!(cache_path(&cache_dir, key).exists());
}

#[test]
fn a_downloaded_clip_gets_another_try_after_its_server_thumbnail_failed() {
    let dir = TempDir::new();
    let cache_dir = dir.path().join("cache");
    let clip = dir.path().join("clip.mp4");
    let cache = ThumbnailCache::new(&cache_dir).unwrap();
    let url = dir.path().join("missing.mp4").to_string_lossy().into_owned();
    cache.prune(&[], &[RemoteThumb { path: clip.clone(), key: 1, url }]);
    assert!(cache.get(&clip).is_none());
    assert!(cache.events().recv_timeout(Duration::from_millis(1500)).is_err());
    fs::write(&clip, b"clip").unwrap();
    seed_cache(&cache_dir, &clip, &solid(8, 8, [1, 2, 3]));
    cache.prune(&[clip_entry(&clip).unwrap()], &[]);
    assert!(cache.get(&clip).is_none());
    assert_eq!(cache.events().recv_timeout(WAIT), Ok(ThumbnailReady(clip)));
}

#[test]
fn a_stuck_server_blocks_neither_local_thumbnails_nor_closing() {
    let dir = TempDir::new();
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let local = dir.path().join("local.mp4");
    fs::write(&local, b"local").unwrap();
    seed_cache(&cache_dir, &local, &solid(8, 8, [1, 2, 3]));
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/u/a.mp4", silent.local_addr().unwrap());
    let remote = dir.path().join("remote.mp4");
    let cache = ThumbnailCache::new(&cache_dir).unwrap();
    cache.prune(&[clip_entry(&local).unwrap()], &[RemoteThumb { path: remote.clone(), key: 1, url }]);
    assert!(cache.get(&remote).is_none());
    let _connection = silent.accept().unwrap();
    assert!(cache.get(&local).is_none());
    assert_eq!(cache.events().recv_timeout(WAIT), Ok(ThumbnailReady(local)));
    let closing = Instant::now();
    drop(cache);
    assert!(closing.elapsed() < Duration::from_secs(2));
}

#[test]
fn dropping_the_cache_stops_the_worker() {
    let dir = TempDir::new();
    let cache = ThumbnailCache::new(dir.path()).unwrap();
    let events = cache.events();
    drop(cache);
    assert!(events.recv_timeout(Duration::from_millis(100)).is_err());
}
