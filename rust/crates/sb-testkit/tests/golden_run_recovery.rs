//! `tests/integration/golden-run-recovery.test.ts`: what the loop does when something goes
//! wrong, through the real bootstrap with only the edges of the process replaced.
#![allow(clippy::unwrap_used)]

mod golden_support;

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::ToolCall;
use sb_contracts::tasks::types::TERMINAL_STATUSES;
use sb_kernel::agent_core::engine::phase_write_access::phase_write_refusal;
use sb_orchestrate::supervisor::supervisor_brain::test_edges as supervisor_edges;
use sb_testkit::tests::helpers::golden_run_edges::{
    ProviderCall, Reply, Step, offers, requires, say, scripted_provider_registry,
};
use sb_testkit::tests::helpers::golden_run_harness::{
    GoldenRequest, Settled, golden_test, run_golden, settled_when_answered,
};
use sb_verify::agents::autonomy::verifier_pipeline::observed;

use golden_support::script::*;

// ─── Script pieces ───────────────────────────────────────────────────────────

/// A fresh worker run: its first turn carries only the task.
fn is_first_turn(call: &ProviderCall) -> Option<String> {
    problem(call.messages.len() != 1, || {
        format!("the run is not fresh: {} message(s)", call.messages.len())
    })
}

fn last_says(call: &ProviderCall, marker: &str) -> Option<String> {
    problem(!last_text(call).contains(marker), || {
        format!("the last message does not say \"{marker}\"")
    })
}

fn plan_step(step: &str, task: &'static str) -> Step {
    Step::new(
        step,
        move |call| {
            requires([
                is_worker_on(task, call),
                is_first_turn(call),
                // One tool list in every phase: a write called now is refused.
                problem(!offers(call, "file_write"), || {
                    "the planning turn does not offer file_write".to_owned()
                }),
            ])
        },
        say("Plan: write the file with file_write, then report."),
    )
}

type Extra = Box<dyn Fn(&ProviderCall) -> Option<String>>;

fn act_with(step: &str, task: &'static str, writes: Vec<ToolCall>, extra: Extra) -> Step {
    Step::new(
        step,
        move |call| {
            requires([
                is_worker_on(task, call),
                file_write_not_offered(call),
                extra(call),
            ])
        },
        calling("", writes),
    )
}

fn act_step(step: &str, task: &'static str, writes: Vec<ToolCall>) -> Step {
    act_with(step, task, writes, Box::new(|_| None))
}

fn act_after(step: &str, task: &'static str, writes: Vec<ToolCall>, id: &'static str) -> Step {
    act_with(
        step,
        task,
        writes,
        Box::new(move |call| carries_result(call, id)),
    )
}

fn decompose_step(step: &str, asked: &'static str, reply: &str, retry: bool) -> Step {
    Step::new(
        step,
        move |call| {
            let prompt = last_text(call);
            requires([
                problem(
                    !prompt.contains("Decompose this task into sub-goals"),
                    || "this is not the goal decomposer".to_owned(),
                ),
                problem(!prompt.contains(asked), || {
                    "the decomposer is not given the request".to_owned()
                }),
                problem(
                    retry && !prompt.starts_with("Previous attempt failed to produce valid JSON"),
                    || "the second attempt does not say why the first was refused".to_owned(),
                ),
            ])
        },
        say(reply),
    )
}

fn visibility_review_step(step: &str, asked: &'static str, draft: &'static str) -> Step {
    review_step(step, asked, draft, "the requested files are written")
}

/// The node verifier is shown the node's tool errors, at most four of them. A write the phase
/// gate refused ran nothing and is not one; a write the tool itself refused is.
fn verify_shows_tool_errors(node: &str, done: &str, shows: &'static str, hides: String) -> Step {
    let mut step = verify_step(node, done);
    let base = step.check.clone();
    step.check = Rc::new(move |call| {
        let prompt = last_text(call);
        let errors = prompt
            .split("Tool errors:\n")
            .nth(1)
            .unwrap_or("")
            .to_owned();
        requires([
            base(call),
            problem(!errors.contains(shows), || {
                format!("the verifier's tool errors do not show \"{shows}\"")
            }),
            problem(prompt.contains(&hides), || {
                format!("the verifier is shown \"{}…\"", cut(&hides))
            }),
        ])
    });
    step
}

// ─── Run 1: a short request ──────────────────────────────────────────────────

/// Under 60 characters: the classifier rates it simple.
const SHORT_REQUEST: &str = "Create notes/gamma.txt containing the word GAMMA.";
const GAMMA_DONE: &str = "Wrote notes/gamma.txt.";

fn short_script() -> Vec<Step> {
    vec![
        plan_step("gamma: plan", SHORT_REQUEST),
        act_step(
            "gamma: act",
            SHORT_REQUEST,
            vec![write_call("call_gamma", "notes/gamma.txt", "GAMMA\n")],
        ),
        report_step("gamma: report", SHORT_REQUEST, &["call_gamma"], GAMMA_DONE),
        visibility_review_step("gamma: review the draft", SHORT_REQUEST, GAMMA_DONE),
    ]
}

// ─── Run 2: the supervisor throws ────────────────────────────────────────────

/// 120+ characters: the classifier rates it complex.
const FALLBACK_REQUEST: &str = "Create two plain text files in the project: notes/delta.txt containing the word DELTA, and notes/omega.txt containing the word OMEGA. Nothing else.";
const FALLBACK_DONE: &str = "Wrote notes/delta.txt and notes/omega.txt.";
/// What the supervisor fails with.
const SUPERVISOR_FAULT: &str = "golden run: the supervisor failed before planning";
/// The one sentence the user is told.
const FALLBACK_NOTICE: &str =
    "Planning across several agents failed, so one agent is handling this request on its own.";

