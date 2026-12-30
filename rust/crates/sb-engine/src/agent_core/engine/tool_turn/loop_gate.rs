//! The control-loop tracker's mark of a turn, and the read-only stall it reports.

use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_log::{Meta, get_logger_safe};
use sb_verify::agents::autonomy::control_loop_tracker::read_only_streak_gate;

use crate::agent_core::engine::engine_deps::EngineRunContext;

/// `${tc.name}:${JSON.stringify(tc.input ?? {}).slice(0, 300)}`.
fn fingerprint(call: &ToolCall) -> Result<JsString, sb_contracts::AppError> {
    let empty = Value::Object(sb_js::json::Object::default());
    let input = match &call.input {
        Value::Null | Value::Undefined => &empty,
        input => input,
    };
    let text = stringify(input).map_err(crate::error::js_error)?;
    let mut out = JsString::from(format!("{}:", call.name).as_str());
    out.push(&JsString::from(text.as_str()).slice(0, Some(300)));
    Ok(out)
}

/// Marks each call, records verified progress, and asks about a read-only stall: the tracker's
/// own check runs only once something else raises a gate. Returns the note the model is told.
pub fn mark_tool_turn(
    run_ctx: &EngineRunContext,
    tool_calls: &[ToolCall],
    tool_results: &[ToolResult],
    clean_verdicts_before: u32,
    iteration: f64,
) -> Result<Option<JsString>, sb_contracts::AppError> {
    let Some(tracker) = &run_ctx.control_loop_tracker else {
        return Ok(None);
    };
    let mut tracker = tracker.borrow_mut();
    for call in tool_calls {
        // The later of two results with one id is the map's.
        let result = tool_results
            .iter()
            .rev()
            .find(|r| r.tool_call_id == call.id);
        // The result rides along: a check polled with one answer is a stall.
        let outcome = result.map(|r| {
            let mut out = JsString::from(if r.is_error == Some(true) {
                "error:"
            } else {
                "ok:"
            });
            out.push(&r.content);
            out
        });
        tracker.mark_tool_execution(
            Some(&call.name),
            Some(&fingerprint(call)?),
            outcome.as_ref(),
        );
    }
    // A clean check with no change since the last reset earns nothing.
    if run_ctx.self_verification.borrow().get_clean_verdict_count() > clean_verdicts_before
        && tracker.had_mutations_since_last_reset()
    {
        tracker.mark_verification_clean(iteration);
    }
    let Some(stall) = tracker.take_unreported_read_only_stall() else {
        return Ok(None);
    };
    let mut meta = Meta::new();
    meta.insert("chatId", Value::from(run_ctx.chat_id.as_str()));
    meta.insert("calls", Value::Number(f64::from(stall.calls)));
    meta.insert("reason", Value::from(stall.reason.as_str()));
    get_logger_safe()
        .warn("Read-only stall", Some(meta))
        .map_err(|e| sb_contracts::AppError::new(e.message))?;
    // The model is told, and from the second streak on gets a write-only tool list.
    let level = tracker.get_read_only_streak_reports();
    let note = read_only_streak_gate(&stall, Some(f64::from(level)));
    if level >= 2 {
        run_ctx.restrict_to_progress_tools.set(true);
    }
    Ok(Some(JsString::from(note.as_str())))
}
