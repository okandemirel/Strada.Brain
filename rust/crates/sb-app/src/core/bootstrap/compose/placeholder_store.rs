//! W10-22, on the owner list: the vector store that switches vault embedding off
//! (`bootstrap.ts` 978-1008). Removable as a whole.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_retrieval::vault::embedding_adapter::{VectorHit, VectorStore};

#[derive(Default)]
struct PlaceholderStore {
    next_id: Cell<u64>,
    entries: RefCell<HashMap<u64, (Vec<f32>, Value)>>,
}

impl VectorStore for PlaceholderStore {
    fn add(&self, vector: Vec<f32>, payload: Value) -> Result<f64, AppError> {
        let id = self.next_id.get() + 1;
        self.next_id.set(id);
        self.entries.borrow_mut().insert(id, (vector, payload));
        Ok(id as f64)
    }

    fn remove(&self, id: f64) -> Result<(), AppError> {
        self.entries.borrow_mut().remove(&(id as u64));
        Ok(())
    }

    fn search(&self, _: Vec<f32>, _: f64) -> Result<Vec<VectorHit>, AppError> {
        Ok(Vec::new())
    }

    fn clear(&self) -> Result<(), AppError> {
        self.entries.borrow_mut().clear();
        self.next_id.set(0);
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        Some(false)
    }
}

/// One store for each vault: a shared one would let a rebuild clear another vault's vectors.
pub fn create_vault_vector_store() -> Rc<dyn VectorStore> {
    Rc::new(PlaceholderStore::default())
}
