//! `agent-core/control/budget.ts`: output tokens and billed cost of a run. Input tokens are
//! observability only and never a gate.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agent_core::control::budget::{Budget, BudgetSlice, ChildBudget, TokenUsage};

use crate::math::{js_max, js_min};

struct BudgetImpl {
    output_remaining: Cell<f64>,
    /// The current cap (== remaining + spent), so that a raise adds only the delta.
    output_cap: Cell<f64>,
    cost_remaining: Cell<f64>,
    input_seen: Cell<f64>,
    /// Kept apart from cap minus remaining, so that an infinite cap still has a finite spend.
    output_spent: Cell<f64>,
    parent: Option<Rc<dyn Budget>>,
}

impl Budget for BudgetImpl {
    fn remaining_output_tokens(&self) -> f64 {
        self.output_remaining.get()
    }

    fn remaining_cost_usd(&self) -> f64 {
        self.cost_remaining.get()
    }

    // The trait of `sb-contracts` declares it, though nothing in the product reads it.
    fn input_tokens_seen(&self) -> f64 {
        self.input_seen.get()
    }

    fn debit(&self, usage: TokenUsage) {
        self.input_seen
            .set(self.input_seen.get() + js_max(0.0, usage.input_tokens));
        self.output_remaining
            .set(self.output_remaining.get() - js_max(0.0, usage.output_tokens));
        self.output_spent
            .set(self.output_spent.get() + js_max(0.0, usage.output_tokens));
        self.cost_remaining
            .set(self.cost_remaining.get() - js_max(0.0, usage.cost_usd.unwrap_or(0.0)));
        // A child's spend is the parent's spend too.
        if let Some(parent) = &self.parent {
            parent.debit(usage);
        }
    }

    fn carve_child(&self, weight: f64, total_weight: f64) -> BudgetSlice {
        let frac = if total_weight > 0.0 {
            js_max(0.0, js_min(1.0, weight / total_weight))
        } else {
            0.0
        };
        BudgetSlice {
            output_tokens: (js_max(0.0, self.output_remaining.get()) * frac).floor(),
            cost_usd: js_max(0.0, self.cost_remaining.get()) * frac,
        }
    }

    fn raise_output_cap(&self, new_cap: f64) -> bool {
        let cap = self.output_cap.get();
        if new_cap > cap {
            self.output_remaining
                .set(self.output_remaining.get() + (new_cap - cap));
            self.output_cap.set(new_cap);
            true
        } else {
            false
        }
    }

    fn output_token_cap(&self) -> f64 {
        self.output_cap.get()
    }

    fn spent_output_tokens(&self) -> f64 {
        self.output_spent.get()
    }
}

/// `parent`: a delegated child's budget; every debit here is also debited there.
pub fn create_budget(
    output_cap: f64,
    cost_cap_usd: f64,
    parent: Option<Rc<dyn Budget>>,
) -> Rc<dyn Budget> {
    Rc::new(BudgetImpl {
        output_remaining: Cell::new(output_cap),
        output_cap: Cell::new(output_cap),
        cost_remaining: Cell::new(cost_cap_usd),
        input_seen: Cell::new(0.0),
        output_spent: Cell::new(0.0),
        parent,
    })
}

/// The live children of a pool, in the order they were opened.
type Live = Rc<RefCell<Vec<(u64, Rc<dyn Budget>)>>>;

/// One child opened from a [`ChildBudgetPool`]; `close` it when the child's run ends.
pub struct PooledChildBudget {
    pub child_budget: ChildBudget,
    live: Live,
    id: u64,
}

impl PooledChildBudget {
    pub fn close(&self) {
        let mut live = self.live.borrow_mut();
        live.retain(|(id, _)| *id != self.id);
    }
}

/// Slices of one parent budget for children that run at the same time, which together never
/// hold more than the parent has.
pub struct ChildBudgetPool {
    parent: Rc<dyn Budget>,
    slots: f64,
    live: Live,
    opened: Cell<u64>,
}

impl ChildBudgetPool {
    fn unheld(&self, total: f64, held: impl Fn(&dyn Budget) -> f64) -> f64 {
        if total == f64::INFINITY {
            return total;
        }
        let mut reserved = 0.0;
        for (_, child) in self.live.borrow().iter() {
            reserved += js_max(0.0, held(child.as_ref()));
        }
        js_max(0.0, total - reserved)
    }

    /// Carves the next child's slice: an even share of what no live child holds, over the free
    /// slots.
    pub fn open(&self) -> PooledChildBudget {
        let live = self.live.borrow().len() as f64;
        let share = 1.0 / js_max(1.0, self.slots.floor() - live);
        let output = self.parent.remaining_output_tokens();
        let output_tokens = (self.unheld(output, |b| b.remaining_output_tokens()) * share).floor();
        let cost = self.parent.remaining_cost_usd();
        let cost_usd = self.unheld(cost, |b| b.remaining_cost_usd()) * share;
        let slice = BudgetSlice {
            output_tokens,
            cost_usd,
        };
        // The holder is the child's parent: it gates the child's spend at the slice and passes
        // every debit on up, and while it is live its unspent remainder is held back.
        let holder = create_budget(
            slice.output_tokens,
            slice.cost_usd,
            Some(self.parent.clone()),
        );
        let id = self.opened.get();
        self.opened.set(id + 1);
        self.live.borrow_mut().push((id, holder.clone()));
        PooledChildBudget {
            child_budget: ChildBudget {
                slice,
                parent: holder,
            },
            live: self.live.clone(),
            id,
        }
    }
}

pub fn create_child_budget_pool(parent: Rc<dyn Budget>, slots: f64) -> ChildBudgetPool {
    ChildBudgetPool {
        parent,
        slots,
        live: Live::default(),
        opened: Cell::new(0),
    }
}