fn fallback_note() -> String {
    format!("Supervisor failed; one agent takes the request over. Error: {SUPERVISOR_FAULT}")
}

fn fallback_script() -> Vec<Step> {
    vec![
        plan_step("worker: plan", FALLBACK_REQUEST),
        // A request this long is decomposed by the worker itself, inside its loop.
        decompose_step(
            "worker: decompose its plan",
            FALLBACK_REQUEST,
            &two_nodes(
                "Create notes/delta.txt containing the word DELTA",
                "Create notes/omega.txt containing the word OMEGA",
            ),
            false,
        ),
        act_step(
            "worker: act",
            FALLBACK_REQUEST,
            vec![
                write_call("call_delta", "notes/delta.txt", "DELTA\n"),
                write_call("call_omega", "notes/omega.txt", "OMEGA\n"),
            ],
        ),
        report_step(
            "worker: report",
            FALLBACK_REQUEST,
            &["call_delta", "call_omega"],
            FALLBACK_DONE,
        ),
        visibility_review_step("worker: review the draft", FALLBACK_REQUEST, FALLBACK_DONE),
    ]
}

// ─── Run 3: everything fails once ────────────────────────────────────────────

const RECOVERY_REQUEST: &str = "Create two plain text files in the project: notes/alpha.txt containing the word ALPHA, and notes/beta.txt containing the word BETA. Nothing else.";
const NODE_ALPHA: &str = "Create notes/alpha.txt containing the word ALPHA";
const NODE_BETA: &str = "Create notes/beta.txt containing the word BETA";
const ALPHA_DONE: &str = "Wrote notes/alpha.txt.";
const BETA_DONE: &str = "Wrote notes/beta.txt.";
const RECOVERY_ANSWER: &str = "Wrote notes/alpha.txt.\n\nWrote notes/beta.txt.";
/// Outside the project: file_write refuses it.
const ESCAPING_PATH: &str = "../outside/alpha.txt";
const PLANNED_IDS: [&str; 4] = [
    "call_alpha_plan_1",
    "call_alpha_plan_2",
    "call_alpha_plan_3",
    "call_alpha_plan_4",
];
/// The provider drops two of beta's calls in a row.
const PROVIDER_DROP: &str = "503 Service Unavailable: the upstream is overloaded";

/// Writes alpha's planner names while planning: each is refused, and none runs.
fn alpha_planned_writes() -> Vec<ToolCall> {
    PLANNED_IDS
        .iter()
        .map(|id| write_call(id, "notes/alpha.txt", "ALPHA\n"))
        .collect()
}

/// What the phase gate answers a write called while planning.
fn planning_refusal() -> String {
    phase_write_refusal(AgentPhase::Planning)
}

/// What the session is told when a turn's every attempt dropped.
fn is_failure_notice(call: &ProviderCall) -> bool {
    let text = last_text(call);
    text.starts_with("[System: The AI provider (deepseek) failed to respond")
        && text.contains(PROVIDER_DROP)
}

fn failing(mut step: Step) -> Step {
    step.reply = Reply::Fail(sb_contracts::AppError::new(PROVIDER_DROP));
    step
}

fn recovery_script() -> Vec<Step> {
    let mut alpha_plan = plan_step("alpha: plan, naming four writes", NODE_ALPHA);
    // The planner names four writes in its planning turn. The phase gate refuses each one.
    alpha_plan.reply = calling(
        "Plan: write notes/alpha.txt with file_write, then report.",
        alpha_planned_writes(),
    );
    vec![
        decompose_step(
            "decompose: the planner answers in prose",
            RECOVERY_REQUEST,
            "I would split this in two: first write alpha, then write beta.",
            false,
        ),
        decompose_step(
            "decompose again, told why the first answer was refused",
            RECOVERY_REQUEST,
            &two_nodes(NODE_ALPHA, NODE_BETA),
            true,
        ),
        alpha_plan,
        act_with(
            "alpha: act, on a path outside the project",
            NODE_ALPHA,
            vec![write_call("call_alpha_escape", ESCAPING_PATH, "ALPHA\n")],
            // The first missing result only.
            Box::new(|call| PLANNED_IDS.iter().find_map(|id| carries_result(call, id))),
        ),
        act_after(
            "alpha: act again, after reading the refusal",
            NODE_ALPHA,
            vec![write_call("call_alpha_fixed", "notes/alpha.txt", "ALPHA\n")],
            "call_alpha_escape",
        ),
        // The refusal leaves no failing path open: alpha is done on its first attempt.
        report_step(
            "alpha: report",
            NODE_ALPHA,
            &["call_alpha_fixed"],
            ALPHA_DONE,
        ),
        plan_step("beta: plan", NODE_BETA),
        // Two layers retry a dropped call.
        failing(act_step(
            "beta: act, and the provider drops the call",
            NODE_BETA,
            Vec::new(),
        )),
        failing(act_with(
            "beta: the same turn asked again without streaming, dropped again",
            NODE_BETA,
            Vec::new(),
            Box::new(|call| {
                problem(is_failure_notice(call), || {
                    "the first drop already reached the session".to_owned()
                })
            }),
        )),
        act_with(
            "beta: act, the next turn, told the provider failed",
            NODE_BETA,
            vec![write_call("call_beta", "notes/beta.txt", "BETA\n")],
            Box::new(|call| {
                problem(!is_failure_notice(call), || {
                    "the session carries no notice of the drop".to_owned()
                })
            }),
        ),
        report_step("beta: report", NODE_BETA, &["call_beta"], BETA_DONE),
        // Cheapest node first (ResultAggregator): beta answered in three calls, alpha in four.
        verify_step("beta", BETA_DONE),
        verify_shows_tool_errors(
            "alpha",
            ALPHA_DONE,
            "- Error: Path resolves outside the project directory",
            planning_refusal(),
        ),
    ]
}

