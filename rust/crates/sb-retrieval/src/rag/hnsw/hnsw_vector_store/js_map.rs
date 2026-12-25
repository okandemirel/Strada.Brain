//! A `Map`: the order keys were first set in; a key deleted and set again goes to the end.

use std::collections::HashMap;
use std::hash::Hash;

/// A number as a `Map` key (`SameValueZero`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Label(u64);

impl Label {
    /// The key `null` of a stored file, which no number is.
    pub const NULL: Label = Label(0x7ff8_0000_0000_0001);

    pub fn of(n: f64) -> Self {
        if n == 0.0 {
            Label(0)
        } else if n.is_nan() {
            Label(f64::NAN.to_bits())
        } else {
            Label(n.to_bits())
        }
    }

    pub fn number(self) -> f64 {
        f64::from_bits(self.0)
    }
}

#[derive(Debug)]
pub(super) struct JsMap<K, V> {
    slots: Vec<Option<(K, V)>>,
    at: HashMap<K, usize>,
}

impl<K, V> Default for JsMap<K, V> {
    fn default() -> Self {
        JsMap {
            slots: Vec::new(),
            at: HashMap::new(),
        }
    }
}

impl<K: Clone + Eq + Hash, V> JsMap<K, V> {
    pub fn len(&self) -> usize {
        self.at.len()
    }

    pub fn contains(&self, key: &K) -> bool {
        self.at.contains_key(key)
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        let slot = *self.at.get(key)?;
        self.slots.get(slot)?.as_ref().map(|(_, v)| v)
    }

    pub fn set(&mut self, key: K, value: V) {
        match self.at.get(&key) {
            Some(&slot) => {
                if let Some(held) = self.slots.get_mut(slot) {
                    *held = Some((key, value));
                }
            }
            None => {
                self.at.insert(key.clone(), self.slots.len());
                self.slots.push(Some((key, value)));
            }
        }
    }

    pub fn delete(&mut self, key: &K) {
        let Some(slot) = self.at.remove(key) else {
            return;
        };
        if let Some(held) = self.slots.get_mut(slot) {
            *held = None;
        }
        // Holes are closed once they outnumber what is held.
        if self.slots.len() > 2 * self.at.len() + 16 {
            self.slots.retain(Option::is_some);
            for (slot, (key, _)) in self.slots.iter().flatten().enumerate() {
                if let Some(at) = self.at.get_mut(key) {
                    *at = slot;
                }
            }
        }
    }

    pub fn clear(&mut self) {
        self.slots.clear();
        self.at.clear();
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.slots.iter().flatten().map(|(k, v)| (k, v))
    }
}
