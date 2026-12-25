//! The usage declarations of `agents/providers/billed-call.ts`.

use super::provider_core_interface::TokenUsage;

#[derive(Clone, Debug, PartialEq)]
pub struct ServedUsage {
    pub provider: String,
    pub model: Option<String>,
    pub usage: TokenUsage,
}

pub type ServedUsageSink = std::rc::Rc<dyn Fn(ServedUsage)>;
