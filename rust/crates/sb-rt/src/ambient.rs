//! `AsyncLocalStorage`: values that follow a chain of calls into its awaits, its timers and the
//! work it detaches. One chain holds a value per type; an inner one hides an outer one.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::future::{Future, poll_fn};
use std::rc::Rc;

struct Link {
    of: TypeId,
    /// `None` hides what is below: `run(null, ...)`.
    value: Option<Rc<dyn Any>>,
    below: Ambient,
}

#[derive(Clone, Default)]
pub struct Ambient(Option<Rc<Link>>);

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
    let mut chain = current();
    while let Some(link) = chain.0 {
        if link.of == TypeId::of::<T>() {
            return link.value.clone()?.downcast().ok();
        }
        chain = link.below.clone();
    }
    None
}

async fn under<F: Future>(of: TypeId, value: Option<Rc<dyn Any>>, future: F) -> F::Output {
    let chain = Ambient(Some(Rc::new(Link {
        of,
        value,
        below: current(),
    })));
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
