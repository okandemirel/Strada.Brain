//! `common/lru-cache.ts`: a map that drops its least recently used entry when it is full.

use std::hash::Hash;

use hashlink::LinkedHashMap;

pub struct LruCache<K, V> {
    /// The front is the least recently used.
    cache: LinkedHashMap<K, V>,
    max_size: f64,
}

impl<K: Eq + Hash + Clone, V> LruCache<K, V> {
    pub fn new(max_size: f64) -> Self {
        LruCache {
            cache: LinkedHashMap::new(),
            max_size,
        }
    }

    pub fn get(&mut self, key: &K) -> Option<&V> {
        // Move to the most recently used end.
        self.cache.to_back(key).map(|value| &*value)
    }

    pub fn set(&mut self, key: K, value: V) {
        if self.cache.remove(&key).is_none() && self.cache.len() as f64 >= self.max_size {
            self.cache.pop_front();
        }
        self.cache.insert(key, value);
    }

    pub fn delete(&mut self, key: &K) -> bool {
        self.cache.remove(key).is_some()
    }

    pub fn size(&self) -> usize {
        self.cache.len()
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.cache.values()
    }

    pub fn entries(&self) -> impl Iterator<Item = (&K, &V)> {
        self.cache.iter()
    }

    pub fn clear(&mut self) {
        self.cache.clear();
    }
}
