//! The budget declarations of `agent-core/control/budget.ts`.

/// The token usage a budget is debited with (not the provider's usage record).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TokenUsage {
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cost_usd: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BudgetSlice {
    pub output_tokens: f64,
    pub cost_usd: f64,
}

#[derive(Clone)]
pub struct ChildBudget {
    pub slice: BudgetSlice,
    pub parent: std::rc::Rc<dyn Budget>,
}

pub trait Budget {
    fn remaining_output_tokens(&self) -> f64;
    fn remaining_cost_usd(&self) -> f64;
    fn input_tokens_seen(&self) -> f64;
    fn debit(&self, usage: TokenUsage);
    fn carve_child(&self, weight: f64, total_weight: f64) -> BudgetSlice;
    fn raise_output_cap(&self, new_cap: f64) -> bool;
    fn output_token_cap(&self) -> f64;
    fn spent_output_tokens(&self) -> f64;
}
