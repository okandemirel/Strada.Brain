//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[async_trait::async_trait(?Send)]
pub trait IOrchestrator {
    fn create_agent_core_port(&self) -> Result<sb_js::json::Value, crate::AppError>;
    fn get_agent_core_clock(&self) -> Result<sb_js::json::Value, crate::AppError>;
    fn set_liveness_callback(
        &self,
        callback: std::rc::Rc<dyn Fn()>,
    ) -> Result<Option<()>, crate::AppError>;
}
