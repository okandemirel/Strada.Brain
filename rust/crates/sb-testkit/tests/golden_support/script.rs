//! The script pieces and the readings of an outcome that the golden files share.

use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{StopReason, ToolCall};
use sb_js::json::{Object, Value, stringify};
use sb_js::{JsString, Regex, slice16};
use sb_testkit::tests::helpers::golden_run_edges::{
    ProviderCall, Reply, Step, offers, requires, say, text_of, tool_result_ids,
};
use sb_testkit::tests::helpers::golden_run_harness::{
    GoldenOutcome, GoldenRequest, Settled, golden_working_dir, isolation_disabled,
    settled_when_answered,
};
use sb_testkit::tests::helpers::mock_provider::PartialResponse;

pub fn problem(wrong: bool, text: impl FnOnce() -> String) -> Option<String> {
    wrong.then(text)
}

/// `.slice(0, 60)`.
pub fn cut(text: &str) -> String {
    slice16(text, 0, Some(60)).into_owned()
}

pub fn input(members: &[(&str, &str)]) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(*key, Value::from(*value));
    }
    Value::Object(out)
}

pub fn tool_call(id: &str, name: &str, input: Value) -> ToolCall {
    ToolCall {
        id: Value::from(id),
        name: name.to_owned().into(),
        input,
        provider_metadata: None,
    }
}

pub fn write_call(id: &str, path: &str, content: &str) -> ToolCall {
    tool_call(
        id,
        "file_write",
        input(&[("path", path), ("content", content)]),
    )
}

pub fn calling(text: &str, calls: Vec<ToolCall>) -> Reply {
    Reply::Answer(PartialResponse {
        text: Some(JsString::from(text)),
        tool_calls: Some(calls),
        stop_reason: Some(StopReason::ToolUse),
        usage: None,
    })
}

pub fn first_text(call: &ProviderCall) -> String {
    text_of(call.messages.first()).to_string_lossy()
}

pub fn last_text(call: &ProviderCall) -> String {
    text_of(call.messages.last()).to_string_lossy()
}

/// The worker's prompt starts with its task.
pub fn is_worker_on(task: &str, call: &ProviderCall) -> Option<String> {
    problem(!first_text(call).starts_with(task), || {
        format!("the worker's task is not \"{}…\"", cut(task))
    })
}

pub fn carries_result(call: &ProviderCall, id: &str) -> Option<String> {
    problem(
        !tool_result_ids(call.messages.last())
            .iter()
            .any(|i| i == id),
        || format!("the last message carries no result for {id}"),
    )
}

pub fn file_write_not_offered(call: &ProviderCall) -> Option<String> {
    problem(!offers(call, "file_write"), || {
        "file_write is not offered".to_owned()
    })
}

pub fn report_step(step: &str, task: &'static str, ids: &[&'static str], done: &str) -> Step {
    let ids = ids.to_vec();
    Step::new(
        step,
        move |call| {
            requires(
                std::iter::once(is_worker_on(task, call))
                    .chain(ids.iter().map(|id| carries_result(call, id))),
            )
        },
        say(done),
    )
}

pub fn verify_step(node: &str, done: &str) -> Step {
    let done = done.to_owned();
    Step::new(
        &format!("{node}: verify"),
        move |call| {
            let prompt = last_text(call);
            requires([
                problem(
                    !prompt.starts_with("Review this supervisor worker result"),
                    || "this is not the node verifier".to_owned(),
                ),
                problem(!prompt.contains(&format!("Worker output:\n{done}")), || {
                    format!("the verifier is not shown \"{done}\"")
                }),
            ])
        },
        say("{\"verdict\":\"approve\"}"),
    )
}

/// A worker outside the supervisor has its final draft reviewed before the user sees it.
pub fn review_step(step: &str, request: &'static str, draft: &'static str, reason: &str) -> Step {
    Step::new(
        step,
        move |call| {
            let prompt = last_text(call);
            requires([
                problem(
                    !prompt
                        .starts_with("Decide whether the current worker draft is safe to surface"),
                    || "this is not the visibility review".to_owned(),
                ),
                problem(
                    !prompt.contains(&format!("User request:\n{request}\n")),
                    || {
                        format!(
                            "the reviewer is not shown the request \"{}…\"",
                            cut(request)
                        )
                    },
                ),
                problem(
                    !prompt.contains(&format!("Candidate visible draft:\n{draft}")),
                    || format!("the reviewer is not shown \"{draft}\""),
                ),
            ])
        },
        say(&format!(
            "{{\"decision\":\"allow\",\"reason\":\"{reason}\"}}"
        )),
    )
}

