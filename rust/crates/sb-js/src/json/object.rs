//! A plain object's own properties in the order JavaScript lists them: array indices (`0` to
//! `2^32-2`) ascending, then the other keys in the order they were added.

use hashlink::LinkedHashMap;

use super::Value;
use crate::JsString;

#[derive(Clone, Debug, Default)]
pub struct Object {
    entries: LinkedHashMap<JsString, Value>,
    indices: usize,
}

/// The number an array-index key stands for.
fn array_index(key: &JsString) -> Option<u32> {
    let units = key.units();
    let digit = |u: u16| char::from_u32(u32::from(u)).and_then(|c| c.to_digit(10));
    if units.is_empty()
        || units.len() > 10
        || (units.len() > 1 && digit(*units.first()?) == Some(0))
    {
        return None;
    }
    units
        .iter()
        .try_fold(0_u32, |n, &u| n.checked_mul(10)?.checked_add(digit(u)?))
        .filter(|&n| n != u32::MAX)
}

impl Object {
    pub fn new() -> Self {
        Self::default()
    }

    /// `.len()` is `Object.keys(o).length`.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: impl Into<JsString>) -> Option<&Value> {
        self.entries.get(&key.into())
    }

    pub fn get_mut(&mut self, key: impl Into<JsString>) -> Option<&mut Value> {
        self.entries.get_mut(&key.into())
    }

    pub fn contains_key(&self, key: impl Into<JsString>) -> bool {
        self.entries.contains_key(&key.into())
    }

    /// Assigns a property: an existing key keeps its place.
    pub fn insert(&mut self, key: impl Into<JsString>, value: impl Into<Value>) -> Option<Value> {
        let key = key.into();
        if let Some(slot) = self.entries.get_mut(&key) {
            return Some(std::mem::replace(slot, value.into()));
        }
        self.indices += usize::from(array_index(&key).is_some());
        self.entries.insert(key, value.into());
        None
    }

    /// `delete o[key]`; assigned again, the key goes to the end.
    pub fn remove(&mut self, key: impl Into<JsString>) -> Option<Value> {
        let key = key.into();
        let old = self.entries.remove(&key);
        if old.is_some() && array_index(&key).is_some() {
            self.indices -= 1;
        }
        old
    }

    /// `Object.entries(o)`.
    pub fn iter(&self) -> impl Iterator<Item = (&JsString, &Value)> {
        let mut indices: Vec<(u32, (&JsString, &Value))> = Vec::new();
        if self.indices > 0 {
            indices = self
                .entries
                .iter()
                .filter_map(|(k, v)| Some((array_index(k)?, (k, v))))
                .collect();
            indices.sort_unstable_by_key(|(n, _)| *n);
        }
        let named = self.indices > 0;
        indices.into_iter().map(|(_, entry)| entry).chain(
            self.entries
                .iter()
                .filter(move |(k, _)| !named || array_index(k).is_none()),
        )
    }

    /// `Object.keys(o)`.
    pub fn keys(&self) -> impl Iterator<Item = &JsString> {
        self.iter().map(|(k, _)| k)
    }
}

/// Derived, dropping objects nested as deep as [`super::parse`] takes overflows a small stack.
impl Drop for Object {
    fn drop(&mut self) {
        // Arrays between two objects drop without a check of their own: the margin covers
        // `MAX_DEPTH` of them.
        const RED_ZONE: usize = 1024 * 1024;
        const PIECE: usize = 4 * 1024 * 1024;
        if !self.entries.is_empty() {
            stacker::maybe_grow(RED_ZONE, PIECE, || self.entries.clear());
        }
    }
}

/// Equal when they hold the same properties in the same listed order.
impl PartialEq for Object {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl<K: Into<JsString>, V: Into<Value>> FromIterator<(K, V)> for Object {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        let mut object = Object::new();
        for (key, value) in entries {
            object.insert(key, value);
        }
        object
    }
}
