//! `tests/integration/golden-run-failover.test.ts`: the first seat of a two-seat chain fails for
//! good, and the work finishes on the second.
#![allow(clippy::unwrap_used)]

mod golden_support;

use sb_js::json::{Value, parse};
use sb_testkit::tests::helpers::golden_run_edges::{
    ProviderCall, Reply, Step, offers, requires, say, scripted_seat,
};
use sb_testkit::tests::helpers::golden_run_harness::{GoldenOutcome, golden_test, run_golden};

use golden_support::script::*;

// ─── The chain ───────────────────────────────────────────────────────────────

const CHAIN: [&str; 2] = ["deepseek", "kimi"];
/// What each seat's provider class calls itself.
const DEEPSEEK: &str = "DeepSeek";
const KIMI: &str = "Kimi (Moonshot)";

const HOUR_MS: f64 = 60.0 * 60.0 * 1000.0;
/// How long a refused key keeps its seat benched.
const CREDENTIAL_BENCH_MS: f64 = 8.0 * HOUR_MS;
/// How long an overloaded seat of a chain with a sibling is cooled down, on its first episode.
const OVERLOAD_COOLDOWN_MS: f64 = 5.0 * 60.0 * 1000.0;

/// The 401 an OpenAI-compatible seat throws once its retries are spent.
fn key_refused() -> String {
    format!(
        "{DEEPSEEK} API error 401: {{\"error\":{{\"message\":\"invalid api key\",\"type\":\"authentication_error\"}}}}"
    )
}

/// What the user reads once when the key is refused.
fn bench_sentence() -> String {
    format!(
        "{DEEPSEEK}'s key was refused, so it is set aside for this session (8 h); the work continues on {KIMI}."
    )
}

/// What the task record keeps with the refusal.
fn bench_note() -> String {
    format!(
        "Provider {DEEPSEEK} benched for 8 h after its key was refused; the work continues on {KIMI}. Error: {}",
        key_refused()
    )
}

/// The 503 it throws once fetch-with-retry has retried the overload and given up.
fn overloaded() -> String {
    format!(
        "{DEEPSEEK} API error 503: {{\"error\":{{\"message\":\"the upstream is overloaded\"}}}}"
    )
}

// ─── Script pieces ───────────────────────────────────────────────────────────

fn seated(mut step: Step, seat: &str) -> Step {
    step.seat = Some(seat.to_owned());
    step
}

fn plan_step(step: &str, seat: &str, task: &'static str) -> Step {
    seated(
        Step::new(
            step,
            move |call: &ProviderCall| {
                requires([
                    is_worker_on(task, call),
                    problem(call.messages.len() != 1, || {
                        format!("the run is not fresh: {} message(s)", call.messages.len())
                    }),
                    // One tool list in every phase: a write called now is refused.
                    problem(!offers(call, "file_write"), || {
                        "the planning turn does not offer file_write".to_owned()
                    }),
                ])
            },
            say("Plan: write the file with file_write, then report."),
        ),
        seat,
    )
}

fn act_step(
    step: &str,
    seat: &str,
    task: &'static str,
    id: &str,
    path: &str,
    content: &str,
) -> Step {
    seated(
        Step::new(
            step,
            move |call| requires([is_worker_on(task, call), file_write_not_offered(call)]),
            calling("", vec![write_call(id, path, content)]),
        ),
        seat,
    )
}

fn report_on(step: &str, seat: &str, task: &'static str, id: &'static str, done: &str) -> Step {
    seated(report_step(step, task, &[id], done), seat)
}

/// A worker outside the supervisor has its final draft reviewed before the user sees it.
fn review_on(step: &str, seat: &str, request: &'static str, draft: &'static str) -> Step {
    seated(
        review_step(step, request, draft, "the requested file is written"),
        seat,
    )
}

/// With the work spread over both seats, one more call writes the user's answer.
fn answer_step(
    step: &str,
    seat: &str,
    request: &'static str,
    draft: &'static str,
    answer: &str,
) -> Step {
    seated(
        Step::new(
            step,
            move |call| {
                let prompt = last_text(call);
                requires([
                    problem(
                        !prompt.starts_with(
                            "Create the final user-facing response for this completed orchestrated task.",
                        ),
                        || "this is not the answer's synthesis".to_owned(),
                    ),
                    problem(
                        !prompt.contains(&format!("Original user request:\n{request}\n")),
                        || format!("the writer is not shown the request \"{}…\"", cut(request)),
                    ),
                    problem(!prompt.contains(&format!("Worker draft:\n{draft}")), || {
                        format!("the writer is not shown \"{draft}\"")
                    }),
                ])
            },
            say(answer),
        ),
        seat,
    )
}

