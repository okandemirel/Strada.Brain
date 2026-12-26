//! Stand-ins shared by the `a_*` tests.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_js::json::{Object, Value};

pub fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub fn object(json: &str) -> Object {
    let value = sb_js::json::parse(json).unwrap();
    match &value {
        Value::Object(object) => object.clone(),
        other => panic!("not an object: {other:?}"),
    }
}

pub fn run<F: Future<Output = ()> + 'static>(test: F) {
    sb_rt::run(test).unwrap();
}

pub fn task(r#type: TaskType, criticality: TaskCriticality) -> TaskClassification {
    TaskClassification {
        r#type,
        complexity: TaskComplexity::Simple,
        criticality,
    }
}

pub struct NamedOnly(pub String);

#[async_trait::async_trait(?Send)]
impl IAIProvider for NamedOnly {
    fn name(&self) -> String {
        self.0.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: true,
            tool_calling: true,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("no call was expected"))
    }
}

pub fn provider(name: &str) -> Rc<dyn IAIProvider> {
    Rc::new(NamedOnly(name.to_owned()))
}

pub fn same(a: &Rc<dyn IAIProvider>, b: &Rc<dyn IAIProvider>) -> bool {
    std::ptr::addr_eq(Rc::as_ptr(a), Rc::as_ptr(b))
}

/// The calls a stand-in received.
pub type Calls<T> = Rc<RefCell<Vec<T>>>;
