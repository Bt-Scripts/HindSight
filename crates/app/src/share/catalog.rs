use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hindsight_core::APP_NAME;
use hindsight_core::library::{ClipEntry, RemoteThumb, cache_key};

use super::Sharer;
use super::endpoint::parse_link;
use super::store::{Details, Fingerprint, Link, LinkStore, now_secs, unix_secs};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteClip {
    pub path: PathBuf,
    pub title: String,
    pub created: SystemTime,
    pub bytes: u64,
    pub duration_ms: u64,
    pub expires_at: u64,
    pub thumb: RemoteThumb,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    pub uploaded: HashMap<PathBuf, u64>,
    pub remote: Vec<RemoteClip>,
}

impl Sharer {
    pub fn catalog(&self, dir: &Path, entries: &[ClipEntry]) -> Catalog {
        let now = now_secs();
        let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let next = describe(&store, entries);
        if next != *store {
            if let Err(e) = next.save(&self.store_path) {
                tracing::warn!("saving uploaded clip details: {e:#}");
            }
            *store = next;
        }
        Catalog { uploaded: uploaded(&store, entries, now), remote: remote(&store, dir, entries, now) }
    }

    pub fn forget_upload(&self, clip: &Path) {
        let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let next = store.hidden(clip);
        if let Err(e) = next.save(&self.store_path) {
            tracing::warn!("saving the removed clip: {e:#}");
        }
        *store = next;
    }
}

fn fingerprint(entry: &ClipEntry) -> Fingerprint {
    Fingerprint { bytes: entry.bytes, modified: unix_secs(entry.modified) }
}

pub(super) fn describe(store: &LinkStore, entries: &[ClipEntry]) -> LinkStore {
    entries.iter().fold(store.clone(), |store, entry| {
        let Some(name) = entry.path.file_name() else {
            return store;
        };
        let details = Details {
            name: name.to_string_lossy().into_owned(),
            created: unix_secs(entry.created),
            duration_ms: entry.duration_ms,
            thumb: cache_key(&entry.path, entry.bytes, entry.modified),
        };
        match store.matching(&entry.path, fingerprint(entry)) {
            Some(link) if link.hidden || link.details.as_ref() != Some(&details) => store.described(&entry.path, fingerprint(entry), &details),
            _ => store,
        }
    })
}

fn uploaded(store: &LinkStore, entries: &[ClipEntry], now: u64) -> HashMap<PathBuf, u64> {
    entries
        .iter()
        .filter_map(|entry| {
            let link = store.matching(&entry.path, fingerprint(entry))?;
            (link.expires_at > now).then(|| (entry.path.clone(), link.expires_at))
        })
        .collect()
}

fn remote(store: &LinkStore, dir: &Path, entries: &[ClipEntry], now: u64) -> Vec<RemoteClip> {
    let local: HashSet<String> = entries.iter().filter_map(|e| lower_name(&e.path)).collect();
    store
        .names()
        .iter()
        .filter(|name| !local.contains(*name))
        .filter_map(|name| store.on_server(&dir.join(name), now))
        .filter_map(|(key, link)| remote_clip(dir, key, link))
        .collect()
}

fn remote_clip(dir: &Path, key: &str, link: &Link) -> Option<RemoteClip> {
    parse_link(&link.url).ok()?;
    let name = match &link.details {
        Some(details) => details.name.clone(),
        None => restored_name(&Path::new(key).file_name()?.to_string_lossy()),
    };
    let path = dir.join(Path::new(&name).file_name()?);
    let title = path.file_stem()?.to_string_lossy().into_owned();
    let modified = UNIX_EPOCH + Duration::from_secs(link.modified);
    let details = link.details.as_ref();
    let thumb = details.map_or_else(|| cache_key(&path, link.bytes, modified), |d| d.thumb);
    Some(RemoteClip {
        title,
        created: UNIX_EPOCH + Duration::from_secs(details.map_or(link.modified, |d| d.created)),
        bytes: link.bytes,
        duration_ms: details.map_or(0, |d| d.duration_ms),
        expires_at: link.expires_at,
        thumb: RemoteThumb { path: path.clone(), key: thumb, url: link.url.clone() },
        path,
    })
}

pub fn lower_name(path: &Path) -> Option<String> {
    path.file_name().map(|name| name.to_string_lossy().to_lowercase())
}