/// The step's reply, replaced by the error the seat fails the call with.
fn fails_with(mut step: Step, message: &str) -> Step {
    step.reply = Reply::Fail(sb_contracts::AppError::new(message));
    step
}

// ─── Run 1: the first seat's key is refused ──────────────────────────────────

/// Under 60 characters: one worker, no supervisor.
const REFUSED_REQUEST: &str = "Create notes/lamp.txt containing the word LAMP.";
const LAMP_DONE: &str = "Wrote notes/lamp.txt.";

fn refused_script() -> Vec<Step> {
    vec![
        fails_with(
            plan_step(
                "plan, on deepseek: its key is refused",
                "deepseek",
                REFUSED_REQUEST,
            ),
            &key_refused(),
        ),
        plan_step(
            "plan, the same call handed to kimi",
            "kimi",
            REFUSED_REQUEST,
        ),
        act_step(
            "act, on kimi",
            "kimi",
            REFUSED_REQUEST,
            "call_lamp",
            "notes/lamp.txt",
            "LAMP\n",
        ),
        report_on(
            "report, on kimi",
            "kimi",
            REFUSED_REQUEST,
            "call_lamp",
            LAMP_DONE,
        ),
        // deepseek's role when it is healthy. Benched, it is not offered the call.
        review_on(
            "review the draft, on kimi",
            "kimi",
            REFUSED_REQUEST,
            LAMP_DONE,
        ),
    ]
}

// ─── Run 2: the first seat is overloaded mid-task ────────────────────────────

const OVERLOAD_REQUEST: &str = "Create notes/kite.txt containing the word KITE.";
const KITE_DONE: &str = "Wrote notes/kite.txt.";
const KITE_ANSWER: &str = "notes/kite.txt now holds the word KITE.";

fn overload_script() -> Vec<Step> {
    vec![
        plan_step("plan, on deepseek", "deepseek", OVERLOAD_REQUEST),
        act_step(
            "act, on kimi",
            "kimi",
            OVERLOAD_REQUEST,
            "call_kite",
            "notes/kite.txt",
            "KITE\n",
        ),
        report_on(
            "report, on kimi",
            "kimi",
            OVERLOAD_REQUEST,
            "call_kite",
            KITE_DONE,
        ),
        fails_with(
            review_on(
                "review the draft, on deepseek: it is overloaded",
                "deepseek",
                OVERLOAD_REQUEST,
                KITE_DONE,
            ),
            &overloaded(),
        ),
        review_on(
            "review the draft, the same call handed to kimi",
            "kimi",
            OVERLOAD_REQUEST,
            KITE_DONE,
        ),
        // deepseek's role, and it is cooled down: the chain skips it.
        answer_step(
            "write the answer, on kimi",
            "kimi",
            OVERLOAD_REQUEST,
            KITE_DONE,
            KITE_ANSWER,
        ),
    ]
}

// ─── What a run left behind ──────────────────────────────────────────────────

/// Every provider health record the next boot would restore, by the name it is kept under.
fn health_on_disk(run: &GoldenOutcome) -> Vec<(String, Value)> {
    let saved = parse(&std::fs::read_to_string(&run.provider_health_file).unwrap()).unwrap();
    let entries = saved
        .as_object()
        .and_then(|o| o.get("entries"))
        .and_then(Value::as_array);
    entries
        .map(|entries| {
            entries
                .iter()
                .map(|pair| {
                    let pair = pair.as_array().unwrap();
                    (pair[0].as_str().unwrap().to_string_lossy(), pair[1].clone())
                })
                .collect()
        })
        .unwrap_or_default()
}

fn field(value: &Value, key: &str) -> Value {
    value
        .as_object()
        .and_then(|o| o.get(key))
        .cloned()
        .unwrap_or(Value::Undefined)
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(sb_js::JsString::to_string_lossy)
}

fn meta_text(meta: &sb_js::json::Object, key: &str) -> String {
    meta.get(key)
        .and_then(text)
        .unwrap_or_else(|| "undefined".to_owned())
}

