use std::cell::RefCell;
use std::rc::Rc;

/// The one shared-state cell of the spine. The closure is synchronous and nothing hands out a
/// guard, so no borrow lives across an await. It must not reach the same cell again: a re-entrant
/// call panics, so an owner returns what it wants emitted and emits after.
pub struct Owned<S>(Rc<RefCell<S>>);

impl<S> Clone for Owned<S> {
    fn clone(&self) -> Self {
        Owned(self.0.clone())
    }
}

impl<S> Owned<S> {
    pub fn new(state: S) -> Self {
        Owned(Rc::new(RefCell::new(state)))
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut S) -> R) -> R {
        f(&mut self.0.borrow_mut())
    }
}