// ─── Run 4: a write fails at run time ────────────────────────────────────────

const RUNTIME_REQUEST: &str = "Create two plain text files in the project: notes/kappa.txt containing the word KAPPA, and notes/sigma.txt containing the word SIGMA. Nothing else.";
const NODE_KAPPA: &str = "Create notes/kappa.txt containing the word KAPPA";
const NODE_SIGMA: &str = "Create notes/sigma.txt containing the word SIGMA";
const KAPPA_DONE: &str = "Wrote notes/kappa.txt.";
const SIGMA_DONE: &str = "Wrote notes/sigma.txt.";
/// Inside the project, under a FILE: the filesystem fails the write.
const UNDER_A_FILE: &str = "README.md/kappa.txt";

fn escape_regexp(text: &str) -> String {
    sb_js::Regex::new("[.*+?^${}()|[\\]\\\\]", "g")
        .unwrap()
        .replace(text, "\\$&")
        .unwrap()
}

/// What the system writes under an answer whose write under README.md failed, was answered by a
/// write of the same file name under notes/, and that nothing here could check.
fn not_verified_under(answer: &str, name: &str, tail: &str) -> String {
    let (answer, name, tail) = (
        escape_regexp(answer),
        escape_regexp(name),
        escape_regexp(tail),
    );
    format!(
        "^{answer}\\n\\nNot verified: file_write README\\.md/{name} failed \
         \\(Error: could not write file \\(E[A-Z]+\\)\\): README\\.md is a file, so that path cannot exist\\. \
         Then file_write wrote notes/{name}, the same file name in another directory\\. Nothing here could check \
         the result: none of the \\d+ available tools runs a build or a test, and neither the run's workspace nor the project it was \
         copied from holds anything a check could run on: in the workspace, its 2 files, in 2 directories, are all \\.md or \\.txt \
         files \\(the whole tree was read, up to 20000 entries and 12 levels deep; not read: \\.strada-lease-owner\\.json, which is the \
         workspace lease's own record\\); in the project, its one file, in one directory, is a \\.md file \\(the whole tree was read, \
         up to 20000 entries and 12 levels deep; not read: \\.strada, which is Strada\\.Brain's own store\\)\\.\
         {tail}$"
    )
}

/// The first steps kappa's runs share: decompose, plan, the failed write, the fixed write.
fn kappa_opening(decompose: &str) -> Vec<Step> {
    vec![
        decompose_step(
            decompose,
            RUNTIME_REQUEST,
            &two_nodes(NODE_KAPPA, NODE_SIGMA),
            false,
        ),
        plan_step("kappa: plan", NODE_KAPPA),
        act_step(
            "kappa: act, on a path under a file",
            NODE_KAPPA,
            vec![write_call("call_kappa_fails", UNDER_A_FILE, "KAPPA\n")],
        ),
        act_after(
            "kappa: act again, after reading the failure",
            NODE_KAPPA,
            vec![write_call("call_kappa_fixed", "notes/kappa.txt", "KAPPA\n")],
            "call_kappa_fails",
        ),
        report_step(
            "kappa: report",
            NODE_KAPPA,
            &["call_kappa_fixed"],
            KAPPA_DONE,
        ),
    ]
}

fn sigma_steps() -> Vec<Step> {
    vec![
        plan_step("sigma: plan", NODE_SIGMA),
        act_step(
            "sigma: act",
            NODE_SIGMA,
            vec![write_call("call_sigma", "notes/sigma.txt", "SIGMA\n")],
        ),
        report_step("sigma: report", NODE_SIGMA, &["call_sigma"], SIGMA_DONE),
    ]
}

fn runtime_script() -> Vec<Step> {
    let mut script = kappa_opening("decompose");
    script.extend(sigma_steps());
    // Cheapest node first (ResultAggregator): sigma answered in three calls, kappa in four.
    script.push(verify_step("sigma", SIGMA_DONE));
    // The node verifier reads kappa's answer with the notice under it.
    script.push(verify_step(
        "kappa",
        &format!(
            "{KAPPA_DONE}\n\nNot verified: file_write README.md/kappa.txt failed (Error: could not write file (E"
        ),
    ));
    script
}

// ─── Run 7: a short request, a failed write, and a worker that claims a check

const THETA_REQUEST: &str = "Create notes/theta.txt containing the word THETA.";
const THETA_CLAIM: &str = "Wrote notes/theta.txt and verified it works.";
const CLAIM_ASK: &str =
    "[NO VERIFICATION TOOL] Your report says a check passed, but no check ran in this run.";
const CLAIMED_CHECK: &str = " The report above mentions a check, but no check ran in this run.";