/// The member the chain logged for each attempt, in order. The labels are those
/// `FallbackChainProvider` logs its attempts under; the worker's own call log uses others.
fn chain_attempts(run: &GoldenOutcome) -> Vec<String> {
    run.logged
        .iter()
        .filter_map(|line| {
            if !["chat", "streaming"].contains(&meta_text(&line.meta, "label").as_str()) {
                return None;
            }
            let member = meta_text(&line.meta, "provider");
            match line.message.as_str() {
                "Provider call" => Some(format!("served by {member}")),
                "Provider call failed" => Some(format!("failed on {member}")),
                _ => None,
            }
        })
        .collect()
}

/// The seat each answered worker turn was billed to (its servedBy), in order.
fn turns_billed_to(run: &GoldenOutcome) -> Vec<String> {
    run.logged
        .iter()
        .filter(|line| line.message == "Provider call" && meta_text(&line.meta, "label") == "turn")
        .map(|line| meta_text(&line.meta, "provider"))
        .collect()
}

/// The meta of the first line the run logged that starts with `message`.
fn logged_meta<'a>(run: &'a GoldenOutcome, message: &str) -> &'a sb_js::json::Object {
    &run.logged
        .iter()
        .find(|line| line.message.starts_with(message))
        .unwrap_or_else(|| panic!("no line starts with {message}"))
        .meta
}

/// What the chain warns once a failure leaves it one live member.
const NO_FALLBACK_LEFT: &str = "Provider chain collapsed to a single working provider";

fn assert_collapsed(run: &GoldenOutcome) {
    let meta = logged_meta(run, NO_FALLBACK_LEFT);
    assert_eq!(meta.get("configured").and_then(number), Some(2.0));
    assert_eq!(meta.get("available").and_then(number), Some(1.0));
    assert_eq!(meta_text(meta, "liveProvider"), KIMI);
}

fn expect_clean_run(run: &GoldenOutcome, script: &[Step]) {
    no_stray_entries(run);
    had_leases(run);
    leases_released(run);
    no_violations(run, script);
}

fn assert_health(run: &GoldenOutcome, error: &str, started_at: f64, cooldown: f64) {
    let health = health_on_disk(run);
    assert_eq!(
        health
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["deepseek"]
    );
    let entry = &health[0].1;
    assert_eq!(text(&field(entry, "status")).as_deref(), Some("down"));
    assert_eq!(number(&field(entry, "consecutiveFailures")), Some(1.0));
    assert_eq!(text(&field(entry, "lastError")), Some(cut200(error)));
    let last_failure = number(&field(entry, "lastFailureAt")).unwrap();
    assert!(last_failure >= started_at);
    assert_eq!(
        number(&field(entry, "cooldownUntil")).unwrap() - last_failure,
        cooldown
    );
}

fn cut200(text: &str) -> String {
    sb_js::slice16(text, 0, Some(200)).into_owned()
}

// ─── The runs ────────────────────────────────────────────────────────────────

fn chained(
    name: &str,
    asked: &str,
    script: &[Step],
) -> sb_testkit::tests::helpers::golden_run_harness::GoldenRequest {
    let mut run = request(name, asked, script);
    run.chain = Some(CHAIN.map(str::to_owned).to_vec());
    run
}

fn seats(run: &GoldenOutcome) -> Vec<&str> {
    run.calls.iter().map(|c| c.seat.as_str()).collect()
}

