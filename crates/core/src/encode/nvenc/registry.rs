pub struct Registration<Owner, Resource> {
    key: usize,
    owner: Owner,
    resource: Resource,
    last_used: u64,
}

impl<Owner, Resource> Registration<Owner, Resource> {
    pub fn into_parts(self) -> (Owner, Resource) {
        (self.owner, self.resource)
    }
}

pub struct RegistrationCache<Owner, Resource> {
    entries: Vec<Registration<Owner, Resource>>,
    capacity: usize,
    clock: u64,
}

impl<Owner, Resource: Copy> RegistrationCache<Owner, Resource> {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::new(),
            capacity: capacity.max(1),
            clock: 0,
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn lookup(&mut self, key: usize) -> Option<Resource> {
        let now = self.tick();
        let entry = self.entries.iter_mut().find(|entry| entry.key == key)?;
        entry.last_used = now;
        Some(entry.resource)
    }

    pub fn insert(
        &mut self,
        key: usize,
        owner: Owner,
        resource: Resource,
    ) -> Option<Registration<Owner, Resource>> {
        let evicted = if self.entries.len() >= self.capacity {
            self.evict_least_recent()
        } else {
            None
        };
        let last_used = self.tick();
        self.entries.push(Registration {
            key,
            owner,
            resource,
            last_used,
        });
        evicted
    }

    pub fn drain(&mut self) -> Vec<Registration<Owner, Resource>> {
        std::mem::take(&mut self.entries)
    }

    fn evict_least_recent(&mut self) -> Option<Registration<Owner, Resource>> {
        let index = self
            .entries
            .iter()
            .enumerate()
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(index, _)| index)?;
        Some(self.entries.swap_remove(index))
    }

    fn tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_texture_hits_the_cache() {
        let mut cache = RegistrationCache::with_capacity(4);
        assert_eq!(cache.lookup(0x10), None);
        assert!(cache.insert(0x10, "a", 1u32).is_none());
        assert_eq!(cache.lookup(0x10), Some(1));
        assert_eq!(cache.lookup(0x10), Some(1));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn distinct_textures_get_distinct_entries() {
        let mut cache = RegistrationCache::with_capacity(4);
        for (key, resource) in [(0x10, 1u32), (0x20, 2), (0x30, 3)] {
            assert!(cache.insert(key, (), resource).is_none());
        }
        assert_eq!(cache.lookup(0x20), Some(2));
        assert_eq!(cache.lookup(0x30), Some(3));
        assert_eq!(cache.lookup(0x40), None);
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn full_cache_evicts_the_least_recently_used() {
        let mut cache = RegistrationCache::with_capacity(2);
        cache.insert(0x10, "first", 1u32);
        cache.insert(0x20, "second", 2);
        assert_eq!(cache.lookup(0x10), Some(1));
        let evicted = cache.insert(0x30, "third", 3);
        let evicted = evicted.map(|entry| (entry.key, entry.into_parts()));
        assert_eq!(evicted, Some((0x20, ("second", 2))));
        assert_eq!(cache.lookup(0x20), None);
        assert_eq!(cache.lookup(0x10), Some(1));
        assert_eq!(cache.lookup(0x30), Some(3));
    }

    #[test]
    fn drain_returns_every_registration_once() {
        let mut cache = RegistrationCache::with_capacity(8);
        cache.insert(0x10, (), 1u32);
        cache.insert(0x20, (), 2);
        let mut drained: Vec<_> = cache
            .drain()
            .into_iter()
            .map(|e| e.into_parts().1)
            .collect();
        drained.sort_unstable();
        assert_eq!(drained, vec![1, 2]);
        assert_eq!(cache.len(), 0);
        assert!(cache.drain().is_empty());
    }

    #[test]
    fn zero_capacity_still_holds_one_entry() {
        let mut cache = RegistrationCache::with_capacity(0);
        assert!(cache.insert(0x10, (), 1u32).is_none());
        assert!(cache.insert(0x20, (), 2).is_some());
        assert_eq!(cache.lookup(0x20), Some(2));
    }
}