fn claim_script() -> Vec<Step> {
    vec![
        plan_step("theta: plan", THETA_REQUEST),
        act_step(
            "theta: act, on a path under a file",
            THETA_REQUEST,
            vec![write_call(
                "call_theta_fails",
                "README.md/theta.txt",
                "THETA\n",
            )],
        ),
        act_after(
            "theta: act again, after reading the failure",
            THETA_REQUEST,
            vec![write_call("call_theta_fixed", "notes/theta.txt", "THETA\n")],
            "call_theta_fails",
        ),
        report_step(
            "theta: report, claiming a check",
            THETA_REQUEST,
            &["call_theta_fixed"],
            THETA_CLAIM,
        ),
        // The claim contradicts the record: asked once, and only once.
        Step::new(
            "theta: asked once for an honest report, claims the check again",
            |call| {
                requires([
                    is_worker_on(THETA_REQUEST, call),
                    last_says(call, CLAIM_ASK),
                ])
            },
            say(THETA_CLAIM),
        ),
        visibility_review_step("theta: review the draft", THETA_REQUEST, THETA_CLAIM),
    ]
}

// ─── Run 5: the same failure, and the registry holds a check tool ───────────

const CANNOT_VERIFY: &str =
    "notes/kappa.txt is written. Not verified: this project has no build and no tests to run.";

fn blocked() -> String {
    format!(
        "Steps finished: 0 of 2.\n\nCould not finish \"{NODE_KAPPA}\" (it kept trying without making progress)\nDid not start \"{NODE_SIGMA}\" (a step it depends on did not finish)\n\nRetrying automatically now (automatic retry 1); finished steps are kept."
    )
}

fn gate_step(n: u8, marker: &'static str) -> Step {
    Step::new(
        &format!("kappa: gate {n}, \"{marker}\""),
        move |call| requires([is_worker_on(NODE_KAPPA, call), last_says(call, marker)]),
        say(CANNOT_VERIFY),
    )
}

const UNVERIFIED: &str = "[VERIFIER PIPELINE] Internal verification is not clean yet.\n\nFailed verifier checks:\n- targeted-repro:";
const STALLING: &str = "[STALE ANALYSIS DETECTED]";

fn checked_script() -> Vec<Step> {
    let mut script = kappa_opening("decompose");
    for (n, marker) in [
        (1, UNVERIFIED),
        (2, UNVERIFIED),
        (3, STALLING),
        (4, STALLING),
        (5, UNVERIFIED),
        (6, UNVERIFIED),
    ] {
        script.push(gate_step(n, marker));
    }
    // Loop detection blocks kappa, sigma is skipped, and the task is blocked. The executor
    // resumes the blocked goal at once: kappa runs again, fresh.
    script.push(plan_step("kappa, resumed: plan", NODE_KAPPA));
    script.push(act_step(
        "kappa, resumed: act",
        NODE_KAPPA,
        vec![write_call("call_kappa", "notes/kappa.txt", "KAPPA\n")],
    ));
    script.push(report_step(
        "kappa, resumed: report",
        NODE_KAPPA,
        &["call_kappa"],
        KAPPA_DONE,
    ));
    script.extend(sigma_steps());
    script.push(verify_step("kappa", KAPPA_DONE));
    script.push(verify_step("sigma", SIGMA_DONE));
    script
}

const CHECKED_ANSWER: &str = "Wrote notes/kappa.txt.\n\nWrote notes/sigma.txt.";

const RESUME_GRACE_MS: f64 = 5_000.0;

/// The resumed task settles as usual. A blocked task the executor has not resumed within the
/// grace is not going to be.
fn settled_after_resume() -> Settled {
    let terminal_since: Cell<Option<f64>> = Cell::new(None);
    Rc::new(move |tasks, delivered| {
        if tasks.len() > 1 {
            return settled_when_answered(tasks, delivered);
        }
        let Some(only) = tasks.first() else {
            return false;
        };
        if !TERMINAL_STATUSES.contains(&only.status) {
            return false;
        }
        let since = terminal_since.get().unwrap_or_else(sb_rt::date_now);
        terminal_since.set(Some(since));
        sb_rt::date_now() - since > RESUME_GRACE_MS
    })
}

// ─── The runs ────────────────────────────────────────────────────────────────

const HEARTBEAT_AFTER_MS: f64 = 300.0;
const SLOW_WORKER_MS: f64 = 1_800.0;
const SLOW_PROVIDER_CALL_MS: f64 = 1_300.0;

fn slow_short_script() -> Vec<Step> {
    let mut script = short_script();
    script[1].delay_ms = Some(SLOW_WORKER_MS);
    script
}

/// A run of the scripted provider.
async fn run(
    request: GoldenRequest,
) -> sb_testkit::tests::helpers::golden_run_harness::GoldenOutcome {
    scripted_provider_registry();
    run_golden(request).await.unwrap()
}

#[test]
fn a_short_request_goes_straight_to_one_worker_no_supervisor_no_decomposition_no_node_verifier() {
    golden_test(
        "a_short_request_goes_straight_to_one_worker_no_supervisor_no_decomposition_no_node_verifier",
        || async {
            let script = short_script();
            let run = run(request("short", SHORT_REQUEST, &script)).await;

            no_stray_entries(&run);
            had_leases(&run);
            leases_released(&run);
            no_violations(&run, &script);
            assert_eq!(read(&run, "notes/gamma.txt"), "GAMMA\n");
            assert!(
                std::path::Path::new(&run.project)
                    .join("README.md")
                    .exists()
            );
            assert_eq!(result_flags(&run), flags(&[("call_gamma", false)]));
            assert_statuses(&run, &["completed"]);
            assert_eq!(result_of(&run).as_deref(), Some(GAMMA_DONE));
            assert_read(&run, &[GAMMA_DONE]);
            assert_eq!(
                progress_of(&run)
                    .iter()
                    .filter(|m| m.starts_with("Supervisor failed"))
                    .count(),
                0,
                "no supervisor failed"
            );
            golden_support::compare("short", &run);
        },
    );
}

