//! What a golden run replaces of the provider factory (`vi.mock` of `provider-registry` and of
//! the seats' classes, in the original's tests). Never in a product build.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_interface::IAIProvider;

use crate::agents::providers::provider_registry::HasCapabilityCell;

/// A scripted seat: a provider with a capability cell of its own, as a real class has.
pub trait Seat: IAIProvider + HasCapabilityCell {}

impl<T: IAIProvider + HasCapabilityCell> Seat for T {}

/// `new Class(apiKey, model, baseUrl, label)`: the label is the seat's name.
pub type SeatFactory = Rc<dyn Fn(&str) -> Rc<dyn Seat>>;

#[derive(Default)]
struct Edges {
    whole: Option<Rc<dyn IAIProvider>>,
    seats: Vec<(String, SeatFactory)>,
}

thread_local! {
    static EDGES: RefCell<Edges> = RefCell::default();
}

/// `createProvider` and `buildProviderChain` hand out `provider` from now on.
pub fn replace_factory(provider: Rc<dyn IAIProvider>) {
    EDGES.with_borrow_mut(|edges| edges.whole = Some(provider));
}

/// The class of the seat `name` is `seat` from now on.
pub fn replace_seat(name: &str, seat: SeatFactory) {
    EDGES.with_borrow_mut(|edges| {
        edges.seats.retain(|(own, _)| own != name);
        edges.seats.push((name.to_owned(), seat));
    });
}

/// Every replacement is undone.
pub fn reset() {
    EDGES.take();
}

/// What the replaced factory hands out, if it is replaced.
pub fn whole() -> Option<Rc<dyn IAIProvider>> {
    EDGES.with_borrow(|edges| edges.whole.clone())
}

pub(crate) fn seat(name: &str) -> Option<SeatFactory> {
    EDGES.with_borrow(|edges| {
        edges
            .seats
            .iter()
            .find(|(own, _)| own == name)
            .map(|(_, seat)| seat.clone())
    })
}