#[test]
fn a_refused_key_benches_the_first_seat_for_the_session_and_the_work_finishes_on_the_second() {
    golden_test(
        "a_refused_key_benches_the_first_seat_for_the_session_and_the_work_finishes_on_the_second",
        || async {
            scripted_seat("deepseek");
            scripted_seat("kimi");
            let script = refused_script();
            let started_at = sb_rt::date_now();
            let run = run_golden(chained("key-refused", REFUSED_REQUEST, &script))
                .await
                .unwrap();

            expect_clean_run(&run, &script);
            // Which seat took each call, in order: the refused one once, then never again.
            assert_eq!(seats(&run), ["deepseek", "kimi", "kimi", "kimi", "kimi"]);
            // The chain handed kimi the very call deepseek refused, not a new one.
            assert_eq!(run.calls[1].messages, run.calls[0].messages);
            assert_eq!(run.calls[1].system_prompt, run.calls[0].system_prompt);
            // The chain's own account of it: one failed attempt, and every answer from kimi.
            assert_eq!(
                chain_attempts(&run),
                [
                    format!("failed on {DEEPSEEK}"),
                    format!("served by {KIMI}"),
                    format!("served by {KIMI}"),
                    format!("served by {KIMI}"),
                    format!("served by {KIMI}"),
                ]
            );
            // The plan was routed to deepseek and answered by kimi: it is billed to kimi.
            assert_eq!(turns_billed_to(&run), ["kimi", "kimi", "kimi"]);
            assert_eq!(
                meta_text(
                    logged_meta(
                        &run,
                        "Provider credential rejected; benched for this session"
                    ),
                    "provider"
                ),
                DEEPSEEK
            );
            assert_collapsed(&run);

            // The health record the next boot restores: deepseek benched for eight hours on
            // the 401 it earned, kimi never failed.
            assert_health(&run, &key_refused(), started_at, CREDENTIAL_BENCH_MS);

            // The work reached the project, and the task completed with kimi's answer.
            assert_eq!(result_flags(&run), flags(&[("call_lamp", false)]));
            assert_eq!(read(&run, "notes/lamp.txt"), "LAMP\n");
            assert_statuses(&run, &["completed"]);
            assert_eq!(result_of(&run).as_deref(), Some(LAMP_DONE));
            assert_eq!(error_of(&run), None);

            // What the user read: one sentence that the seat is set aside and who carries on,
            // then the answer. The same fact is in the task record.
            assert_read(&run, &[&bench_sentence(), LAMP_DONE]);
            assert_eq!(
                texts(&run)
                    .iter()
                    .filter(|t| **t == bench_sentence())
                    .count(),
                1,
                "the user is told once"
            );
            assert_eq!(
                progress_of(&run)
                    .iter()
                    .filter(|m| **m == bench_note())
                    .count(),
                1,
                "the task record holds the note once"
            );
            golden_support::compare("key-refused", &run);
        },
    );
}

#[test]
fn an_overloaded_first_seat_hands_its_review_to_the_second_is_cooled_down_for_minutes_and_the_second_writes_the_answer()
 {
    golden_test(
        "an_overloaded_first_seat_hands_its_review_to_the_second_is_cooled_down_for_minutes_and_the_second_writes_the_answer",
        || async {
            scripted_seat("deepseek");
            scripted_seat("kimi");
            let script = overload_script();
            let started_at = sb_rt::date_now();
            let run = run_golden(chained("overloaded", OVERLOAD_REQUEST, &script))
                .await
                .unwrap();

            expect_clean_run(&run, &script);
            assert_eq!(
                seats(&run),
                ["deepseek", "kimi", "kimi", "deepseek", "kimi", "kimi"]
            );
            // The chain handed kimi the very review deepseek failed.
            assert_eq!(run.calls[4].messages, run.calls[3].messages);
            assert_eq!(
                chain_attempts(&run),
                [
                    format!("served by {DEEPSEEK}"),
                    format!("served by {KIMI}"),
                    format!("served by {KIMI}"),
                    format!("failed on {DEEPSEEK}"),
                    format!("served by {KIMI}"),
                    format!("served by {KIMI}"),
                ]
            );
            assert_eq!(turns_billed_to(&run), ["deepseek", "kimi", "kimi"]);
            let failed = logged_meta(&run, "Provider failed (");
            assert_eq!(meta_text(failed, "failedProvider"), DEEPSEEK);
            assert_eq!(meta_text(failed, "nextProvider"), KIMI);
            assert_collapsed(&run);

            // Cooled down for the overload's five minutes, not benched for hours.
            assert_health(&run, &overloaded(), started_at, OVERLOAD_COOLDOWN_MS);

            assert_eq!(result_flags(&run), flags(&[("call_kite", false)]));
            assert_eq!(read(&run, "notes/kite.txt"), "KITE\n");
            assert_statuses(&run, &["completed"]);
            // The answer kimi wrote in deepseek's place is what the task recorded and the
            // user read.
            assert_eq!(result_of(&run).as_deref(), Some(KITE_ANSWER));
            assert_eq!(error_of(&run), None);
            // A cooldown of minutes heals on its own: nothing is said, nothing recorded.
            assert_read(&run, &[KITE_ANSWER]);
            assert_eq!(
                progress_of(&run)
                    .iter()
                    .filter(|m| m.starts_with("Provider "))
                    .collect::<Vec<_>>(),
                Vec::<&String>::new(),
                "no bench note"
            );
            golden_support::compare("overloaded", &run);
        },
    );
}