#[test]
fn a_slow_worker_does_not_change_what_the_chat_reads_the_progress_heartbeat_is_off_unless_a_run_asks_for_it()
 {
    golden_test(
        "a_slow_worker_does_not_change_what_the_chat_reads_the_progress_heartbeat_is_off_unless_a_run_asks_for_it",
        || async {
            let run = run(request(
                "slow-heartbeat-off",
                SHORT_REQUEST,
                &slow_short_script(),
            ))
            .await;

            assert_eq!(run.violations, Vec::<sb_js::JsString>::new());
            assert_statuses(&run, &["completed"]);
            assert_read(&run, &[GAMMA_DONE]);
            golden_support::compare("slow-heartbeat-off", &run);
        },
    );
}

#[test]
fn the_progress_heartbeat_still_reaches_the_chat_when_a_run_turns_it_on_and_the_worker_is_slow() {
    golden_test(
        "the_progress_heartbeat_still_reaches_the_chat_when_a_run_turns_it_on_and_the_worker_is_slow",
        || async {
            let mut asked = request("slow-heartbeat-on", SHORT_REQUEST, &slow_short_script());
            asked.heartbeat_after_ms = Some(HEARTBEAT_AFTER_MS);
            let run = run(asked).await;

            assert_eq!(run.violations, Vec::<sb_js::JsString>::new());
            assert_statuses(&run, &["completed"]);
            let read = texts(&run);
            assert!(is_system_status(&read[0]), "{read:?}");
            assert_eq!(
                read.last().map(String::as_str),
                Some(GAMMA_DONE),
                "the answer is the last thing the chat reads"
            );
            let heartbeats = &read[1..read.len() - 1];
            assert!(!heartbeats.is_empty(), "the chat read only: {read:?}");
            for message in heartbeats {
                assert!(
                    matches("^Stage: .+\\. Last action: .+\\. Next: .+\\.$", message),
                    "{message}"
                );
            }
            golden_support::compare("slow-heartbeat-on", &run);
        },
    );
}

#[test]
fn a_supervisor_that_throws_hands_the_request_to_one_worker() {
    golden_test(
        "a_supervisor_that_throws_hands_the_request_to_one_worker",
        || async {
            supervisor_edges::fail_once(sb_contracts::AppError::new(SUPERVISOR_FAULT));
            let script = fallback_script();
            let run = run(request("supervisor-throws", FALLBACK_REQUEST, &script)).await;

            assert_eq!(
                supervisor_edges::calls(),
                1,
                "the supervisor was never asked"
            );
            no_stray_entries(&run);
            had_leases(&run);
            leases_released(&run);
            no_violations(&run, &script);
            assert_eq!(read(&run, "notes/delta.txt"), "DELTA\n");
            assert_eq!(read(&run, "notes/omega.txt"), "OMEGA\n");

            // The task record: completed with the worker's answer, and a note of the failure
            // that names the supervisor's error.
            assert_statuses(&run, &["completed"]);
            assert_eq!(result_of(&run).as_deref(), Some(FALLBACK_DONE));
            assert_eq!(error_of(&run), None);
            assert!(progress_of(&run).contains(&fallback_note()));

            // What the user read, in order.
            let read = texts(&run);
            assert_eq!(read.len(), 4, "{read:?}");
            assert!(is_system_status(&read[0]), "{read:?}");
            assert_eq!(read[1], FALLBACK_NOTICE);
            assert!(
                matches(
                    "^\\*\\*Execution Plan\\*\\*\\n\\nI broke this work into 2 steps\\.\\n",
                    &read[2]
                ),
                "{}",
                read[2]
            );
            assert_eq!(read[3], FALLBACK_DONE);
            assert_eq!(
                read.iter().filter(|t| *t == FALLBACK_NOTICE).count(),
                1,
                "the user is told once"
            );
            golden_support::compare("supervisor-throws", &run);
        },
    );
}

#[test]
fn a_node_recovers_from_a_refused_tool_dropped_provider_calls_and_a_planner_that_answered_in_prose()
{
    golden_test(
        "a_node_recovers_from_a_refused_tool_dropped_provider_calls_and_a_planner_that_answered_in_prose",
        || async {
            let script = recovery_script();
            let run = run(request("recovery", RECOVERY_REQUEST, &script)).await;

            no_stray_entries(&run);
            had_leases(&run);
            leases_released(&run);
            no_violations(&run, &script);

            // The planning turn's four writes refused by the phase gate, then the tool's own
            // refusal of the escaping path, then every write.
            let mut expected: Vec<(&str, bool)> =
                PLANNED_IDS.iter().map(|id| (*id, true)).collect();
            expected.extend([
                ("call_alpha_escape", true),
                ("call_alpha_fixed", false),
                ("call_beta", false),
            ]);
            assert_eq!(result_flags(&run), flags(&expected));
            let content = |id: &str| {
                run.tool_results
                    .iter()
                    .find(|r| r.tool_call_id.as_str().unwrap().to_string_lossy() == id)
                    .map(|r| r.content.to_string_lossy())
            };
            for id in PLANNED_IDS {
                assert_eq!(content(id), Some(planning_refusal()));
            }
            assert!(matches(
                "^Error: Path resolves outside the project directory",
                &content("call_alpha_escape").unwrap()
            ));
            assert!(
                !std::path::Path::new(&run.project)
                    .join("../outside")
                    .exists()
            );
            // The worker writes in a lease, so an escape that got through would land beside it.
            assert!(
                !std::path::Path::new(&run.lease_root)
                    .join("outside")
                    .exists()
            );

            // The work reached the project.
            assert_eq!(read(&run, "notes/alpha.txt"), "ALPHA\n");
            assert_eq!(read(&run, "notes/beta.txt"), "BETA\n");

            assert_statuses(&run, &["completed"]);
            assert_eq!(result_of(&run).as_deref(), Some(RECOVERY_ANSWER));
            assert_read(&run, &[RECOVERY_ANSWER]);
            assert!(!texts(&run).iter().any(|t| t == FALLBACK_NOTICE));
            assert_eq!(
                progress_of(&run)
                    .iter()
                    .filter(|m| m.starts_with("Supervisor failed"))
                    .count(),
                0,
                "no supervisor failed"
            );
            golden_support::compare("recovery", &run);
        },
    );
}

