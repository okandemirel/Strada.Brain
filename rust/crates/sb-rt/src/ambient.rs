//! `AsyncLocalStorage`: values that follow a chain of calls into its awaits, its timers and the
//! work it detaches. One chain holds a value per type; an inner one hides an outer one.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::future::{Future, poll_fn};
use std::rc::Rc;

/// `None` hides the value of the outer chain: `run(null, ...)`.
type Store = (TypeId, Option<Rc<dyn Any>>);

/// One value per type, copied when a chain sets one, as Node copies its frame: a chain that
/// restarts itself for ever holds as much as one that runs once.
#[derive(Clone, Default)]
pub struct Ambient(Option<Rc<[Store]>>);

impl Ambient {
    /// `AsyncLocalStorage.snapshot()`: the chain of the caller, for work that comes back later
    /// from outside it.
    pub fn snapshot() -> Self {
        current()
    }

    /// Calls `run` under this chain; what it starts keeps it.
    pub fn run<R>(&self, run: impl FnOnce() -> R) -> R {
        struct Restore(Ambient);
        impl Drop for Restore {
            fn drop(&mut self) {
                enter(std::mem::take(&mut self.0));
            }
        }
        let _outer = Restore(enter(self.clone()));
        run()
    }
}

thread_local! {
    static CHAIN: RefCell<Ambient> = RefCell::default();
}

/// The chain that is current; `start` keeps it with the task.
pub(crate) fn enter(chain: Ambient) -> Ambient {
    CHAIN.replace(chain)
}

pub(crate) fn current() -> Ambient {
    CHAIN.with_borrow(Clone::clone)
}

/// `getStore()`.
pub fn ambient_of<T: 'static>() -> Option<Rc<T>> {
    let chain = current();
    let (_, value) = chain
        .0
        .as_deref()?
        .iter()
        .find(|(of, _)| *of == TypeId::of::<T>())?;
    value.clone()?.downcast().ok()
}

/// The current chain with this value in it.
fn with_value(of: TypeId, value: Option<Rc<dyn Any>>) -> Ambient {
    let outer = current();
    let mut stores: Vec<Store> = outer.0.as_deref().unwrap_or_default().to_vec();
    stores.retain(|(have, _)| *have != of);
    stores.push((of, value));
    Ambient(Some(stores.into()))
}

async fn under<F: Future>(of: TypeId, value: Option<Rc<dyn Any>>, future: F) -> F::Output {
    let chain = with_value(of, value);
    let mut future = std::pin::pin!(future);
    poll_fn(move |cx| {
        let outer = enter(chain.clone());
        let polled = future.as_mut().poll(cx);
        enter(outer);
        polled
    })
    .await
}

/// `run(value, fn)`. The chain is the caller's at the first poll, so `start` it or await it
/// where TypeScript calls `run`.
pub fn with_ambient<T: 'static, F: Future>(value: T, future: F) -> impl Future<Output = F::Output> {
    under(TypeId::of::<T>(), Some(Rc::new(value)), future)
}

/// `run(undefined, fn)` for the values of type `T`.
pub fn without_ambient<T: 'static, F: Future>(future: F) -> impl Future<Output = F::Output> {
    under(TypeId::of::<T>(), None, future)
}

/// `run(value, fn)` for a `fn` that is not awaited here: it, and what it starts, have the value.
pub fn ambient_scope<T: 'static, R>(value: T, run: impl FnOnce() -> R) -> R {
    struct Restore(Option<Ambient>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(outer) = self.0.take() {
                enter(outer);
            }
        }
    }
    let chain = with_value(TypeId::of::<T>(), Some(Rc::new(value)));
    let _outer = Restore(Some(enter(chain)));
    run()
}
