//! `tests/integration/golden-run.test.ts`: one small task through the real loop, end to end.
#![allow(clippy::unwrap_used)]

mod golden_support;

use sb_session::agents::turn_context::TURN_CONTEXT_HEADER;
use sb_testkit::tests::helpers::golden_run_edges::{
    ProviderCall, Step, offers, requires, say, scripted_provider_registry, tool_result_ids,
};
use sb_testkit::tests::helpers::golden_run_harness::{golden_test, run_golden};

use golden_support::script::*;

/// 120+ characters: the classifier rates it complex, so the supervisor admits it.
const REQUEST: &str = "Create two plain text files in the project: notes/alpha.txt containing the word ALPHA, and notes/beta.txt containing the word BETA. Nothing else.";
const NODE_ALPHA: &str = "Create notes/alpha.txt containing the word ALPHA";
const NODE_BETA: &str = "Create notes/beta.txt containing the word BETA";
const ALPHA_DONE: &str = "Wrote notes/alpha.txt.";
const BETA_DONE: &str = "Wrote notes/beta.txt.";
/// What the user is told: the supervisor joins the nodes' reports.
const ANSWER: &str = "Wrote notes/alpha.txt.\n\nWrote notes/beta.txt.";

/// One supervisor node run by a worker: a plan turn, an action turn, a report turn.
fn worker_steps(
    node: &'static str,
    task: &'static str,
    done: &str,
    carries: Option<&'static str>,
) -> Vec<Step> {
    let is_this_node = move |call: &ProviderCall| -> Option<String> {
        let prompt = first_text(call);
        if !prompt.starts_with(task) {
            return Some(format!("the worker's task is not \"{task}\""));
        }
        if let Some(carries) = carries
            && !(prompt.contains("## Completed dependencies") && prompt.contains(carries))
        {
            return Some(format!(
                "the prompt does not carry the dependency's result \"{carries}\""
            ));
        }
        None
    };
    let call_id: &'static str = Box::leak(format!("call_{node}").into_boxed_str());
    vec![
        Step::new(
            &format!("{node}: plan"),
            move |call| {
                requires([
                    is_this_node(call),
                    problem(!offers(call, "file_write"), || {
                        "the planning turn does not offer file_write".to_owned()
                    }),
                    problem(!last_text(call).contains("## Writes in this phase"), || {
                        "the planning turn's context does not say that a write is refused"
                            .to_owned()
                    }),
                ])
            },
            say(&format!(
                "Plan: write notes/{node}.txt with file_write, then report."
            )),
        ),
        Step::new(
            &format!("{node}: act"),
            move |call| {
                requires([
                    is_this_node(call),
                    file_write_not_offered(call),
                    problem(!tool_result_ids(call.messages.last()).is_empty(), || {
                        "a tool already ran".to_owned()
                    }),
                ])
            },
            calling(
                "",
                vec![write_call(
                    call_id,
                    &format!("notes/{node}.txt"),
                    &format!("{}\n", node.to_uppercase()),
                )],
            ),
        ),
        Step::new(
            &format!("{node}: report"),
            move |call| requires([is_this_node(call), carries_result(call, call_id)]),
            say(done),
        ),
    ]
}

fn script() -> Vec<Step> {
    let mut script = vec![Step::new(
        "decompose the request",
        |call| {
            let prompt = last_text(call);
            requires([
                problem(
                    !prompt.starts_with("Decompose this task into sub-goals"),
                    || "this is not the goal decomposer".to_owned(),
                ),
                problem(!prompt.contains(REQUEST), || {
                    "the decomposer is not given the request".to_owned()
                }),
            ])
        },
        say(&two_nodes(NODE_ALPHA, NODE_BETA)),
    )];
    script.extend(worker_steps("alpha", NODE_ALPHA, ALPHA_DONE, None));
    script.extend(worker_steps("beta", NODE_BETA, BETA_DONE, Some(ALPHA_DONE)));
    script.push(verify_step("alpha", ALPHA_DONE));
    script.push(verify_step("beta", BETA_DONE));
    script
}

