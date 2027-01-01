//! What a golden run replaces of the boot (`vi.mock` of `bootstrap-channels` and
//! `framework-vault-targets`, in the original's tests). Never in a product build.

use std::cell::RefCell;
use std::rc::Rc;

use sb_channels::channels::hub::hub_channel::HubMember;
use sb_retrieval::vault::framework_vault_targets::FrameworkVaultTarget;

#[derive(Default)]
struct Edges {
    channel: Option<Rc<dyn HubMember>>,
    no_framework_targets: bool,
}

thread_local! {
    static EDGES: RefCell<Edges> = RefCell::default();
}

/// `initializeChannel` hands out `channel` from now on.
pub fn replace_channel(channel: Rc<dyn HubMember>) {
    EDGES.with_borrow_mut(|edges| edges.channel = Some(channel));
}

/// `frameworkVaultTargets` offers no target from now on.
pub fn no_framework_vault_targets() {
    EDGES.with_borrow_mut(|edges| edges.no_framework_targets = true);
}

/// Every replacement is undone.
pub fn reset() {
    EDGES.take();
}

pub(crate) fn channel() -> Option<Rc<dyn HubMember>> {
    EDGES.with_borrow(|edges| edges.channel.clone())
}

pub(crate) fn framework_targets(targets: Vec<FrameworkVaultTarget>) -> Vec<FrameworkVaultTarget> {
    if EDGES.with_borrow(|edges| edges.no_framework_targets) {
        Vec::new()
    } else {
        targets
    }
}