fn restored_name(lowered: &str) -> String {
    match lowered.strip_prefix(&APP_NAME.to_lowercase()) {
        Some(rest) => format!("{APP_NAME}{rest}"),
        None => lowered.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400;
    const NAME: &str = "Hindsight 2026-12-15 20-58-24 (10m).mp4";

    fn dir() -> PathBuf {
        PathBuf::from(r"C:\Clips")
    }

    fn entry(name: &str, bytes: u64) -> ClipEntry {
        let path = dir().join(name);
        ClipEntry {
            title: path.file_stem().unwrap().to_string_lossy().into_owned(),
            created: UNIX_EPOCH + Duration::from_secs(500),
            modified: UNIX_EPOCH + Duration::from_secs(600),
            bytes,
            duration_ms: 42_000,
            width: 1280,
            height: 720,
            path,
        }
    }

    fn store(name: &str, bytes: u64, expires_at: u64) -> LinkStore {
        let link = Link::new("https://cdn.example.test/u/a.mp4".into(), expires_at, Fingerprint { bytes, modified: 600 });
        LinkStore::default().with(&dir().join(name), link, 0)
    }

    #[test]
    fn an_old_upload_with_no_local_file_is_listed_from_what_the_link_knows() {
        let store = store(NAME, 7, 10 * DAY);
        let found = remote(&store, &dir(), &[], DAY);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, dir().join(NAME));
        assert_eq!(found[0].title, "Hindsight 2026-12-15 20-58-24 (10m)");
        assert_eq!(found[0].created, UNIX_EPOCH + Duration::from_secs(600));
        assert_eq!(found[0].duration_ms, 0);
        assert_eq!(found[0].thumb.url, "https://cdn.example.test/u/a.mp4");
    }

    #[test]
    fn a_clip_seen_on_disk_keeps_its_details_after_the_file_goes() {
        let seen = entry("My Best Clip.mp4", 7);
        let described = describe(&store("My Best Clip.mp4", 7, 10 * DAY), std::slice::from_ref(&seen));
        let found = remote(&described, &dir(), &[], DAY);
        assert_eq!(found[0].title, "My Best Clip");
        assert_eq!(found[0].duration_ms, 42_000);
        assert_eq!(found[0].created, seen.created);
        assert_eq!(found[0].thumb.key, cache_key(&seen.path, seen.bytes, seen.modified));
    }

    #[test]
    fn a_local_upload_is_tagged_and_not_listed_twice() {
        let store = store(NAME, 7, 10 * DAY);
        let local = [entry(NAME, 7)];
        assert_eq!(uploaded(&store, &local, DAY).get(&local[0].path), Some(&(10 * DAY)));
        assert!(remote(&store, &dir(), &local, DAY).is_empty());
    }

    #[test]
    fn a_trimmed_local_clip_is_neither_tagged_nor_listed_twice() {
        let store = store(NAME, 7, 10 * DAY);
        let local = [entry(NAME, 3)];
        assert!(uploaded(&store, &local, DAY).is_empty());
        assert!(remote(&store, &dir(), &local, DAY).is_empty());
    }

    #[test]
    fn expired_and_removed_uploads_are_gone() {
        let store = store(NAME, 7, 10 * DAY);
        assert!(remote(&store, &dir(), &[], 10 * DAY).is_empty());
        assert!(uploaded(&store, &[entry(NAME, 7)], 10 * DAY).is_empty());
        let removed = store.hidden(&dir().join(NAME));
        assert!(remote(&removed, &dir(), &[], DAY).is_empty());
    }

    #[test]
    fn a_saved_link_that_is_not_a_safe_web_address_is_never_listed() {
        for url in ["http://cdn.example.test/u/a.mp4", "file:///C:/a.mp4", r"\\host\share\a.mp4", r"C:\a.mp4"] {
            let link = Link::new(url.into(), 10 * DAY, Fingerprint { bytes: 7, modified: 600 });
            let store = LinkStore::default().with(&dir().join(NAME), link, 0);
            assert!(remote(&store, &dir(), &[], DAY).is_empty(), "{url}");
        }
    }

    #[test]
    fn uploads_from_another_clips_folder_still_show() {
        let store = store(NAME, 7, 10 * DAY);
        let found = remote(&store, Path::new(r"D:\New"), &[], DAY);
        assert_eq!(found[0].path, Path::new(r"D:\New").join(NAME));
        let removed = store.hidden(&found[0].path);
        assert!(remote(&removed, Path::new(r"D:\New"), &[], DAY).is_empty());
    }
}
