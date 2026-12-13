use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const QUEUE_CAPACITY: usize = 512;
pub const MEMORY_CAPACITY: usize = 192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<[u8]>,
}

impl Thumbnail {
    pub fn stride(&self) -> u32 {
        self.width * 4
    }
}

#[derive(Debug)]
pub struct RequestQueue {
    items: VecDeque<PathBuf>,
    capacity: usize,
}

impl RequestQueue {
    pub fn new(capacity: usize) -> RequestQueue {
        RequestQueue {
            items: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn push(&mut self, path: &Path) {
        if let Some(at) = self.items.iter().position(|p| p == path) {
            self.items.remove(at);
        }
        self.items.push_front(path.to_path_buf());
        self.items.truncate(self.capacity);
    }

    pub fn pop(&mut self) -> Option<PathBuf> {
        self.items.pop_front()
    }

    #[cfg(test)]
    pub fn contains(&self, path: &Path) -> bool {
        self.items.iter().any(|p| p == path)
    }

    pub fn retain(&mut self, keep: impl Fn(&Path) -> bool) {
        self.items.retain(|p| keep(p));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[derive(Debug)]
pub struct MemoryStore {
    entries: HashMap<PathBuf, Thumbnail>,
    order: VecDeque<PathBuf>,
    capacity: usize,
}

impl MemoryStore {
    pub fn new(capacity: usize) -> MemoryStore {
        MemoryStore {
            entries: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn get(&mut self, path: &Path) -> Option<Thumbnail> {
        let found = self.entries.get(path).cloned()?;
        self.touch(path);
        Some(found)
    }

    pub fn insert(&mut self, path: PathBuf, thumbnail: Thumbnail) {
        if self.entries.insert(path.clone(), thumbnail).is_some() {
            self.touch(&path);
            return;
        }
        self.order.push_back(path);
        while self.order.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
    }

    pub fn retain(&mut self, keep: impl Fn(&Path) -> bool) {
        self.entries.retain(|p, _| keep(p));
        self.order.retain(|p| keep(p));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    fn touch(&mut self, path: &Path) {
        if let Some(at) = self.order.iter().position(|p| p == path)
            && let Some(item) = self.order.remove(at)
        {
            self.order.push_back(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thumb(tag: u8) -> Thumbnail {
        Thumbnail {
            width: 1,
            height: 1,
            bgra: Arc::from(vec![tag, 0, 0, 255]),
        }
    }

    fn drain(queue: &mut RequestQueue) -> Vec<String> {
        std::iter::from_fn(|| queue.pop())
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn newest_request_is_served_first() {
        let mut queue = RequestQueue::new(8);
        for name in ["a", "b", "c"] {
            queue.push(Path::new(name));
        }
        assert_eq!(drain(&mut queue), vec!["c", "b", "a"]);
        assert!(queue.is_empty());
    }

    #[test]
    fn repeated_request_moves_to_the_front_without_duplicates() {
        let mut queue = RequestQueue::new(8);
        for name in ["a", "b", "c", "a", "a"] {
            queue.push(Path::new(name));
        }
        assert_eq!(queue.len(), 3);
        assert!(queue.contains(Path::new("b")));
        assert_eq!(drain(&mut queue), vec!["a", "c", "b"]);
    }

    #[test]
    fn full_queue_drops_the_oldest_request() {
        let mut queue = RequestQueue::new(2);
        for name in ["a", "b", "c"] {
            queue.push(Path::new(name));
        }
        assert_eq!(drain(&mut queue), vec!["c", "b"]);
    }

    #[test]
    fn retain_filters_queued_requests() {
        let mut queue = RequestQueue::new(8);
        for name in ["keep", "drop", "keep2"] {
            queue.push(Path::new(name));
        }
        queue.retain(|p| p != Path::new("drop"));
        assert_eq!(drain(&mut queue), vec!["keep2", "keep"]);
    }

    #[test]
    fn memory_store_evicts_least_recently_used() {
        let mut store = MemoryStore::new(2);
        store.insert(PathBuf::from("a"), thumb(1));
        store.insert(PathBuf::from("b"), thumb(2));
        assert_eq!(store.get(Path::new("a")), Some(thumb(1)));
        store.insert(PathBuf::from("c"), thumb(3));
        assert_eq!(store.len(), 2);
        assert!(store.get(Path::new("b")).is_none());
        assert!(store.get(Path::new("a")).is_some());
        assert!(store.get(Path::new("c")).is_some());
    }

    #[test]
    fn memory_store_replaces_and_retains() {
        let mut store = MemoryStore::new(4);
        store.insert(PathBuf::from("a"), thumb(1));
        store.insert(PathBuf::from("a"), thumb(9));
        assert_eq!(store.len(), 1);
        assert_eq!(store.get(Path::new("a")), Some(thumb(9)));
        store.insert(PathBuf::from("b"), thumb(2));
        store.retain(|p| p == Path::new("b"));
        assert_eq!(store.len(), 1);
        assert!(store.get(Path::new("a")).is_none());
        assert_eq!(thumb(1).stride(), 4);
    }
}