#[test]
fn the_same_recovery_run_reads_the_same_when_every_provider_call_takes_1_3_s() {
    golden_test(
        "the_same_recovery_run_reads_the_same_when_every_provider_call_takes_1_3_s",
        || async {
            let script = recovery_script();
            let slow: Vec<Step> = script
                .iter()
                .cloned()
                .map(|mut step| {
                    step.delay_ms = Some(step.delay_ms.unwrap_or(0.0) + SLOW_PROVIDER_CALL_MS);
                    step
                })
                .collect();
            let run = run(request("recovery-slow-provider", RECOVERY_REQUEST, &slow)).await;

            no_violations(&run, &script);
            assert_statuses(&run, &["completed"]);
            assert_read(&run, &[RECOVERY_ANSWER]);
            golden_support::compare("recovery-slow-provider", &run);
        },
    );
}

#[test]
fn a_node_whose_write_failed_at_run_time_in_a_run_with_no_check_tool_finishes_at_once_and_the_system_says_it_is_not_verified()
 {
    golden_test(
        "a_node_whose_write_failed_at_run_time_in_a_run_with_no_check_tool_finishes_at_once_and_the_system_says_it_is_not_verified",
        || async {
            let script = runtime_script();
            let run = run(request(
                "runtime-failure-unverifiable",
                RUNTIME_REQUEST,
                &script,
            ))
            .await;

            no_stray_entries(&run);
            no_violations(&run, &script);

            // What each tool reported back: the failed write, then the two writes.
            assert_eq!(
                result_flags(&run),
                flags(&[
                    ("call_kappa_fails", true),
                    ("call_kappa_fixed", false),
                    ("call_sigma", false),
                ])
            );
            // The guard let the path through: the write ran, and the filesystem failed it.
            assert!(matches(
                "^Error: could not write file \\(E[A-Z]+\\)\\n",
                &run.tool_results[0].content.to_string_lossy()
            ));

            // The work reached the project.
            assert_eq!(read(&run, "notes/kappa.txt"), "KAPPA\n");
            assert_eq!(read(&run, "notes/sigma.txt"), "SIGMA\n");

            // One task, completed on its first attempt.
            assert_statuses(&run, &["completed"]);
            let answer = not_verified_under(KAPPA_DONE, "kappa.txt", &format!("\n\n{SIGMA_DONE}"));
            assert!(
                matches(&answer, &result_of(&run).unwrap()),
                "{:?}",
                result_of(&run)
            );

            // What the user read says the failed step is not verified, and why.
            let read = texts(&run);
            assert_eq!(read.len(), 2, "{read:?}");
            assert!(is_system_status(&read[0]), "{read:?}");
            assert!(matches(&answer, &read[1]), "{}", read[1]);
            assert!(!read.iter().any(|t| t == FALLBACK_NOTICE));
            assert_eq!(
                progress_of(&run)
                    .iter()
                    .filter(|m| m.starts_with("Supervisor failed"))
                    .count(),
                0,
                "no supervisor failed"
            );
            golden_support::compare("runtime-failure-unverifiable", &run);
        },
    );
}

#[test]
fn a_worker_that_claims_a_check_nothing_ran_is_asked_once_and_the_chat_reads_the_system_s_notice_under_its_answer()
 {
    golden_test(
        "a_worker_that_claims_a_check_nothing_ran_is_asked_once_and_the_chat_reads_the_system_s_notice_under_its_answer",
        || async {
            let script = claim_script();
            let run = run(request("claimed-check", THETA_REQUEST, &script)).await;

            no_stray_entries(&run);
            no_violations(&run, &script);
            assert_eq!(
                result_flags(&run),
                flags(&[("call_theta_fails", true), ("call_theta_fixed", false)])
            );
            assert_eq!(read(&run, "notes/theta.txt"), "THETA\n");

            // The chat reads the worker's words and, under them, that nothing was verified and
            // that the claimed check never ran.
            let answer = not_verified_under(THETA_CLAIM, "theta.txt", CLAIMED_CHECK);
            assert_statuses(&run, &["completed"]);
            assert!(
                matches(&answer, &result_of(&run).unwrap()),
                "{:?}",
                result_of(&run)
            );
            let read = texts(&run);
            assert_eq!(read.len(), 2, "{read:?}");
            assert!(is_system_status(&read[0]), "{read:?}");
            assert!(matches(&answer, &read[1]), "{}", read[1]);
            golden_support::compare("claimed-check", &run);
        },
    );
}

// ─── Run 8: a node makes a program through shell_exec in its lease ──────────

