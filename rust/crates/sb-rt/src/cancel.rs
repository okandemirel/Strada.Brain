//! `agent-core/control/cancel-reason.ts` and `cancel-token.ts`.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use crate::Thrown;
use crate::abort::{AbortController, AbortReason, AbortSignal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeLevel {
    Task,
    Call,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenResource {
    Tokens,
    Cost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerdictCause {
    Health,
    LoopDetected,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CancelReason {
    UserCancel,
    TaskWinddown,
    FirstSuccessSatisfied,
    ParentCancelled { root_cause: Rc<CancelReason> },
    ProviderStall { scope: ScopeLevel },
    HardTimeout { scope: ScopeLevel },
    TaskInactivity,
    BudgetExhausted { resource: TokenResource },
    VerdictStop { cause: VerdictCause },
}

/// A deep tree hands each level a reason that holds the one above: nothing walks or frees that
/// chain by recursion.
impl Drop for CancelReason {
    fn drop(&mut self) {
        let Self::ParentCancelled { root_cause } = self else {
            return;
        };
        if !matches!(**root_cause, Self::ParentCancelled { .. }) {
            return;
        }
        let leaf = Rc::new(Self::UserCancel);
        let mut next = std::mem::replace(root_cause, leaf.clone());
        while let Some(Self::ParentCancelled { root_cause }) = Rc::get_mut(&mut next) {
            next = std::mem::replace(root_cause, leaf.clone());
        }
    }
}

impl CancelReason {
    /// The reason under every `parent-cancelled`, and how many there are.
    fn root(&self) -> (usize, &CancelReason) {
        let (mut wraps, mut at) = (0, self);
        while let Self::ParentCancelled { root_cause } = at {
            at = root_cause;
            wraps += 1;
        }
        (wraps, at)
    }

    /// Control-plane cancels, which never count against a provider or a capability.
    pub fn is_benign(&self) -> bool {
        matches!(
            self.root().1,
            Self::UserCancel | Self::TaskWinddown | Self::FirstSuccessSatisfied
        )
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::UserCancel => "user-cancel",
            Self::TaskWinddown => "task-winddown",
            Self::FirstSuccessSatisfied => "first-success-satisfied",
            Self::ParentCancelled { .. } => "parent-cancelled",
            Self::ProviderStall { .. } => "provider-stall",
            Self::HardTimeout { .. } => "hard-timeout",
            Self::TaskInactivity => "task-inactivity",
            Self::BudgetExhausted { .. } => "budget-exhausted",
            Self::VerdictStop { .. } => "verdict-stop",
        }
    }

    /// The short label for logs and events.
    pub fn describe(&self) -> String {
        let (wraps, root) = self.root();
        format!(
            "{}{}{}",
            "parent-cancelled(".repeat(wraps),
            root.describe_root(),
            ")".repeat(wraps)
        )
    }

    fn describe_root(&self) -> String {
        let scope = |scope: &ScopeLevel| match scope {
            ScopeLevel::Task => "task",
            ScopeLevel::Call => "call",
        };
        let kind = self.kind();
        match self {
            Self::ProviderStall { scope: s } | Self::HardTimeout { scope: s } => {
                format!("{kind}:{}", scope(s))
            }
            Self::BudgetExhausted { resource } => match resource {
                TokenResource::Tokens => format!("{kind}:tokens"),
                TokenResource::Cost => format!("{kind}:cost"),
            },
            Self::VerdictStop { cause } => match cause {
                VerdictCause::Health => format!("{kind}:health"),
                VerdictCause::LoopDetected => format!("{kind}:loop-detected"),
            },
            _ => kind.to_owned(),
        }
    }
}

type Callback = Box<dyn FnOnce(&CancelReason) -> Result<(), Thrown>>;

/// Entries by age. Taken one at a time, so that a callback can remove a later one, as deleting
/// from a `Map` under iteration does.
type Entries<T> = RefCell<BTreeMap<u64, T>>;

#[derive(Default)]
struct Node {
    controller: AbortController,
    reason: RefCell<Option<CancelReason>>,
    children: Entries<CancelToken>,
    in_flight: Entries<Callback>,
    abort_callbacks: Entries<Callback>,
    next: Cell<u64>,
    /// The parent, and this token's key among its children.
    parent: Option<(Weak<Node>, u64)>,
}

/// A chain of children, dropped one by one: each inside the other would end the stack.
impl Drop for Node {
    fn drop(&mut self) {
        let mut pending: Vec<CancelToken> = std::mem::take(self.children.get_mut())
            .into_values()
            .collect();
        while let Some(token) = pending.pop() {
            if let Some(mut node) = Rc::into_inner(token.0) {
                pending.extend(std::mem::take(node.children.get_mut()).into_values());
            }
        }
    }
}

impl Node {
    fn key(&self) -> u64 {
        let key = self.next.get();
        self.next.set(key + 1);
        key
    }
}

/// Clones are the same token.
#[derive(Clone, Default)]
pub struct CancelToken(Rc<Node>);

#[derive(Clone, Copy)]
enum List {
    InFlight,
    AbortCallbacks,
}

/// Undoes a registration; a second call does nothing.
#[must_use]
pub struct Registration(Option<(Weak<Node>, List, u64)>);

impl Registration {
    pub fn dispose(&self) {
        let Some((node, list, key)) = &self.0 else {
            return;
        };
        let Some(node) = node.upgrade() else { return };
        let removed = node.list(*list).borrow_mut().remove(key);
        drop(removed);
    }
}

impl Node {
    fn list(&self, list: List) -> &Entries<Callback> {
        match list {
            List::InFlight => &self.in_flight,
            List::AbortCallbacks => &self.abort_callbacks,
        }
    }
}

fn pop<T>(entries: &Entries<T>) -> Option<T> {
    entries.borrow_mut().pop_first().map(|(_, entry)| entry)
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// The signal handed to a request.
    pub fn signal(&self) -> &AbortSignal {
        self.0.controller.signal()
    }

    pub fn reason(&self) -> Option<CancelReason> {
        self.0.reason.borrow().clone()
    }

    /// The signal's flag: still false while the in-flight aborters and the children run.
    pub fn aborted(&self) -> bool {
        self.0.controller.signal().aborted()
    }

    pub fn is_benign(&self) -> bool {
        self.0
            .reason
            .borrow()
            .as_ref()
            .is_some_and(CancelReason::is_benign)
    }

    pub fn child(&self) -> CancelToken {
        let key = self.0.key();
        let mut node = Node::default();
        node.parent = Some((Rc::downgrade(&self.0), key));
        let child = CancelToken(Rc::new(node));
        match self.reason() {
            Some(root) => child.cancel(CancelReason::ParentCancelled {
                root_cause: Rc::new(root),
            }),
            None => {
                self.0.children.borrow_mut().insert(key, child.clone());
            }
        }
        child
    }

    /// The first reason wins. In-flight work is aborted, then the children, then the signal,
    /// then the listeners; one that throws does not stop the rest.
    pub fn cancel(&self, reason: CancelReason) {
        {
            let mut slot = self.0.reason.borrow_mut();
            if slot.is_some() {
                return;
            }
            *slot = Some(reason.clone());
        }
        while let Some(abort) = pop(&self.0.in_flight) {
            let _ = abort(&reason);
        }
        let root_cause = Rc::new(reason.clone());
        while let Some(child) = pop(&self.0.children) {
            // The fan-out recurses, and no depth of tree may end the process.
            stacker::maybe_grow(128 * 1024, 4 * 1024 * 1024, || {
                child.cancel(CancelReason::ParentCancelled {
                    root_cause: root_cause.clone(),
                });
            });
        }
        self.0
            .controller
            .abort(AbortReason::Cancelled(root_cause.clone()));
        while let Some(callback) = pop(&self.0.abort_callbacks) {
            let _ = callback(&reason);
        }
        self.detach();
    }

    /// Unlinks from the parent without cancelling.
    pub fn detach(&self) {
        if let Some((parent, key)) = &self.0.parent
            && let Some(parent) = parent.upgrade()
        {
            let removed = parent.children.borrow_mut().remove(key);
            drop(removed);
        }
    }

    fn register(&self, list: List, callback: Callback) -> Result<Registration, Thrown> {
        if let Some(reason) = self.reason() {
            callback(&reason)?;
            return Ok(Registration(None));
        }
        let key = self.0.key();
        self.0.list(list).borrow_mut().insert(key, callback);
        Ok(Registration(Some((Rc::downgrade(&self.0), list, key))))
    }

    /// Work to abort on cancel. On a cancelled token it is aborted at once, and what it throws
    /// reaches the caller.
    pub fn register_in_flight(
        &self,
        abort: impl FnOnce(&CancelReason) -> Result<(), Thrown> + 'static,
    ) -> Result<Registration, Thrown> {
        self.register(List::InFlight, Box::new(abort))
    }

    /// `onAbort`; the registration is its unsubscribe function.
    pub fn on_abort(
        &self,
        callback: impl FnOnce(&CancelReason) -> Result<(), Thrown> + 'static,
    ) -> Result<Registration, Thrown> {
        self.register(List::AbortCallbacks, Box::new(callback))
    }
}