pub fn two_nodes(first: &str, second: &str) -> String {
    let node = |id: &str, task: &str, after: &[&str]| {
        let mut out = Object::new();
        out.insert("id", Value::from(id));
        out.insert("task", Value::from(task));
        out.insert(
            "dependsOn",
            Value::Array(after.iter().map(|a| Value::from(*a)).collect()),
        );
        out.insert("needsFurtherDecomposition", Value::Bool(false));
        Value::Object(out)
    };
    let mut out = Object::new();
    out.insert(
        "nodes",
        Value::Array(vec![node("s1", first, &[]), node("s2", second, &["s1"])]),
    );
    stringify(&Value::Object(out)).unwrap()
}

// ─── The request and what it left ────────────────────────────────────────────

pub fn request(name: &str, request: &str, script: &[Step]) -> GoldenRequest {
    let settled: Settled = Rc::new(settled_when_answered);
    GoldenRequest {
        name: name.to_owned(),
        request: request.to_owned(),
        script: script.to_vec(),
        chain: None,
        heartbeat_after_ms: None,
        settled,
    }
}

pub fn steps(script: &[Step]) -> Vec<String> {
    script.iter().map(|s| s.step.clone()).collect()
}

pub fn no_stray_entries(run: &GoldenOutcome) {
    assert_eq!(
        run.stray_entries,
        Vec::<String>::new(),
        "the run wrote into the working directory {}: a path resolved against it",
        golden_working_dir().display()
    );
}

pub fn had_leases(run: &GoldenOutcome) {
    assert_eq!(
        isolation_disabled(run),
        Vec::<String>::new(),
        "the run had no workspace leases"
    );
}

pub fn leases_released(run: &GoldenOutcome) {
    assert_eq!(
        std::fs::read_dir(&run.lease_root).unwrap().count(),
        0,
        "a lease was never released"
    );
}

pub fn no_violations(run: &GoldenOutcome, script: &[Step]) {
    assert_eq!(run.violations, Vec::<JsString>::new());
    assert_eq!(run.served, steps(script));
}

pub fn read(run: &GoldenOutcome, path: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(&run.project).join(path)).unwrap()
}

/// `toolResults.map(r => ({ id: r.toolCallId, isError: r.isError }))`.
pub fn result_flags(run: &GoldenOutcome) -> Vec<(String, bool)> {
    run.tool_results
        .iter()
        .map(|r| {
            (
                r.tool_call_id.as_str().unwrap().to_string_lossy(),
                r.is_error,
            )
        })
        .collect()
}

pub fn flags(expected: &[(&str, bool)]) -> Vec<(String, bool)> {
    expected
        .iter()
        .map(|(id, e)| ((*id).to_owned(), *e))
        .collect()
}

pub fn texts(run: &GoldenOutcome) -> Vec<String> {
    run.delivered
        .iter()
        .map(|m| m.text.to_string_lossy())
        .collect()
}

/// Every progress note the run's task records hold, oldest task first.
pub fn progress_of(run: &GoldenOutcome) -> Vec<String> {
    run.tasks
        .iter()
        .flat_map(|t| t.progress.iter().map(|p| p.message.to_string_lossy()))
        .collect()
}

pub fn assert_statuses(run: &GoldenOutcome, expected: &[&str]) {
    let statuses: Vec<&str> = run.tasks.iter().map(|t| t.status.as_str()).collect();
    assert_eq!(
        statuses,
        expected,
        "task error: {}",
        run.task
            .as_ref()
            .and_then(|t| t.error.as_ref())
            .map_or_else(|| "none".to_owned(), JsString::to_string_lossy)
    );
}

pub fn result_of(run: &GoldenOutcome) -> Option<String> {
    run.task
        .as_ref()
        .and_then(|t| t.result.as_ref())
        .map(JsString::to_string_lossy)
}

pub fn error_of(run: &GoldenOutcome) -> Option<String> {
    run.task
        .as_ref()
        .and_then(|t| t.error.as_ref())
        .map(JsString::to_string_lossy)
}

pub fn matches(source: &str, text: &str) -> bool {
    Regex::new(source, "").unwrap().test(text).unwrap()
}

/// What bootstrap tells every chat when it starts: not part of any run.
pub fn is_system_status(text: &str) -> bool {
    matches("^\\*System Status\\*\\n", text)
}

/// `expect(texts(run)).toEqual([SYSTEM_STATUS, ...rest])`.
pub fn assert_read(run: &GoldenOutcome, rest: &[&str]) {
    let read = texts(run);
    assert!(
        read.first().is_some_and(|t| is_system_status(t)),
        "{read:?}"
    );
    assert_eq!(read[1..], *rest);
}

pub fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}
