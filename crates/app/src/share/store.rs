use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use super::catalog::lower_name;

pub const EXPIRY_MARGIN_SECS: u64 = 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint {
    pub bytes: u64,
    pub modified: u64,
}

impl Fingerprint {
    pub fn of(path: &Path) -> std::io::Result<Self> {
        let meta = std::fs::metadata(path)?;
        Ok(Self { bytes: meta.len(), modified: unix_secs(meta.modified()?) })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Details {
    pub name: String,
    pub created: u64,
    pub duration_ms: u64,
    pub thumb: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub url: String,
    pub expires_at: u64,
    pub bytes: u64,
    pub modified: u64,
    #[serde(default)]
    pub mixed: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Details>,
}

impl Link {
    pub fn new(url: String, expires_at: u64, print: Fingerprint) -> Self {
        Self { url, expires_at, bytes: print.bytes, modified: print.modified, mixed: true, hidden: false, details: None }
    }

    fn is_for(&self, print: Fingerprint) -> bool {
        self.bytes == print.bytes && self.modified == print.modified
    }

    fn usable(&self, print: Fingerprint, now: u64) -> bool {
        self.mixed && self.is_for(print) && self.expires_at > now + EXPIRY_MARGIN_SECS
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkStore {
    links: BTreeMap<String, Link>,
}

impl LinkStore {
    pub fn load(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                tracing::warn!("reading {}: {e}", path.display());
                return Self::default();
            }
        };
        serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("{} is unreadable, starting a new one: {e}", path.display());
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self).context("serialising links")?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
    }

    pub fn get(&self, clip: &Path, print: Fingerprint, now: u64) -> Option<&Link> {
        self.links.get(&key(clip)).filter(|link| link.usable(print, now))
    }

    pub fn with(&self, clip: &Path, link: Link, now: u64) -> Self {
        let mut links: BTreeMap<String, Link> =
            self.links.iter().filter(|(_, l)| l.expires_at > now).map(|(k, l)| (k.clone(), l.clone())).collect();
        links.insert(key(clip), link);
        Self { links }
    }

    pub fn matching(&self, clip: &Path, print: Fingerprint) -> Option<&Link> {
        self.named(clip).filter(|(_, link)| link.is_for(print)).max_by_key(|(k, link)| (*k == key(clip), link.expires_at)).map(|(_, link)| link)
    }

    pub fn names(&self) -> BTreeSet<String> {
        self.links.keys().filter_map(|key| lower_name(Path::new(key))).collect()
    }

    pub fn on_server(&self, clip: &Path, now: u64) -> Option<(&str, &Link)> {
        self.named(clip)
            .filter(|(_, link)| !link.hidden && link.expires_at > now)
            .max_by_key(|(k, link)| (*k == key(clip), link.expires_at))
    }

    fn named<'a>(&'a self, clip: &Path) -> impl Iterator<Item = (&'a str, &'a Link)> {
        let name = lower_name(clip);
        self.links.iter().filter(move |(key, _)| lower_name(Path::new(key)) == name).map(|(key, link)| (key.as_str(), link))
    }

    pub fn described(&self, clip: &Path, print: Fingerprint, details: &Details) -> Self {
        let name = lower_name(clip);
        self.changed(|key, link| match lower_name(Path::new(key)) == name && link.is_for(print) {
            true => Link { hidden: false, details: Some(details.clone()), ..link.clone() },
            false => link.clone(),
        })
    }

    pub fn hidden(&self, clip: &Path) -> Self {
        let name = lower_name(clip);
        self.changed(|key, link| Link { hidden: link.hidden || lower_name(Path::new(key)) == name, ..link.clone() })
    }

    pub fn moved(&self, clip: &Path, link: Link, now: u64) -> Self {
        let old = self.on_server(clip, now).map(|(key, _)| key);
        let kept = self.links.iter().filter(|(k, _)| Some(k.as_str()) != old).map(|(k, l)| (k.clone(), l.clone()));
        Self { links: kept.chain(std::iter::once((key(clip), link))).collect() }
    }

    fn changed(&self, change: impl Fn(&str, &Link) -> Link) -> Self {
        Self { links: self.links.iter().map(|(key, link)| (key.clone(), change(key, link))).collect() }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.links.len()
    }
}

fn key(clip: &Path) -> String {
    clip.to_string_lossy().to_lowercase()
}