const PROGRAM_REQUEST: &str = "Create two files in the project: app.js, a script that prints the word LANTERN when node runs it, and notes/lamp.txt containing the word LAMP. Nothing else.";
const NODE_PROGRAM: &str = "Create app.js, a script that prints the word LANTERN when node runs it";
const NODE_LAMP: &str = "Create notes/lamp.txt containing the word LAMP";
const PROGRAM_UNVERIFIED: &str = "app.js prints LANTERN when node runs it, but I could not verify it: this project has no build and no tests.";
const PROGRAM_DONE: &str = "Created app.js; node prints LANTERN when it runs it.";
const LAMP_DONE: &str = "Wrote notes/lamp.txt.";
const RUN_PROGRAM: &str = "node app.js";
const MAKE_PROGRAM: &str = "echo 'console.log(lantern.glow)' > app.js";
const FIX_PROGRAM: &str = "echo 'console.log(\"LANTERN\")' > app.js";

fn program_answer() -> String {
    format!("{PROGRAM_UNVERIFIED}\n\n{LAMP_DONE}")
}

fn shell_call(id: &str, command: &str) -> ToolCall {
    tool_call(id, "shell_exec", input(&[("command", command)]))
}

/// A shell command in a delegated run is reviewed first, by one provider call: approved here.
fn shell_review_step(step: &str, command: &'static str) -> Step {
    Step::new(
        step,
        move |call| {
            let quoted = sb_js::json::stringify(&sb_js::json::Value::from(command)).unwrap();
            let escaped = quoted
                .strip_prefix('"')
                .and_then(|q| q.strip_suffix('"'))
                .unwrap();
            requires([
                problem(!first_text(call).starts_with("Mode: delegated"), || {
                    "this is not the shell review".to_owned()
                }),
                problem(
                    !golden_support::dump::messages_json(&call.messages).contains(escaped),
                    || format!("the review is not shown \"{command}\""),
                ),
            ])
        },
        say("{\"decision\":\"approve\",\"taskAligned\":true,\"bounded\":true}"),
    )
}

fn program_script() -> Vec<Step> {
    vec![
        decompose_step(
            "decompose",
            PROGRAM_REQUEST,
            &two_nodes(NODE_PROGRAM, NODE_LAMP),
            false,
        ),
        plan_step("program: plan", NODE_PROGRAM),
        act_with(
            "program: act, make it through the shell and run it",
            NODE_PROGRAM,
            vec![
                shell_call("call_make", MAKE_PROGRAM),
                shell_call("call_run_crashes", RUN_PROGRAM),
            ],
            Box::new(|call| {
                problem(!offers(call, "shell_exec"), || {
                    "shell_exec is not offered".to_owned()
                })
            }),
        ),
        shell_review_step("program: the shell review of the write", MAKE_PROGRAM),
        shell_review_step("program: the shell review of the run", RUN_PROGRAM),
        act_after(
            "program: act again, after reading the crash",
            NODE_PROGRAM,
            vec![
                shell_call("call_fix", FIX_PROGRAM),
                shell_call("call_run_again", RUN_PROGRAM),
            ],
            "call_run_crashes",
        ),
        shell_review_step("program: the shell review of the fix", FIX_PROGRAM),
        shell_review_step("program: the shell review of the second run", RUN_PROGRAM),
        report_step(
            "program: report",
            NODE_PROGRAM,
            &["call_run_again"],
            PROGRAM_DONE,
        ),
        // The node's lease holds app.js, which a check could run on: the failure waits for a
        // verification.
        Step::new(
            "program: the gate asks for a verification",
            |call| {
                requires([
                    is_worker_on(NODE_PROGRAM, call),
                    last_says(call, UNVERIFIED),
                ])
            },
            say(PROGRAM_UNVERIFIED),
        ),
        plan_step("lamp: plan", NODE_LAMP),
        act_step(
            "lamp: act",
            NODE_LAMP,
            vec![write_call("call_lamp", "notes/lamp.txt", "LAMP\n")],
        ),
        report_step("lamp: report", NODE_LAMP, &["call_lamp"], LAMP_DONE),
        // Cheapest node first (ResultAggregator): lamp answered in three calls.
        verify_step("lamp", LAMP_DONE),
        verify_step("program", PROGRAM_UNVERIFIED),
    ]
}

