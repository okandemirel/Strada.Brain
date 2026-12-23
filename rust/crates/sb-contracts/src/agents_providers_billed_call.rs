//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct ServedUsage {
    pub provider: String,
    pub model: Option<String>,
    pub usage: crate::agents_providers_provider_core_interface::TokenUsage,
}

pub type ServedUsageSink = std::rc::Rc<dyn Fn(crate::agents_providers_billed_call::ServedUsage)>;