pub fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn now_secs() -> u64 {
    unix_secs(SystemTime::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const NOW: u64 = 1_765_713_600;
    const DAY: u64 = 86_400;
    const PRINT: Fingerprint = Fingerprint { bytes: 1000, modified: NOW - 10 };

    fn clip() -> PathBuf {
        PathBuf::from(r"C:\Clips\Hindsight 2026-12-14 12-00-00 (3m).mp4")
    }

    fn link(expires_at: u64) -> Link {
        Link::new("https://cdn.example.test/u/a.mp4".into(), expires_at, PRINT)
    }

    #[test]
    fn finds_a_fresh_link_for_the_same_file_whatever_the_case() {
        let store = LinkStore::default().with(&clip(), link(NOW + 14 * DAY), NOW);
        let upper = PathBuf::from(clip().to_string_lossy().to_uppercase());
        assert_eq!(store.get(&upper, PRINT, NOW).map(|l| l.url.as_str()), Some("https://cdn.example.test/u/a.mp4"));
    }

    #[test]
    fn ignores_a_link_that_is_about_to_expire_or_for_a_changed_file() {
        let store = LinkStore::default().with(&clip(), link(NOW + EXPIRY_MARGIN_SECS), NOW);
        assert!(store.get(&clip(), PRINT, NOW).is_none());
        let fresh = LinkStore::default().with(&clip(), link(NOW + DAY), NOW);
        assert!(fresh.get(&clip(), Fingerprint { bytes: 999, ..PRINT }, NOW).is_none());
        assert!(fresh.get(&clip(), Fingerprint { modified: NOW, ..PRINT }, NOW).is_none());
        assert!(fresh.get(Path::new(r"C:\Clips\other.mp4"), PRINT, NOW).is_none());
    }

    #[test]
    fn links_from_before_the_microphone_was_mixed_in_are_not_reused() {
        let old = r#"{"links":{"c:\\a.mp4":{"url":"https://x.test/a.mp4","expires_at":9999999999,"bytes":1000,"modified":5}}}"#;
        let store: LinkStore = serde_json::from_str(old).expect("old file still loads");
        assert_eq!(store.len(), 1);
        let print = Fingerprint { bytes: 1000, modified: 5 };
        assert!(store.get(Path::new(r"C:\a.mp4"), print, NOW).is_none());
    }

    #[test]
    fn adding_a_link_drops_expired_ones_and_leaves_the_original_alone() {
        let old = LinkStore::default().with(Path::new(r"C:\old.mp4"), link(NOW + 1), NOW);
        let later = NOW + 2;
        let next = old.with(&clip(), link(later + DAY), later);
        assert_eq!(next.len(), 1);
        assert_eq!(old.len(), 1);
    }

    #[test]
    fn the_same_name_in_two_folders_resolves_to_one_link_and_is_hidden_as_one() {
        let new_home = Path::new(r"D:\New").join(clip().file_name().unwrap());
        let newer = Link { url: "https://cdn.example.test/u/b.mp4".into(), ..link(NOW + 2 * DAY) };
        let store = LinkStore::default().with(&clip(), link(NOW + 9 * DAY), NOW).with(&new_home, newer, NOW);
        assert_eq!(store.on_server(&new_home, NOW).map(|(_, l)| l.url.as_str()), Some("https://cdn.example.test/u/b.mp4"));
        assert_eq!(store.on_server(&new_home, NOW + 3 * DAY).map(|(_, l)| l.url.as_str()), Some("https://cdn.example.test/u/a.mp4"));
        assert!(store.hidden(&new_home).on_server(&new_home, NOW).is_none());
        assert!(store.hidden(&new_home).on_server(&clip(), NOW).is_none());
    }

    #[test]
    fn a_clip_moved_to_another_folder_still_counts_as_uploaded() {
        let store = LinkStore::default().with(&clip(), link(NOW + DAY), NOW);
        let new_home = Path::new(r"D:\New").join(clip().file_name().unwrap());
        assert!(store.matching(&new_home, PRINT).is_some());
        assert!(store.matching(&new_home, Fingerprint { bytes: 1, ..PRINT }).is_none());
    }

    #[test]
    fn a_moved_link_replaces_the_one_from_the_old_folder() {
        let store = LinkStore::default().with(&clip(), link(NOW + DAY), NOW);
        let new_home = Path::new(r"D:\New").join(clip().file_name().unwrap());
        let moved = store.moved(&new_home, Link { bytes: 5, ..link(NOW + DAY) }, NOW);
        assert_eq!(moved.len(), 1);
        assert_eq!(moved.matching(&new_home, Fingerprint { bytes: 5, ..PRINT }).map(|l| l.bytes), Some(5));
        assert!(moved.matching(&clip(), PRINT).is_none());
    }

    #[test]
    fn round_trips_through_a_file_and_survives_a_broken_one() {
        let dir = std::env::temp_dir().join(format!("hindsight-links-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("links.json");
        let store = LinkStore::default().with(&clip(), link(NOW + DAY), NOW);
        store.save(&path).expect("save");
        assert_eq!(LinkStore::load(&path), store);
        std::fs::write(&path, "{not json").expect("write");
        assert_eq!(LinkStore::load(&path), LinkStore::default());
        assert_eq!(LinkStore::load(&dir.join("missing.json")), LinkStore::default());
    }
}
