//! `src/tests/integration/mock-kimi-hook-scripts.test.ts`: the release smoke's mock provider.
//! `knows the agent loop's turn context header` is in `sb-session`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use sb_devtools::scripts::release::mock_kimi_hook::{
    Answer, FetchCall, PAOR_VERIFY_COMMAND, TURN_CONTEXT_HEADER, mock_fetch,
};
use sb_js::JsString;
use sb_js::json::{Value, parse, stringify};

const KIMI_URL: &str = "https://api.kimi.com/coding/v1/chat/completions";
const PAOR_PROMPT: &str = "Run the PAOR recovery smoke: let the initial approach fail, then replan and create Assets/paor-proof.txt with exact content 'paor ok'.";
const NOT_FOUND: &str =
    "Error: file not found: Assets/missing-proof.txt — that directory holds: Resources";
const MISSING: &str = r#"{"path":"Assets/missing-proof.txt"}"#;
const PAOR_WRITE: &str = r#"{"path":"Assets/paor-proof.txt","content":"paor ok\n"}"#;

fn quoted(text: &str) -> String {
    stringify(&Value::from(text)).unwrap()
}

fn said(role: &str, content: &str) -> String {
    format!(r#"{{"role":"{role}","content":{}}}"#, quoted(content))
}

fn system(content: &str) -> String {
    said("system", content)
}

fn user(content: &str) -> String {
    said("user", content)
}

fn tool_turn(id: &str, name: &str, input: &str, result: &str) -> [String; 2] {
    [
        format!(
            r#"{{"role":"assistant","content":null,"tool_calls":[{{"id":"{id}","type":"function","function":{{"name":"{name}","arguments":{}}}}}]}}"#,
            quoted(input)
        ),
        format!(
            r#"{{"role":"tool","tool_call_id":"{id}","content":{}}}"#,
            quoted(result)
        ),
    ]
}

fn turn_context(body: &str) -> String {
    format!("{TURN_CONTEXT_HEADER}\n\n{body}")
}

fn post(url: &str, body: &str) -> Answer {
    let call = FetchCall {
        url,
        body: Some(body),
    };
    mock_fetch(&call, 0.0, &mut |_| {})
}

fn response(url: &str, body: &str) -> (u16, Value) {
    match post(url, body) {
        Answer::Respond { status, body, .. } => (status, parse(&body).unwrap()),
        other => panic!("no response: {other:?}"),
    }
}

fn text(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn array(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).unwrap_or(&[])
}

/// The reply's text and its tool calls, each `(name, input)` with the input's JSON text.
fn complete(messages: &[String]) -> (String, Vec<(String, String)>) {
    let body = format!(r#"{{"messages":[{}],"stream":false}}"#, messages.join(","));
    let (_, reply) = response(KIMI_URL, &body);
    let message = array(reply.get("choices"))[0].get("message").unwrap();
    let tools = array(message.get("tool_calls"))
        .iter()
        .map(|call| {
            let function = call.get("function").unwrap();
            let input = parse(&text(function.get("arguments"))).unwrap();
            (text(function.get("name")), stringify(&input).unwrap())
        })
        .collect();
    (text(message.get("content")), tools)
}

fn call(name: &str, input: &str) -> Vec<(String, String)> {
    vec![(name.to_owned(), input.to_owned())]
}

fn after(start: &[String], more: impl IntoIterator<Item = String>) -> Vec<String> {
    start.iter().cloned().chain(more).collect()
}

fn failed(id: &str) -> [String; 2] {
    tool_turn(id, "file_read", MISSING, NOT_FOUND)
}

#[test]
fn fails_the_first_approach_twice_replans_writes_the_proof_runs_the_project_check_then_concludes() {
    let start = [system("You are Strada."), user(PAOR_PROMPT)];

    assert_eq!(complete(&start).1, call("file_read", MISSING));

    let after_one = after(&start, failed("r1"));
    // One failure does not send the loop to reflection; a second in a row does.
    assert_eq!(complete(&after_one).1, call("file_read", MISSING));

    let after_two = after(&after_one, failed("r2"));
    let (reflection, tools) = complete(&after(
        &after_two,
        [user(
            "## Reflection Phase\n\n### Recent Step Results\n\n- [FAIL] file_read: ...",
        )],
    ));
    assert!(sb_js::trim(&reflection).ends_with("**REPLAN**"));
    assert!(tools.is_empty());

    let mut replanning = vec![system(
        "You are Strada.\n\n## Replanning Phase\n\n### Failed Approaches",
    )];
    replanning.extend_from_slice(&after_two[1..]);
    replanning.push(user("Please create a new plan."));
    let (replan, tools) = complete(&replanning);
    // A write called in the replanning turn is refused: the replan is the plan alone.
    assert!(tools.is_empty());
    assert!(replan.contains("Create Assets/paor-proof.txt directly"));

    let executing = complete(&after(
        &after_two,
        [user(&format!(
            "Please create a new plan.\n\n{}",
            turn_context(&format!("## Current Plan\n\n{replan}"))
        ))],
    ));
    assert_eq!(executing.1, call("file_write", PAOR_WRITE));

    let mut after_write = after(&after_two, [user("Please create a new plan.")]);
    after_write.extend(tool_turn(
        "w1",
        "file_write",
        PAOR_WRITE,
        "File written: Assets/paor-proof.txt (2 lines, 8 bytes) (+.meta)",
    ));
    let command = format!(r#"{{"command":{}}}"#, quoted(PAOR_VERIFY_COMMAND));
    assert_eq!(complete(&after_write).1, call("shell_exec", &command));

    let after_check = after(
        &after_write,
        tool_turn(
            "v1",
            "shell_exec",
            &command,
            &format!(
                "$ {PAOR_VERIFY_COMMAND}\nExit code: 0 | Duration: 172ms\n\n--- stdout ---\npaor proof verified"
            ),
        ),
    );
    let done = complete(&after_check);
    assert_eq!(done.0, "PAOR recovery completed after replanning.");
    assert!(done.1.is_empty());

    // A verifier or loop-recovery prompt after the check does not restart the script.
    let again = complete(&after(
        &after_check,
        [user(
            "[VERIFIER PIPELINE] Internal verification is not clean yet.",
        )],
    ));
    assert_eq!(again.0, "PAOR recovery completed after replanning.");
}

#[test]
fn verifies_with_a_command_the_verifier_pipeline_counts_as_a_test_run() {
    assert_eq!(PAOR_VERIFY_COMMAND, "npm test");
}

#[test]
fn answers_the_users_request_when_the_last_user_turn_holds_only_the_turn_context() {
    let reply = complete(&[
        system("You are Strada."),
        user(
            "Adın Atlas olsun. Bundan sonra şu formatta cevap ver: önce kısa başlık, sonra 3 madde.",
        ),
        said("assistant", "**Plan**\n\n1. Adın Atlas olsun."),
        user(&turn_context(
            "## Current Plan\n\n1. Adın Atlas olsun.\n\nCurrent iteration: 0",
        )),
    ]);
    assert_eq!(reply.0, "Preference update acknowledged.");
}

#[test]
fn answers_the_words_before_the_turn_context_on_the_same_turn_not_the_plan_inside_it() {
    let context = turn_context("## Current Plan\n\nMy name is CodexTester, the user said earlier.");
    let reply = complete(&[
        system("You are Strada."),
        user(&format!("Reply with only: \"Atlas\"\n\n{context}")),
    ]);
    assert_eq!(
        reply.0,
        "Atlas\nExtra details that should never reach the user."
    );
}

#[test]
fn reads_the_replanning_phase_from_the_turn_context() {
    let mut messages = vec![system("You are Strada."), user(PAOR_PROMPT)];
    messages.extend(failed("r1"));
    messages.extend(failed("r2"));
    messages.push(user(&format!(
        "Please create a new plan.\n\n{}",
        turn_context("## Replanning Phase\n\n### Failed Approaches")
    )));
    let replan = complete(&messages);
    // Read as executing, this turn would write the proof; read as replanning, it is the plan alone.
    assert!(replan.1.is_empty());
    assert!(replan.0.contains("Create Assets/paor-proof.txt directly"));
}

/// Plans `task`, then takes the executing turn that follows the plan.
fn planned(task: &str) -> Vec<(String, String)> {
    let turn = |context: &str| {
        [
            system("You are Strada."),
            user(&format!("{task}\n\n{}", turn_context(context))),
        ]
    };
    let planning = complete(&turn("## PLAN Phase\n\nCreate a detailed numbered plan"));
    assert!(planning.1.is_empty());
    complete(&turn(&format!("## Current Plan\n\n{}", planning.0))).1
}

#[test]
fn reads_the_planning_phase_from_the_turn_context_the_autonomy_scenario_plans_before_it_writes() {
    let tools = planned(
        "Use file_write to create Assets/autonomy-proof.txt with exact content 'autonomy ok'.",
    );
    assert_eq!(
        tools,
        call(
            "file_write",
            r#"{"path":"Assets/autonomy-proof.txt","content":"autonomy ok\n"}"#
        )
    );
}

#[test]
fn reads_the_planning_phase_from_the_turn_context_the_delegation_scenario_plans_before_it_delegates()
 {
    let tools = planned(
        "Delegate a brief release-risk analysis to a sub-agent and return the delegated conclusion.",
    );
    let names: Vec<&str> = tools.iter().map(|t| t.0.as_str()).collect();
    assert_eq!(names, ["delegate_analysis"]);
}

#[test]
fn answers_the_shell_safety_review_with_the_json_decision_it_parses() {
    let review = complete(&[
        system("You are the shell safety arbiter for an autonomous coding agent."),
        user(&format!(
            "Mode: delegated\nTask: {PAOR_PROMPT}\n\nCommand:\nnpm test"
        )),
    ]);
    let decision = parse(&review.0).unwrap();
    assert_eq!(decision.get("decision"), Some(&Value::from("approve")));
    assert_eq!(decision.get("taskAligned"), Some(&Value::Bool(true)));
    assert_eq!(decision.get("bounded"), Some(&Value::Bool(true)));
    assert!(review.1.is_empty());
}

#[test]
fn answers_the_supervisors_node_review_with_a_verdict_not_prose() {
    let review = complete(&[
        system("You are Strada."),
        user(
            "Review this supervisor worker result for obvious correctness, completeness, and safety issues.\nWorker output:\nPAOR recovery completed after replanning.",
        ),
    ]);
    assert_eq!(
        stringify(&parse(&review.0).unwrap()).unwrap(),
        r#"{"verdict":"approve"}"#
    );
}

#[test]
fn answers_an_openai_compatible_embeddings_request_with_one_unit_vector_per_input() {
    let (status, body) = response(
        "https://dashscope-intl.aliyuncs.com/compatible-mode/v1/embeddings",
        r#"{"model":"text-embedding-v3","input":["alpha","beta"]}"#,
    );
    assert_eq!(status, 200);
    let data = array(body.get("data"));
    let indexes: Vec<Option<f64>> = data
        .iter()
        .map(|item| item.get("index").and_then(Value::as_number))
        .collect();
    assert_eq!(indexes, [Some(0.0), Some(1.0)]);
    for item in data {
        let embedding: Vec<f64> = array(item.get("embedding"))
            .iter()
            .map(|n| n.as_number().unwrap())
            .collect();
        assert_eq!(embedding.len(), 1024);
        let length = embedding.iter().map(|n| n * n).sum::<f64>().sqrt();
        assert!((length - 1.0).abs() < 5e-7, "{length}");
    }
}

#[test]
fn fails_a_request_to_any_other_host_the_way_an_offline_machine_does() {
    for url in [
        "https://raw.githubusercontent.com/example/prices.json",
        "https://docs.example.com/page",
    ] {
        let call = FetchCall { url, body: None };
        match mock_fetch(&call, 0.0, &mut |_| {}) {
            Answer::Reject { message, .. } => assert_eq!(message, "fetch failed"),
            other => panic!("answered: {other:?}"),
        }
    }
}