#[test]
fn decomposes_hands_each_node_to_the_executor_runs_the_worker_loop_and_delivers() {
    golden_test(
        "decomposes_hands_each_node_to_the_executor_runs_the_worker_loop_and_delivers",
        || async {
            scripted_provider_registry();
            let script = script();
            let run = run_golden(request("two-nodes", REQUEST, &script))
                .await
                .unwrap();
            let answers = texts(&run);

            // Nothing landed in the checkout the test runs from.
            no_stray_entries(&run);

            // Every provider call was the step the script expected, and every step ran.
            no_violations(&run, &script);

            // The tools ran: what file_write reported back to the worker, in order.
            let reported: Vec<(String, String, bool)> = run
                .tool_results
                .iter()
                .map(|r| {
                    (
                        r.tool_call_id.as_str().unwrap().to_string_lossy(),
                        r.name.clone(),
                        r.is_error,
                    )
                })
                .collect();
            assert_eq!(
                reported,
                [
                    ("call_alpha".to_owned(), "file_write".to_owned(), false),
                    ("call_beta".to_owned(), "file_write".to_owned(), false),
                ]
            );
            let contents: Vec<String> = run
                .tool_results
                .iter()
                .map(|r| r.content.to_string_lossy())
                .collect();
            assert_eq!(contents.len(), 2);
            assert!(matches(
                "^File written: notes\\/alpha\\.txt\\b",
                &contents[0]
            ));
            assert!(matches(
                "^File written: notes\\/beta\\.txt\\b",
                &contents[1]
            ));

            // The work reached the project.
            assert_eq!(read(&run, "notes/alpha.txt"), "ALPHA\n");
            assert_eq!(read(&run, "notes/beta.txt"), "BETA\n");
            assert!(
                std::path::Path::new(&run.project)
                    .join("README.md")
                    .exists()
            );

            // It reached the project through workspace leases: each node's worker wrote into a
            // lease of its own, and its one file landed when the lease was published. Every
            // lease was then released.
            had_leases(&run);
            let committed: Vec<(Option<f64>, Option<f64>)> = run
                .logged
                .iter()
                .filter(|l| l.message == "Workspace lease committed")
                .map(|l| {
                    let number = |key: &str| l.meta.get(key).and_then(number);
                    (number("files"), number("conflicts"))
                })
                .collect();
            assert_eq!(committed, [(Some(1.0), Some(0.0)), (Some(1.0), Some(0.0))]);
            leases_released(&run);

            // A node's worker sends one system prompt and one tool list, byte for byte, on
            // every call.
            for node in ["alpha", "beta"] {
                let call_for = |step: &str| {
                    let name = format!("{node}: {step}");
                    &run.calls[run.served.iter().position(|s| *s == name).unwrap()]
                };
                let [plan, act, report] = [call_for("plan"), call_for("act"), call_for("report")];
                assert_eq!(
                    act.system_prompt, plan.system_prompt,
                    "{node}: the system prompt changed between plan and act"
                );
                assert_eq!(
                    report.system_prompt, act.system_prompt,
                    "{node}: the system prompt changed between act and report"
                );
                let tools = |c: &ProviderCall| golden_support::dump::tools_json(&c.tools);
                assert_eq!(
                    tools(act),
                    tools(plan),
                    "{node}: the tool list changed between plan and act"
                );
                assert_eq!(
                    tools(report),
                    tools(act),
                    "{node}: the tool list changed within EXECUTING"
                );
                assert!(!last_text(act).contains("## Writes in this phase"));
                assert!(
                    !plan
                        .system_prompt
                        .to_string_lossy()
                        .contains("Current iteration")
                );
                assert!(last_text(act).contains(TURN_CONTEXT_HEADER));
                assert!(matches("Current iteration: \\d+", &last_text(report)));
            }

            // The task is recorded as done, and the answer reached the chat.
            let task = run.task.as_ref().unwrap();
            assert_eq!(
                task.status.as_str(),
                "completed",
                "task error: {}",
                error_of(&run).unwrap_or_else(|| "none".to_owned())
            );
            assert!(answers.iter().any(|a| a == ANSWER));
            // …and is the last thing the user read: nothing reported after it.
            assert_eq!(answers.last().map(String::as_str), Some(ANSWER));
            golden_support::compare("two-nodes", &run);
        },
    );
}
