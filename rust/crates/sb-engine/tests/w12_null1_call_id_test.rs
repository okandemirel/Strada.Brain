//! A tool call's id reaches `tool.started`, `tool.finished` and the trace as the value it is.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod ported_integration_support;

use ported_integration_support::*;
use sb_contracts::agent_core::events::agent_event::EmittableEvent;
use sb_engine::agent_core::runner::agent_runner::RunnerMode;
use sb_js::json::Value;

#[test]
fn a_call_id_that_is_no_text_is_carried_as_it_is() {
    for id in [Value::Number(7.0), Value::Null, Value::Undefined] {
        let mut answer = tools("", &[("tc-1", "file_read")]);
        answer.tool_calls[0].id = id.clone();
        let script = answers(vec![answer, reply("Done.")]);
        let (result, world) = Case::new(RunnerMode::Worker, script).run();

        let seen = world.seen.borrow();
        let ids: Vec<&Value> = seen
            .events
            .iter()
            .filter_map(|event| match event {
                EmittableEvent::ToolStarted { tool_call_id, .. }
                | EmittableEvent::ToolFinished { tool_call_id, .. } => Some(tool_call_id),
                _ => None,
            })
            .collect();
        assert_eq!(ids, [&id, &id]);
        assert_eq!(result.tool_trace[0].tool_call_id.as_ref(), Some(&id));
    }
}
