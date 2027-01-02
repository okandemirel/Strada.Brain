//! `agent-core/events/learning-bridge.ts`: a run's `tool.finished` as the learning pipeline's
//! `tool:result`. No other event crosses over.

use std::rc::Rc;

use sb_contracts::agent_core::events::agent_event::{AgentEvent, EmittableEvent};
use sb_contracts::core::event_bus::{LearningEvent, ToolErrorDetails, ToolResultEvent};
use sb_contracts::learning::error_signature::to_signature_error_details;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{Emit, Thrown};

use super::event_bus::LiveSink;

struct Bridge {
    session_id: String,
    learning: Rc<dyn Emit<LearningEvent>>,
}

/// Only a structured signature: the category is mapped onto the closed set and the message is
/// its template.
fn signature(category: &str) -> Option<ToolErrorDetails> {
    let mut input = Object::new();
    input.insert(JsString::from("category"), Value::from(category));
    to_signature_error_details(&Value::Object(input), None).map(|details| ToolErrorDetails {
        code: details.code,
        category: details.category.as_str().to_owned(),
        message: details.message,
        file: details.file,
        line: details.line,
    })
}

impl LiveSink for Bridge {
    fn id(&self) -> &str {
        "learning-bridge"
    }

    fn deliver(&self, event: &Rc<AgentEvent>) -> Result<(), Thrown> {
        if let EmittableEvent::ToolFinished {
            tool_name,
            success,
            error_category,
            ..
        } = &event.body
        {
            let error_details = error_category
                .as_deref()
                .filter(|category| !success && !category.is_empty())
                .and_then(signature);
            self.learning
                .emit(&LearningEvent::ToolResult(ToolResultEvent {
                    session_id: self.session_id.clone(),
                    tool_name: tool_name.clone(),
                    input: Object::new().into(),
                    output: JsString::new(),
                    success: *success,
                    error_details,
                    retry_count: None,
                    task_run_id: None,
                    applied_instinct_ids: None,
                    timestamp: sb_rt::date_now(),
                }));
        }
        Ok(())
    }
}

pub fn create_learning_bridge_sink(
    session_id: &str,
    learning: Rc<dyn Emit<LearningEvent>>,
) -> Rc<dyn LiveSink> {
    Rc::new(Bridge {
        session_id: session_id.to_owned(),
        learning,
    })
}
