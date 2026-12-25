//! A `Map` in insertion order: setting a key that is there keeps its place.

use std::hash::Hash;

use hashlink::LinkedHashMap;

#[derive(Debug)]
pub(crate) struct Map<K, V>(LinkedHashMap<K, V>);

impl<K: Hash + Eq + Clone, V: Clone> Clone for Map<K, V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K: Hash + Eq, V> Default for Map<K, V> {
    fn default() -> Self {
        Self(LinkedHashMap::new())
    }
}

impl<K: Hash + Eq + Clone, V> Map<K, V> {
    pub(crate) fn set(&mut self, key: K, value: V) {
        match self.0.get_mut(&key) {
            Some(slot) => *slot = value,
            None => {
                self.0.insert(key, value);
            }
        }
    }

    pub(crate) fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: std::borrow::Borrow<Q>,
    {
        self.0.get(key)
    }

    pub(crate) fn delete<Q: Hash + Eq + ?Sized>(&mut self, key: &Q)
    where
        K: std::borrow::Borrow<Q>,
    {
        self.0.remove(key);
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.0.iter()
    }

    pub(crate) fn first_key(&self) -> Option<K> {
        self.0.front().map(|(k, _)| k.clone())
    }
}
