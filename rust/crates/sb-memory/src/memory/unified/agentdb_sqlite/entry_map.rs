//! The `Map<string, UnifiedMemoryEntry>` the agentdb helpers share: entries are objects changed
//! in place and compared by identity, listed in the order their keys were added, and a walk
//! over the map sees what is added or removed while it runs.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::UnifiedMemoryEntry;

/// One entry, shared by identity.
pub type EntryRef = Rc<RefCell<UnifiedMemoryEntry>>;

/// The one map of a store, shared with whoever walks or changes it.
pub type SharedEntries = Rc<RefCell<EntryMap>>;

pub fn entry_ref(entry: UnifiedMemoryEntry) -> EntryRef {
    Rc::new(RefCell::new(entry))
}

#[derive(Default)]
pub struct EntryMap {
    last: u64,
    by_place: BTreeMap<u64, (String, EntryRef)>,
    places: HashMap<String, u64>,
}

impl EntryMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    pub fn has(&self, id: &str) -> bool {
        self.places.contains_key(id)
    }

    pub fn get(&self, id: &str) -> Option<EntryRef> {
        let place = self.places.get(id)?;
        Some(self.by_place.get(place)?.1.clone())
    }

    /// `map.set`: a key that is there keeps its place.
    pub fn set(&mut self, id: &str, entry: EntryRef) {
        let place = match self.places.get(id) {
            Some(place) => *place,
            None => {
                self.last += 1;
                self.places.insert(id.to_owned(), self.last);
                self.last
            }
        };
        self.by_place.insert(place, (id.to_owned(), entry));
    }

    pub fn delete(&mut self, id: &str) -> bool {
        match self.places.remove(id) {
            Some(place) => self.by_place.remove(&place).is_some(),
            None => false,
        }
    }

    pub fn clear(&mut self) {
        self.by_place.clear();
        self.places.clear();
    }

    /// The entry after `place` (0 to start) and its place: one step of a walk over the live map.
    pub fn next_after(&self, place: u64) -> Option<(u64, EntryRef)> {
        self.by_place
            .range(place.saturating_add(1)..)
            .next()
            .map(|(place, (_, entry))| (*place, entry.clone()))
    }

    /// The entries as they are now, in order.
    pub fn values(&self) -> Vec<EntryRef> {
        self.by_place.values().map(|(_, e)| e.clone()).collect()
    }
}