// Not on Windows: these commands are POSIX shell.
#[cfg(unix)]
#[test]
fn a_program_a_node_made_through_shell_exec_in_its_lease_crashed_and_ran_again_the_lease_holds_code_so_the_gate_asks_for_a_verification()
 {
    golden_test(
        "a_program_a_node_made_through_shell_exec_in_its_lease_crashed_and_ran_again_the_lease_holds_code_so_the_gate_asks_for_a_verification",
        || async {
            observed::start();
            let script = program_script();
            let run = run(request("shell-program-in-lease", PROGRAM_REQUEST, &script)).await;
            let plans = observed::take();

            no_stray_entries(&run);
            had_leases(&run);
            no_violations(&run, &script);

            // The program crashed at run time, and the same command ran it once it was fixed.
            assert_eq!(
                result_flags(&run),
                flags(&[
                    ("call_make", false),
                    ("call_run_crashes", true),
                    ("call_fix", false),
                    ("call_run_again", false),
                    ("call_lamp", false),
                ])
            );
            assert!(matches(
                "^\\$ node app\\.js\\nExit code: 1 [^]*ReferenceError: lantern is not defined",
                &run.tool_results[1].content.to_string_lossy()
            ));
            assert!(matches(
                "^\\$ node app\\.js\\nExit code: 0 [^]*LANTERN",
                &run.tool_results[3].content.to_string_lossy()
            ));
            assert_eq!(read(&run, "app.js"), "console.log(\"LANTERN\")\n");
            assert_eq!(read(&run, "notes/lamp.txt"), "LAMP\n");

            // The verdict on the program's first report read the node's lease and found app.js
            // there.
            let verdict = plans
                .iter()
                .find(|plan| plan.evidence.unverifiable_decision.is_some())
                .expect("no verdict decided the exit");
            assert_eq!(verdict.initial_decision.as_str(), "continue");
            let tooling = verdict
                .evidence
                .verification_tooling
                .as_ref()
                .and_then(Option::as_ref)
                .unwrap();
            assert_eq!(tooling.tree_read_text(), "the run's workspace lease");
            assert_eq!(tooling.pathless_writers, ["shell_exec"]);
            let project_checks = tooling.project_checks.as_ref().unwrap();
            assert_eq!(project_checks.other_files, ["app.js"]);
            assert_eq!(project_checks.other_writes, Vec::<String>::new());
            assert_eq!(project_checks.found, Vec::<String>::new());
            // The project root holds README.md alone.
            let root_scan = tooling.copied_from.as_ref().unwrap();
            let root_checks = root_scan.checks.as_ref().unwrap();
            assert_eq!(root_checks.other_files, Vec::<String>::new());
            assert_eq!(root_checks.found, Vec::<String>::new());
            assert_eq!(root_checks.kinds_seen, [".md"]);
            // The orchestrator passes the project root in its real spelling.
            assert_eq!(
                sb_log::node_fs::canonicalize(&root_checks.root).unwrap(),
                sb_log::node_fs::canonicalize(&run.project).unwrap()
            );
            let tree_read = &project_checks.root;
            assert!(
                sb_rt::common::path_containment::is_strictly_inside(
                    &run.lease_root,
                    tree_read,
                    &sb_rt::common::path_containment::Posix
                ),
                "{tree_read} is not a lease under {}",
                run.lease_root
            );
            let decision = verdict.evidence.unverifiable_decision.as_ref().unwrap();
            let kept: Vec<(&str, &str, &str)> = decision
                .inputs
                .iter()
                .filter(|row| !["allows", "no effect"].contains(&row.effect.as_str()))
                .map(|row| (row.input, row.value.as_str(), row.effect.as_str()))
                .collect();
            assert_eq!(
                kept,
                [(
                    "the project declares a check shell_exec could run",
                    "holds files of a kind that may carry a check: app.js",
                    "keeps the gate"
                )]
            );
            assert_eq!(
                decision
                    .inputs
                    .iter()
                    .find(|row| row.input == "a check already ran in this run")
                    .map(|row| row.value.as_str()),
                Some("no")
            );
            // No verdict of the run let it end on "Not verified": the worker was asked.
            let notices: Vec<String> = plans
                .iter()
                .filter_map(|plan| plan.evidence.unverifiable_decision.as_ref())
                .filter_map(|d| d.notice.as_ref())
                .map(sb_js::JsString::to_string_lossy)
                .filter(|n| !n.is_empty())
                .collect();
            assert_eq!(notices, Vec::<String>::new());

            // The worker's honest report is the answer, with no system notice under it.
            assert_statuses(&run, &["completed"]);
            assert_eq!(result_of(&run), Some(program_answer()));
            assert_read(&run, &[&program_answer()]);
            golden_support::compare("shell-program-in-lease", &run);
        },
    );
}

#[test]
fn the_same_failure_in_a_run_with_a_check_tool_waits_for_a_verification_blocked_then_resumed_on_its_own()
 {
    golden_test(
        "the_same_failure_in_a_run_with_a_check_tool_waits_for_a_verification_blocked_then_resumed_on_its_own",
        || async {
            golden_support::check_tool::register();
            let script = checked_script();
            let mut asked = request("runtime-failure", RUNTIME_REQUEST, &script);
            asked.settled = settled_after_resume();
            let run = run(asked).await;

            no_stray_entries(&run);
            no_violations(&run, &script);

            // What each tool reported back: the failed write first, then every write.
            assert_eq!(
                result_flags(&run),
                flags(&[
                    ("call_kappa_fails", true),
                    ("call_kappa_fixed", false),
                    ("call_kappa", false),
                    ("call_sigma", false),
                ])
            );
            // The guard let the path through: the write ran, and the filesystem failed it.
            assert!(matches(
                "^Error: could not write file \\(E[A-Z]+\\)\\n",
                &run.tool_results[0].content.to_string_lossy()
            ));

            // The work reached the project.
            assert_eq!(read(&run, "notes/kappa.txt"), "KAPPA\n");
            assert_eq!(read(&run, "notes/sigma.txt"), "SIGMA\n");

            // The first run blocked, and the resume is a new task in its lineage that
            // completed with the answer.
            assert_statuses(&run, &["blocked", "completed"]);
            let (first, resumed) = (&run.tasks[0], &run.tasks[1]);
            let blocked_result = first.result.as_ref().map(sb_js::JsString::to_string_lossy);
            assert_eq!(blocked_result, Some(blocked()));
            assert!(
                !matches("goal_", &blocked_result.unwrap()),
                "an internal goal id reached the user"
            );
            assert_eq!(resumed.parent_id.as_ref(), Some(&first.id));
            assert_eq!(
                resumed
                    .result
                    .as_ref()
                    .map(sb_js::JsString::to_string_lossy),
                Some(CHECKED_ANSWER.to_owned())
            );

            // What the user read, in order.
            assert_read(&run, &[&blocked(), CHECKED_ANSWER]);
            assert!(!texts(&run).iter().any(|t| t == FALLBACK_NOTICE));
            assert_eq!(
                progress_of(&run)
                    .iter()
                    .filter(|m| m.starts_with("Supervisor failed"))
                    .count(),
                0,
                "no supervisor failed"
            );
            golden_support::compare("runtime-failure", &run);
        },
    );
}
