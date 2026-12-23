//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[async_trait::async_trait(?Send)]
pub trait RunClockView {
    fn now(&self) -> Result<f64, crate::AppError>;
    fn remaining_task_ms(&self) -> Result<f64, crate::AppError>;
}
