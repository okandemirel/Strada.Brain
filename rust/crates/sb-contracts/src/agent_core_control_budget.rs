//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[async_trait::async_trait(?Send)]
pub trait Budget {
    fn remaining_output_tokens(&self) -> Result<f64, crate::AppError>;
    fn remaining_cost_usd(&self) -> Result<f64, crate::AppError>;
    fn input_tokens_seen(&self) -> Result<f64, crate::AppError>;
    fn debit(
        &self,
        usage: crate::agent_core_control_budget::TokenUsage,
    ) -> Result<(), crate::AppError>;
    fn carve_child(
        &self,
        weight: f64,
        total_weight: f64,
    ) -> Result<crate::agent_core_control_budget::BudgetSlice, crate::AppError>;
    fn raise_output_cap(&self, new_cap: f64) -> Result<bool, crate::AppError>;
    fn output_token_cap(&self) -> Result<f64, crate::AppError>;
    fn spent_output_tokens(&self) -> Result<f64, crate::AppError>;
}

#[derive(Clone)]
pub struct BudgetSlice {
    pub output_tokens: f64,
    pub cost_usd: f64,
}

#[derive(Clone)]
pub struct ChildBudget {
    pub slice: crate::agent_core_control_budget::BudgetSlice,
    pub parent: std::rc::Rc<dyn crate::agent_core_control_budget::Budget>,
}

#[derive(Clone)]
pub struct TokenUsage {
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cost_usd: Option<f64>,
}
