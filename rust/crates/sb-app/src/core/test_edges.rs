//! What a golden run replaces of the boot (`vi.mock` of `bootstrap-channels` and
//! `framework-vault-targets`, in the original's tests). Never in a product build.

use std::cell::RefCell;
use std::rc::Rc;

use sb_channels::channels::hub::hub_channel::HubMember;
use sb_retrieval::vault::framework_vault_targets::FrameworkVaultTarget;

/// What `initializeChannel` calls.
pub type ChannelFactory = Rc<dyn Fn() -> Rc<dyn HubMember>>;

#[derive(Default)]
struct Edges {
    channel: Option<ChannelFactory>,
    no_framework_targets: bool,
    /// The address of each unified budget manager the boot built.
    budgets: Vec<usize>,
    /// The address of the manager each wiring of model selection was handed.
    selection_budgets: Vec<usize>,
}

thread_local! {
    static EDGES: RefCell<Edges> = RefCell::default();
}

/// `initializeChannel` hands out what `channel` builds from now on.
pub fn replace_channel(channel: ChannelFactory) {
    EDGES.with_borrow_mut(|edges| edges.channel = Some(channel));
}

/// `frameworkVaultTargets` offers no target from now on.
pub fn no_framework_vault_targets() {
    EDGES.with_borrow_mut(|edges| edges.no_framework_targets = true);
}

pub(crate) fn budget_built(at: usize) {
    EDGES.with_borrow_mut(|edges| edges.budgets.push(at));
}

pub(crate) fn selection_wired(budget: usize) {
    EDGES.with_borrow_mut(|edges| edges.selection_budgets.push(budget));
}

/// The managers built, and those handed to model selection, since the last [`reset`].
pub fn budgets() -> (Vec<usize>, Vec<usize>) {
    EDGES.with_borrow(|edges| (edges.budgets.clone(), edges.selection_budgets.clone()))
}

/// Every replacement is undone.
pub fn reset() {
    EDGES.take();
}

pub(crate) fn channel() -> Option<Rc<dyn HubMember>> {
    let factory = EDGES.with_borrow(|edges| edges.channel.clone());
    factory.map(|build| build())
}

pub(crate) fn framework_targets(targets: Vec<FrameworkVaultTarget>) -> Vec<FrameworkVaultTarget> {
    if EDGES.with_borrow(|edges| edges.no_framework_targets) {
        Vec::new()
    } else {
        targets
    }
}
