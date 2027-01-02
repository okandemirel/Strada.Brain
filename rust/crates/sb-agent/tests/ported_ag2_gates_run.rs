//! Cases of the original's tests of `executeToolCalls` in `orchestrator.ts`: cancel, the
//! parallel group, the breakers, run scope and the tool context. Each test's name is the case's
//! title, and each file of the original is a module. As in the gate binary, `metadata: {
//! readOnly }` of the original's mocks is a member the class never reads.

#![allow(clippy::unwrap_used)]

mod ag2_gates_support;
mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ag2_gates_support::*;
use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::WorkerToolMetadata;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::agents::tools::tool_core_interface::{
    ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_rt::{AbortController, AbortReason};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions;

fn state_in(phase: AgentPhase) -> AgentState {
    let mut state = create_initial_state("t".into());
    state.phase = phase;
    state
}

// ── tool-call-cancel.test.ts ────────────────────────────────────────────────────────────────

mod tool_call_cancel {
    use super::*;

    fn cancellable(controller: &Rc<AbortController>) -> ToolExecutionOptions {
        let mut options = background();
        options.signal = Some(controller.signal().clone());
        options
    }

    #[test]
    fn stops_the_batch_after_the_call_that_was_running_and_answers_every_call() {
        run(async {
            let controller = Rc::new(AbortController::new());
            let aborts = Rc::clone(&controller);
            let build = Mock::new(
                "long_build",
                Rc::new(move |_, _| {
                    aborts.abort(AbortReason::Aborted);
                    Box::pin(std::future::ready(ok("built")))
                }),
            );
            let write = Mock::answering("file_write", "done");
            let commit = Mock::answering("git_commit", "done");
            let host = host(&[&build, &write, &commit]);

            let results = execute(
                &host.orch,
                "chat-cancel",
                vec![
                    call("c1", "long_build", json("{}")),
                    call("c2", "file_write", json("{}")),
                    call("c3", "git_commit", json("{}")),
                ],
                cancellable(&controller),
            )
            .await;

            assert_eq!(write.calls(), 0);
            assert_eq!(commit.calls(), 0);
            let ids: Vec<&Value> = results.iter().map(|r| &r.tool_call_id).collect();
            assert_eq!(
                ids,
                [&Value::from("c1"), &Value::from("c2"), &Value::from("c3")]
            );
            assert!(
                results[1..]
                    .iter()
                    .all(|r| is_error(r) && content(r).contains("cancelled"))
            );
        });
    }

    #[test]
    fn starts_none_of_a_parallel_group_when_the_run_is_already_cancelled() {
        run(async {
            let grep = Mock::answering("grep", "found");
            let read = Mock::answering("file_read", "read");
            let host = host(&[&grep, &read]);
            let controller = Rc::new(AbortController::new());
            controller.abort(AbortReason::Aborted);

            let results = execute(
                &host.orch,
                "chat-cancel",
                vec![
                    call("c1", "grep", json("{}")),
                    call("c2", "file_read", json("{}")),
                ],
                cancellable(&controller),
            )
            .await;

            assert_eq!(grep.calls(), 0);
            assert_eq!(read.calls(), 0);
            assert_eq!(results.len(), 2);
        });
    }

    #[test]
    fn does_not_run_a_call_whose_run_was_cancelled_while_its_gates_were_still_deciding() {
        run(async {
            let controller = Rc::new(AbortController::new());
            let write = Mock::answering("file_write", "written");
            let aborts = Rc::clone(&controller);
            let reviewed = Rc::new(Cell::new(0));
            let count = Rc::clone(&reviewed);
            let host = host_with(held(&[&write]), "/tmp/test-project", |o| {
                // The write review is the last thing a call waits on before it runs.
                o.test_hooks.review_self_managed_write = Some(Rc::new(move || {
                    count.set(count.get() + 1);
                    aborts.abort(AbortReason::Aborted);
                }));
            });

            execute(
                &host.orch,
                "chat-cancel",
                vec![call("c1", "file_write", json("{}"))],
                cancellable(&controller),
            )
            .await;

            assert_eq!(reviewed.get(), 1);
            assert_eq!(write.calls(), 0);
        });
    }
}

// ── orchestrator-parallel-tools.test.ts ─────────────────────────────────────────────────────

mod parallel_tools {
    use super::*;

    #[derive(Default)]
    struct Tracker {
        active: Cell<u32>,
        max: Cell<u32>,
        started: RefCell<Vec<String>>,
    }

    fn tracking(name: &str, tracker: &Rc<Tracker>) -> Rc<Mock> {
        let tracker = Rc::clone(tracker);
        let tool = name.to_owned();
        Mock::new(
            name,
            Rc::new(move |_, _| {
                let tracker = Rc::clone(&tracker);
                let tool = tool.clone();
                Box::pin(async move {
                    tracker.started.borrow_mut().push(tool.clone());
                    tracker.active.set(tracker.active.get() + 1);
                    tracker.max.set(tracker.max.get().max(tracker.active.get()));
                    // Siblings started together also enter before this one leaves.
                    sb_rt::sleep(5.0).await;
                    tracker.active.set(tracker.active.get() - 1);
                    ok(&format!("{tool} result"))
                })
            }),
        )
    }

    fn ids(results: &[ToolResult]) -> Vec<String> {
        results
            .iter()
            .map(|r| r.tool_call_id.as_str().unwrap().to_string_lossy())
            .collect()
    }

    #[test]
    fn runs_a_leading_group_of_independent_read_only_tools_concurrently_preserving_id_keyed_order()
    {
        run(async {
            let tracker = Rc::new(Tracker::default());
            let host = host(&[
                &tracking("grep", &tracker),
                &tracking("list_directory", &tracker),
                &tracking("file_read", &tracker),
            ]);
            let results = execute(
                &host.orch,
                "chat-par",
                vec![
                    call("c1", "grep", json("{}")),
                    call("c2", "list_directory", json("{}")),
                    call("c3", "file_read", json("{}")),
                ],
                ToolExecutionOptions::default(),
            )
            .await;
            assert_eq!(tracker.max.get(), 3);
            assert_eq!(ids(&results), ["c1", "c2", "c3"]);
        });
    }

    #[test]
    fn keeps_a_read_after_a_write_strictly_serial_no_overlap_once_a_write_appears() {
        run(async {
            let tracker = Rc::new(Tracker::default());
            let host = host(&[
                &tracking("file_read", &tracker),
                &tracking("file_write", &tracker),
                &tracking("grep", &tracker),
            ]);
            let results = execute(
                &host.orch,
                "chat-serial",
                vec![
                    call("w1", "file_write", path_input("a.txt")),
                    call("r1", "file_read", json("{}")),
                    call("g1", "grep", json("{}")),
                ],
                ToolExecutionOptions::default(),
            )
            .await;
            assert_eq!(tracker.max.get(), 1);
            assert_eq!(ids(&results), ["w1", "r1", "g1"]);
        });
    }

    #[test]
    fn parallelizes_only_the_leading_read_group_then_runs_the_write_and_trailing_read_serial() {
        run(async {
            let tracker = Rc::new(Tracker::default());
            let host = host(&[
                &tracking("file_read", &tracker),
                &tracking("grep", &tracker),
                &tracking("file_write", &tracker),
            ]);
            let results = execute(
                &host.orch,
                "chat-lead",
                vec![
                    call("r1", "file_read", json("{}")),
                    call("g1", "grep", json("{}")),
                    call("w1", "file_write", path_input("a.txt")),
                ],
                ToolExecutionOptions::default(),
            )
            .await;
            assert_eq!(tracker.max.get(), 2);
            assert_eq!(ids(&results), ["r1", "g1", "w1"]);
        });
    }

    #[test]
    fn runs_a_turns_dotnet_build_then_dotnet_test_one_after_the_other() {
        run(async {
            let project = TempDir::new().unwrap();
            std::fs::write(format!("{}/Game.sln", project.path()), "").unwrap();
            let tracker = Rc::new(Tracker::default());
            let build = tracking("dotnet_build", &tracker);
            let test = tracking("dotnet_test", &tracker);
            // As tool-registry.ts registers them.
            let registry: LinkedHashMap<String, WorkerToolMetadata> =
                ["dotnet_build", "dotnet_test"]
                    .into_iter()
                    .map(|name| {
                        let metadata = WorkerToolMetadata {
                            read_only: Some(true),
                            available: Some(true),
                            ..WorkerToolMetadata::default()
                        };
                        (name.to_owned(), metadata)
                    })
                    .collect();
            let host = host_with(held(&[&build, &test]), &project.path(), |o| {
                o.live_tool_metadata = Some(Rc::new(RefCell::new(registry)));
            });

            let results = execute(
                &host.orch,
                "chat-dotnet",
                vec![
                    call("b1", "dotnet_build", json("{}")),
                    call("t1", "dotnet_test", json(r#"{"no_build":true}"#)),
                ],
                ToolExecutionOptions::default(),
            )
            .await;

            assert_eq!(build.calls(), 1);
            assert_eq!(test.calls(), 1);
            assert_eq!(tracker.max.get(), 1);
            assert_eq!(*tracker.started.borrow(), ["dotnet_build", "dotnet_test"]);
            assert_eq!(ids(&results), ["b1", "t1"]);
        });
    }
}

// ── verification-tool-breaker.test.ts ───────────────────────────────────────────────────────

mod verification_tool_breaker {
    use super::*;

    fn breaker(name: &str) -> (Host, Rc<Mock>) {
        let tool = Mock::answering(name, "");
        tool.answers(failed("compile failed (CS0103)"));
        let host = host_with(held(&[&tool]), "/tmp/breaker-test", |_| {});
        (host, tool)
    }

    async fn four_times(host: &Host, name: &str, input: Value) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0..4 {
            let calls = vec![call(&format!("t{i}"), name, input.clone())];
            let results = execute(&host.orch, "chat1", calls, background()).await;
            out.push(content(&results[0]));
        }
        out
    }

    /// A failed result of the shell, with what it says of the process.
    fn exited(
        text: &str,
        code: f64,
        duration: f64,
    ) -> Result<ToolExecutionResult, sb_contracts::AppError> {
        let mut metadata = ToolResultMetadata::default();
        metadata.extra.insert("exitCode", Value::from(code));
        metadata.extra.insert("timedOut", Value::from(false));
        metadata.extra.insert("durationMs", Value::from(duration));
        Ok(ToolExecutionResult {
            content: text.into(),
            is_error: Some(true),
            metadata: Some(metadata),
        })
    }

    fn disabled(content: &str) -> bool {
        content.contains("temporarily disabled")
    }

    fn command(text: &str) -> Value {
        fields(&[("command", text)])
    }

    #[test]
    fn keeps_shell_exec_available_when_the_shell_ran_the_tests_and_they_were_red() {
        run(async {
            let (host, tool) = breaker("shell_exec");
            tool.answers(failed("Tests: 3 failed, 40 passed\nExit code: 1"));
            let results = four_times(&host, "shell_exec", command("npm test")).await;
            assert_eq!(tool.calls(), 4);
            assert!(results.iter().all(|r| !disabled(r)), "{results:?}");
        });
    }

    #[test]
    fn and_a_verifier_that_could_not_start_is_a_broken_tool_not_a_verdict() {
        run(async {
            let (host, tool) = breaker("shell_exec");
            tool.answers(exited(
                "$ npm test\nExit code: 127 | Duration: 3ms\n\n--- stderr ---\n\
                 zsh: command not found: npm",
                127.0,
                3.0,
            ));
            let results = four_times(&host, "shell_exec", command("npm test")).await;
            assert_eq!(tool.calls(), 3);
            assert!(disabled(&results[3]), "{results:?}");
        });
    }

    #[test]
    fn and_a_red_suite_whose_output_mentions_a_missing_file_is_still_a_verdict() {
        run(async {
            let (host, tool) = breaker("shell_exec");
            tool.answers(exited(
                "$ npm test\nExit code: 1 | Duration: 900ms\n\n--- stdout ---\n\
                 FAIL handles No such file or directory\nTests: 1 failed, 40 passed",
                1.0,
                900.0,
            ));
            let results = four_times(&host, "shell_exec", command("npm test")).await;
            assert_eq!(tool.calls(), 4);
            assert!(results.iter().all(|r| !disabled(r)), "{results:?}");
        });
    }

    #[test]
    fn but_a_shell_command_that_is_not_a_verifier_still_trips_it() {
        run(async {
            let (host, tool) = breaker("shell_exec");
            tool.answers(failed(
                "ls: cannot access 'nope': No such file\nExit code: 2",
            ));
            let results = four_times(&host, "shell_exec", command("ls nope")).await;
            assert_eq!(tool.calls(), 3);
            assert!(disabled(&results[3]), "{results:?}");
        });
    }

    #[test]
    fn keeps_a_verification_tool_available_however_often_it_reports_failure() {
        run(async {
            let (host, tool) = breaker("unity_verify_change");
            let results = four_times(&host, "unity_verify_change", json("{}")).await;
            assert_eq!(tool.calls(), 4);
            assert!(results.iter().all(|r| !disabled(r)), "{results:?}");
        });
    }

    #[test]
    fn still_disables_an_ordinary_tool_that_keeps_failing() {
        run(async {
            let (host, tool) = breaker("some_flaky_tool");
            let results = four_times(&host, "some_flaky_tool", json("{}")).await;
            assert!(results.iter().any(|r| disabled(r)), "{results:?}");
            assert!(tool.calls() < 4);
        });
    }
}

// ── ask-user-block-scope.test.ts ────────────────────────────────────────────────────────────

mod ask_user_block_scope {
    use super::*;
    use sb_turn::agents::orchestrator_clarification::{
        ClarificationIntervention, ClarificationKind,
    };

    const CHAT: &str = "chat-ask-user";

    fn make() -> (Rc<Host>, Rc<Mock>) {
        let tool = Mock::answering("ask_user", "REACHED THE USER");
        let host = host_with(held(&[&tool]), "/tmp/ask-user-scope-test", |o| {
            // The reviewer is not under test: it always says "answer it yourself".
            o.test_hooks.ask_user_clarification = Some(Rc::new(|| ClarificationIntervention {
                gate: Some("BLOCKED: answer it yourself".into()),
                ..ClarificationIntervention::of(ClarificationKind::Continue)
            }));
        });
        (Rc::new(host), tool)
    }

    async fn ask(host: &Host, id: &str) -> String {
        let mut options = interactive();
        options.task_prompt = Some("build the thing".into());
        options.identity_key = Some("identity-1".to_owned());
        options.agent_state = Some(state_in(AgentPhase::Executing));
        let calls = vec![call(id, "ask_user", fields(&[("question", "which one?")]))];
        let results = execute(&host.orch, CHAT, calls, options).await;
        content(&results[0])
    }

    /// The questions of `ids`, asked inside the run.
    async fn asked_in_run(host: &Rc<Host>, run_id: &str, ids: &[&str]) -> Vec<String> {
        let inner = Rc::clone(host);
        let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
        in_run(&host.orch, CHAT, run_id, move || async move {
            let mut out = Vec::new();
            for id in &ids {
                out.push(ask(&inner, id).await);
            }
            out
        })
        .await
    }

    fn blocked(content: &str) -> bool {
        content.starts_with("BLOCKED:")
    }

    #[test]
    fn a_run_that_ended_holding_two_blocks_does_not_spend_the_next_runs_budget() {
        run(async {
            let (host, tool) = make();
            let first_run = asked_in_run(&host, "run-a", &["a1", "a2"]).await;
            assert!(first_run.iter().all(|r| blocked(r)), "{first_run:?}");
            assert_eq!(tool.calls(), 0, "run A never reached the user");

            let second = asked_in_run(&host, "run-b", &["b1"]).await;
            assert!(
                blocked(&second[0]),
                "run B's first question was waved through on run A's block count"
            );
            assert_eq!(tool.calls(), 0);
        });
    }

    #[test]
    fn two_interleaved_runs_on_one_chat_each_get_their_own_two_blocks() {
        run(async {
            let (host, tool) = make();
            let mut results = Vec::new();
            for id in ["1", "2"] {
                for run_id in ["run-a", "run-b"] {
                    let call_id = format!("{run_id}-{id}");
                    results.extend(asked_in_run(&host, run_id, &[&call_id]).await);
                }
            }
            assert!(
                results.iter().all(|r| blocked(r)),
                "an interleaved sibling run consumed the other's budget"
            );
            assert_eq!(tool.calls(), 0);
        });
    }

    #[test]
    fn the_breaker_still_fires_on_the_third_block_inside_one_run() {
        run(async {
            let (host, tool) = make();
            let contents = asked_in_run(&host, "run-c", &["c1", "c2", "c3"]).await;
            assert!(contents[..2].iter().all(|r| blocked(r)));
            assert_eq!(contents[2], "REACHED THE USER");
            assert_eq!(tool.calls(), 1);
        });
    }

    #[test]
    fn an_expired_session_takes_its_run_scoped_counters_with_it() {
        run(async {
            let (host, _tool) = make();
            let inner = Rc::clone(&host);
            // Swept while the run is still open: a run that ends releases its own counters.
            in_run(&host.orch, CHAT, "run-d", move || async move {
                ask(&inner, "d1").await;
                assert_eq!(
                    inner.orch.ask_user_block_keys_for_tests().len(),
                    1,
                    "the block was not recorded at all"
                );
                let session = inner
                    .orch
                    .session_manager_for_tests()
                    .get_or_create_session(CHAT)
                    .unwrap();
                session.borrow_mut().last_activity = sb_rt::date_now() - 10.0 * 3_600_000.0;
                drop(session);
                inner.orch.cleanup_sessions(Some(3_600_000.0)).unwrap();
                assert_eq!(
                    inner.orch.ask_user_block_keys_for_tests(),
                    Vec::<String>::new(),
                    "the run-scoped key outlived the conversation"
                );
            })
            .await;
        });
    }

    #[test]
    fn a_run_that_ends_releases_its_counters() {
        run(async {
            let (host, _tool) = make();
            let inner = Rc::clone(&host);
            in_run(&host.orch, CHAT, "run-e", move || async move {
                ask(&inner, "e1").await;
                assert_eq!(inner.orch.ask_user_block_keys_for_tests().len(), 1);
            })
            .await;
            assert_eq!(
                host.orch.ask_user_block_keys_for_tests(),
                Vec::<String>::new()
            );
        });
    }

    #[test]
    fn outside_a_run_the_counter_is_still_the_conversations() {
        run(async {
            let (host, _tool) = make();
            let mut contents = Vec::new();
            for id in ["n1", "n2", "n3"] {
                contents.push(ask(&host, id).await);
            }
            assert!(contents[..2].iter().all(|r| blocked(r)));
            assert_eq!(contents[2], "REACHED THE USER");
        });
    }
}

// ── tool-circuit-breaker-scope.test.ts ──────────────────────────────────────────────────────

mod tool_circuit_breaker_scope {
    use super::*;

    fn failing() -> (Rc<Host>, Rc<Mock>) {
        let tool = Mock::answering("file_read", "");
        tool.answers(failed("ENOENT"));
        let host = host_with(held(&[&tool]), "/tmp/breaker-scope-test", |_| {});
        (Rc::new(host), tool)
    }

    async fn read(host: &Host, path: &str) -> String {
        let calls = vec![call(&format!("t-{path}"), "file_read", path_input(path))];
        let results = execute(&host.orch, "chat1", calls, background()).await;
        content(&results[0])
    }

    async fn reads_in_run(host: &Rc<Host>, run_id: &str, paths: Vec<String>) -> Vec<String> {
        let inner = Rc::clone(host);
        in_run(&host.orch, "chat1", run_id, move || async move {
            let mut out = Vec::new();
            for path in &paths {
                out.push(read(&inner, path).await);
            }
            out
        })
        .await
    }

    #[test]
    fn one_nodes_misses_do_not_disable_the_tool_for_a_sibling_node_on_the_same_chat_id() {
        run(async {
            let (host, tool) = failing();
            let paths = (0..12).map(|i| format!("a{i}.cs")).collect();
            reads_in_run(&host, "supervisor:chat1:node-a", paths).await;
            assert_eq!(tool.calls(), 12);

            tool.answers(ok("ok"));
            let sibling =
                reads_in_run(&host, "supervisor:chat1:node-b", vec!["b0.cs".to_owned()]).await;

            assert_eq!(tool.calls(), 13, "node B was refused for node A's failures");
            assert_eq!(sibling[0], "ok");
        });
    }

    #[test]
    fn the_refusal_names_the_count_the_target_the_run_scope_and_the_retry_window() {
        run(async {
            let (host, _tool) = failing();
            let paths = vec!["same.cs".to_owned(); 4];
            let results = reads_in_run(&host, "run:x", paths).await;
            let refusal = &results[3];
            assert!(
                refusal.contains("failed 3 consecutive times on 'same.cs'"),
                "{refusal}"
            );
            assert!(refusal.contains("in this run"), "{refusal}");
            let after = refusal
                .split_once("one retry is admitted after ")
                .unwrap()
                .1;
            let seconds = after.split_once('s').unwrap().0;
            assert!(seconds.parse::<u32>().is_ok(), "{refusal}");
        });
    }

    #[test]
    fn outside_a_run_the_scope_named_is_the_conversation() {
        run(async {
            let (host, _tool) = failing();
            let mut refusal = String::new();
            for _ in 0..4 {
                refusal = read(&host, "same.cs").await;
            }
            assert!(refusal.contains("in this conversation"), "{refusal}");
        });
    }

    #[test]
    fn session_cleanup_drops_stale_profile_touch_stamps() {
        run(async {
            let (host, _tool) = failing();
            let sessions = host.orch.session_manager_for_tests();
            let now = sb_rt::date_now();
            sessions
                .persist_time_map()
                .borrow_mut()
                .insert("touch:user-old".to_owned(), now - 10.0 * 3_600_000.0);
            sessions
                .persist_time_map()
                .borrow_mut()
                .insert("touch:user-recent".to_owned(), now);

            host.orch.cleanup_sessions(Some(3_600_000.0)).unwrap();

            let stamps = sessions.persist_time_map().borrow();
            assert!(!stamps.contains_key("touch:user-old"));
            assert!(stamps.contains_key("touch:user-recent"));
        });
    }
}

// ── tool-offered-now.test.ts ────────────────────────────────────────────────────────────────

mod tool_offered_now {
    use super::*;

    #[test]
    fn executes_the_recovered_tool_not_only_offers_it() {
        run(async {
            let metadata = |available: bool, reason: Option<&str>| WorkerToolMetadata {
                available: Some(available),
                availability_reason: reason.map(str::to_owned),
                ..WorkerToolMetadata::default()
            };
            let registry = Rc::new(RefCell::new(LinkedHashMap::new()));
            registry.borrow_mut().insert(
                "unity_create_scene".to_owned(),
                metadata(false, Some("Bridge disconnected")),
            );
            let tool = Mock::answering("unity_create_scene", "scene created");
            let live = Rc::clone(&registry);
            let host = host_with(held(&[&tool]), "/tmp/test-project", |o| {
                o.require_confirmation = true;
                o.live_tool_metadata = Some(live);
            });
            let call_it = || async {
                let calls = vec![call("t1", "unity_create_scene", json("{}"))];
                let mut results = execute(&host.orch, "chat-af11", calls, background()).await;
                results.remove(0)
            };

            let refused = call_it().await;
            assert!(is_error(&refused));
            assert!(content(&refused).contains("Bridge disconnected"));

            // The editor reconnects: the same call must no longer be refused for it.
            registry
                .borrow_mut()
                .replace("unity_create_scene".to_owned(), metadata(true, None));
            assert!(!content(&call_it().await).contains("Bridge disconnected"));
        });
    }
}

// ── orchestrator-tool-run-scope.test.ts ─────────────────────────────────────────────────────

mod tool_run_scope {
    use super::*;
    use sb_contracts::agent_core::control::run_clock::RunClockView;
    use sb_contracts::traits::ParentRun;
    use sb_engine::agent_core::runner::agent_runner::ParentRunScope;
    use sb_kernel::agent_core::control::budget::create_budget;

    pub struct Clock;
    impl RunClockView for Clock {
        fn now(&self) -> f64 {
            0.0
        }
        fn remaining_task_ms(&self) -> f64 {
            f64::INFINITY
        }
    }

    #[test]
    fn hands_the_runs_signal_and_parent_run_scope_to_the_tool() {
        run(async {
            let seen: Rc<RefCell<Vec<ToolContext>>> = Rc::default();
            let record = Rc::clone(&seen);
            let probe = Mock::new(
                "probe_context",
                Rc::new(move |_, context| {
                    record.borrow_mut().push(context);
                    Box::pin(std::future::ready(ok("ok")))
                }),
            );
            let host = host(&[&probe]);
            let controller = AbortController::new();
            let parent_run: Rc<dyn ParentRun> = Rc::new(ParentRunScope {
                signal: controller.signal().clone(),
                budget: create_budget(1000.0, 1.0, None),
                clock_view: Rc::new(Clock),
                metric_id: None,
                instinct_user_id: None,
            });
            let mut options = background();
            options.signal = Some(controller.signal().clone());
            options.parent_run = Some(Rc::clone(&parent_run));

            execute(
                &host.orch,
                "chat-1",
                vec![call("c1", "probe_context", json("{}"))],
                options,
            )
            .await;

            let seen = seen.take();
            assert_eq!(seen.len(), 1);
            // The very signal: a listener added to the run's is removed through the tool's (ids
            // are a signal's own), and what aborts the run aborts it.
            let signal = seen[0].signal.as_ref().unwrap();
            let heard = Rc::new(Cell::new(false));
            let hear = Rc::clone(&heard);
            let listener = controller.signal().add_listener(move |_| {
                hear.set(true);
                Ok(())
            });
            signal.remove_listener(listener);
            assert!(!signal.aborted());
            controller.abort(AbortReason::Aborted);
            assert!(signal.aborted());
            assert!(!heard.get(), "the tool was handed another signal");
            assert!(Rc::ptr_eq(
                seen[0].parent_run.as_ref().unwrap(),
                &parent_run
            ));
            host.orch.dispose().await;
        });
    }
}

// ── orchestrator-tool-duration-log.test.ts ──────────────────────────────────────────────────

mod tool_duration_log {
    use super::*;

    /// The metadata of the "Tool executed" lines naming the tool. Each case here names its own:
    /// the lines of a process share one buffer.
    fn executed_lines(tool: &str) -> Vec<(&'static str, sb_js::json::Object)> {
        sb_log::get_log_ring_buffer()
            .into_iter()
            .filter(|entry| entry.message.to_string_lossy() == "Tool executed")
            .filter_map(|entry| {
                let level = entry.level.name();
                let meta = entry.meta?;
                (common::text(&Value::Object(meta.clone()), "tool").as_deref() == Some(tool))
                    .then_some((level, meta))
            })
            .collect()
    }

    async fn call_probe(tool: Rc<Mock>, id: &str) {
        let name = tool.name.clone();
        let host = host(&[&tool]);
        execute(
            &host.orch,
            "chat-duration",
            vec![call(id, &name, json("{}"))],
            ToolExecutionOptions::default(),
        )
        .await;
    }

    #[test]
    fn writes_one_info_line_per_executed_tool_naming_the_tool_and_how_long_it_took() {
        run(async {
            let slow = Mock::new(
                "slow_probe",
                Rc::new(|_, _| {
                    Box::pin(async {
                        sb_rt::sleep(40.0).await;
                        ok("done")
                    })
                }),
            );
            call_probe(slow, "c1").await;

            let lines = executed_lines("slow_probe");
            assert_eq!(lines.len(), 1);
            let (level, meta) = &lines[0];
            assert_eq!(*level, "info");
            let meta = Value::Object(meta.clone());
            assert_eq!(
                common::text(&meta, "chatId").as_deref(),
                Some("chat-duration")
            );
            assert_eq!(meta.get("isError").and_then(Value::as_bool), Some(false));
            assert!(meta.get("durationMs").and_then(Value::as_number).unwrap() >= 35.0);
        });
    }

    #[test]
    fn times_a_failing_tool_too_a_retry_loop_is_where_the_time_goes() {
        run(async {
            let failing = Mock::answering("failing_probe", "");
            failing.answers(failed("Error: nothing here"));
            call_probe(failing, "c2").await;

            let lines = executed_lines("failing_probe");
            assert_eq!(lines.len(), 1);
            let (level, meta) = &lines[0];
            assert_eq!(*level, "info");
            let meta = Value::Object(meta.clone());
            assert_eq!(meta.get("isError").and_then(Value::as_bool), Some(true));
            assert!(meta.get("durationMs").and_then(Value::as_number).is_some());
        });
    }
}

// ── orchestrator-phase-write-gate.test.ts ───────────────────────────────────────────────────

mod phase_write_gate {
    use super::*;

    use sb_agent::agents::orchestrator::Orchestrator;
    use sb_contracts::agents::providers::provider_core_interface::ToolCall;
    use sb_js::JsString;
    use sb_kernel::agent_core::engine::phase_write_access::{
        phase_write_refusal, split_calls_by_phase,
    };

    const NOT_WRITING: [AgentPhase; 3] = [
        AgentPhase::Planning,
        AgentPhase::Replanning,
        AgentPhase::Reflecting,
    ];

    struct Case {
        host: Host,
        write: Rc<Mock>,
        read: Rc<Mock>,
    }

    fn case() -> Case {
        let write = Mock::answering("file_write", "ran");
        let read = Mock::answering("file_read", "ran");
        let host = host(&[&write, &read]);
        Case { host, write, read }
    }

    async fn run_in_phase(case: &Case, name: &str, phase: Option<AgentPhase>) -> ToolResult {
        let mut options = background();
        options.agent_state = phase.map(state_in);
        let input = fields(&[("path", "Assets/Modules/AModule/A.cs"), ("content", "// x")]);
        one(&case.host.orch, "chat1", name, input, options).await
    }

    #[test]
    fn is_refused_in_each_phase_that_does_not_write() {
        run(async {
            for phase in NOT_WRITING {
                let case = case();
                let result = run_in_phase(&case, "file_write", Some(phase)).await;
                assert_eq!(
                    case.write.calls(),
                    0,
                    "the write ran during {}",
                    phase.as_str()
                );
                assert!(is_error(&result));
                let text = content(&result).to_lowercase();
                assert!(text.contains("plan") || text.contains("reflect"), "{text}");
            }
        });
    }

    #[test]
    fn still_runs_while_executing() {
        run(async {
            let case = case();
            run_in_phase(&case, "file_write", Some(AgentPhase::Executing)).await;
            assert_eq!(case.write.calls(), 1);
        });
    }

    #[test]
    fn leaves_reads_alone_in_every_phase() {
        run(async {
            let case = case();
            run_in_phase(&case, "file_read", Some(AgentPhase::Planning)).await;
            assert_eq!(case.read.calls(), 1);
        });
    }

    #[test]
    fn does_not_refuse_when_no_phase_is_known() {
        run(async {
            let case = case();
            run_in_phase(&case, "file_write", None).await;
            assert_eq!(case.write.calls(), 1);
        });
    }

    // A refusal is not a step the run took.

    fn tool_call(id: &str, name: &str, members: &[(&str, &str)]) -> ToolCall {
        call(id, name, fields(members))
    }

    fn write_of(id: &str) -> ToolCall {
        tool_call(
            id,
            "file_write",
            &[("path", "notes/a.txt"), ("content", "A")],
        )
    }

    fn read_of(id: &str) -> ToolCall {
        tool_call(id, "file_read", &[("path", "notes/a.txt")])
    }

    fn written(id: &str) -> ToolResult {
        ToolResult {
            tool_call_id: Value::from(id),
            content: "File written: notes/a.txt (1 lines, 1 bytes)".into(),
            is_error: None,
            metadata: None,
        }
    }

    /// What a write that ran and failed reports: the tool's own error, no refusal mark.
    fn failed_at_run_time(id: &str) -> ToolResult {
        ToolResult {
            tool_call_id: Value::from(id),
            content: "Error: could not write file (EISDIR)".into(),
            is_error: Some(true),
            metadata: None,
        }
    }

    /// The real gate's answer to a write called while planning.
    async fn refused_while_planning(case: &Case, id: &str) -> ToolResult {
        let mut options = background();
        options.agent_state = Some(state_in(AgentPhase::Planning));
        let calls = vec![write_of(id)];
        let mut results = execute(&case.host.orch, "chat1", calls, options).await;
        let mut result = results.remove(0);
        result.tool_call_id = Value::from(id);
        result
    }

    fn split(
        orch: &Rc<Orchestrator>,
        calls: &[ToolCall],
        phase: AgentPhase,
    ) -> sb_kernel::agent_core::engine::phase_write_access::PhaseCallSplit {
        split_calls_by_phase(calls, phase, &|name, phase| {
            orch.phase_refuses_for_tests(name, phase)
        })
    }

    #[test]
    fn refuses_an_allowlisted_write_a_write_a_tool_declares_and_a_batch_in_every_phase_that_does_not_write_create_skill_passes()
     {
        run(async {
            let tools = [
                Mock::declared("file_edit", true),
                Mock::declared("shell_exec", true),
                Mock::declared("scene_patch", false),
                Mock::declared("batch_execute", true),
                Mock::declared("create_skill", false),
                Mock::declared("file_read", true),
            ];
            let host = host(&tools.iter().collect::<Vec<_>>());
            let made: Vec<ToolCall> = tools
                .iter()
                .map(|tool| call(&format!("tc-{}", tool.name), &tool.name, json("{}")))
                .collect();
            let names =
                |calls: &[ToolCall]| calls.iter().map(|c| c.name.clone()).collect::<Vec<_>>();

            for phase in NOT_WRITING {
                let split = split(&host.orch, &made, phase);
                assert_eq!(
                    names(&split.runnable),
                    ["create_skill", "file_read"],
                    "{}",
                    phase.as_str()
                );
                let refused: Vec<String> = split
                    .refusals
                    .iter()
                    .map(|r| r.tool_call_id.as_str().unwrap().to_string_lossy())
                    .collect();
                assert_eq!(
                    refused,
                    [
                        "tc-file_edit",
                        "tc-shell_exec",
                        "tc-scene_patch",
                        "tc-batch_execute"
                    ],
                    "{}",
                    phase.as_str()
                );
            }
            assert_eq!(
                split(&host.orch, &made, AgentPhase::Executing).runnable,
                made
            );
        });
    }

    #[test]
    fn the_gate_answers_with_the_refusal_text_and_nothing_a_reader_could_filter_on() {
        run(async {
            let case = case();
            let refusal = refused_while_planning(&case, "p1").await;
            assert_eq!(
                refusal,
                ToolResult {
                    tool_call_id: Value::from("p1"),
                    content: phase_write_refusal(AgentPhase::Planning).as_str().into(),
                    is_error: Some(true),
                    metadata: None,
                }
            );
            // The spine's split answers a refused call with the same result the gate gives.
            let split = split(
                &case.host.orch,
                &[write_of("p1"), read_of("r1")],
                AgentPhase::Planning,
            );
            assert_eq!(split.refusal(&Value::from("p1")), Some(&refusal));
            assert_eq!(split.runnable, [read_of("r1")]);
        });
    }

    mod tool_turn {
        //! `portExecuteToolTurn` over the orchestrator, with a run context whose autonomy
        //! trackers are real and nothing else wired.

        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        use sb_agent::agents::orchestrator::{EngineShell, Orchestrator};
        use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
        use sb_contracts::agents::providers::provider_core_interface::ToolCall;
        use sb_contracts::traits::ParentRun;
        use sb_engine::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};
        use sb_engine::agent_core::engine::tool_turn::execute::port_execute_tool_turn;
        use sb_engine::agent_core::runner::orchestrator_port::ExecuteToolCallsParams;
        use sb_goals::tasks::progress_signals::ProgressLanguage;
        use sb_js::JsString;
        use sb_kernel::agent_core::control::budget::create_budget;
        use sb_kernel::agent_core::engine::phase_write_access::split_calls_by_phase;
        use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
        use sb_turn::agents::orchestrator_autonomy_tracker::{
            CreateAutonomyBundleParams, create_autonomy_bundle,
        };
        use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
            SupervisorAssignment, SupervisorRole,
        };

        pub fn bundle_params() -> CreateAutonomyBundleParams {
            CreateAutonomyBundleParams {
                error_learning: None,
                prompt: "write a note".into(),
                iteration_budget: 20.0,
                strada_deps: None,
                project_path: None,
                design_doc: None,
                project_world_summary: None,
                project_world_fingerprint: None,
                include_control_loop_tracker: false,
                previous_journal_snapshot: None,
                conformance_enabled: None,
                conformance_framework_paths_only: None,
                loop_fingerprint_threshold: None,
                loop_fingerprint_window: None,
                loop_density_threshold: None,
                loop_density_window: None,
                loop_max_recovery_episodes: None,
                loop_stale_analysis_threshold: None,
                loop_hard_cap_replan: None,
                loop_hard_cap_block: None,
                tool_metadata: None,
            }
        }

        fn run_context(session: SessionRef) -> EngineRunContext {
            let bundle = create_autonomy_bundle(bundle_params()).unwrap();
            let tracker =
                Rc::new(sb_kernel::agents::iteration_health_tracker::IterationHealthTracker::new());
            let assignment = SupervisorAssignment {
                role: SupervisorRole::Executor,
                provider_name: "mock".to_owned(),
                model_id: Some("m".to_owned()),
                provider: crate::common::Scripted::silent(),
                reason: String::new(),
                trace_source: None,
                assignment_version: None,
                catalog_version: None,
                served_by: None,
                substitution: None,
            };
            EngineRunContext {
                on_usage: None,
                iteration_health: tracker.clone(),
                health_adapter: Rc::new(
                    sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter::new(
                        tracker, "",
                    ),
                ),
                session,
                request_text: "write a note".into(),
                chat_id: "chat1".to_owned(),
                metric_id: None,
                tool_exec_mode: ToolExecutionMode::Background,
                workspace_lease: None,
                workspace_lease_retained: None,
                goal_context: None,
                real_tree_run: false,
                execution_journal: Rc::new(RefCell::new(bundle.execution_journal)),
                self_verification: Rc::new(RefCell::new(bundle.self_verification)),
                strada_conformance: Rc::new(bundle.strada_conformance),
                error_recovery: Rc::new(bundle.error_recovery),
                task_planner: Rc::new(RefCell::new(bundle.task_planner)),
                control_loop_tracker: None,
                system_prompt: RefCell::new(JsString::new()),
                goals_decomposed: Cell::new(false),
                restrict_to_progress_tools: Cell::new(false),
                identity_key: "id-1".to_owned(),
                user_id: None,
                memory_owner_id: None,
                channel_type: None,
                attachments: None,
                conversation_scope: None,
                project_world_fingerprint: None,
                execution_strategy: RefCell::new(None),
                last_assignment: RefCell::new(Some(assignment)),
                last_tool_names: RefCell::new(Vec::new()),
                last_provider_capabilities: RefCell::new(None),
                cumulative_output_tokens: Cell::new(0.0),
                task_started_at_ms: sb_rt::date_now(),
                progress_language: ProgressLanguage::En,
                progress_title: "Task".into(),
                emit_progress: Rc::new(|_| Ok(())),
                worker_collector: None,
                profile_language: None,
                joins_parent_episode: false,
                worker_monitor_scope: None,
                memory_refresher: None,
                recall_ledger: RefCell::default(),
                fixed_execution_strategy: None,
                plain_loop_step_index: Cell::new(0.0),
            }
        }

        struct Run(sb_rt::AbortController);

        /// One model turn through the real tool turn, its calls split by the real gate's
        /// predicate. A call that runs returns what its tool is scripted to answer.
        pub async fn turn(
            orch: &Rc<Orchestrator>,
            state: AgentState,
            phase: AgentPhase,
            made: &[ToolCall],
        ) -> AgentState {
            let split = split_calls_by_phase(made, phase, &|name, phase| {
                orch.phase_refuses_for_tests(name, phase)
            });
            let mut state = state;
            state.phase = phase;
            let run = Run(sb_rt::AbortController::new());
            let scope: Rc<dyn ParentRun> = Rc::new(
                sb_engine::agent_core::runner::agent_runner::ParentRunScope {
                    signal: run.0.signal().clone(),
                    budget: create_budget(1000.0, 1.0, None),
                    clock_view: Rc::new(super::super::tool_run_scope::Clock),
                    metric_id: None,
                    instinct_user_id: None,
                },
            );
            let session: SessionRef = Rc::new(RefCell::new(Session::default()));
            let ctx = Rc::new(run_context(Rc::clone(&session)));
            let result = port_execute_tool_turn(
                Rc::new(EngineShell(Rc::clone(orch))),
                ExecuteToolCallsParams {
                    calls: split.runnable.clone(),
                    session,
                    state,
                    response_text: JsString::new(),
                    run_scope: scope,
                    split,
                },
                ctx,
            )
            .await
            .unwrap();
            result.advanced_state.unwrap()
        }
    }

    /// Each call made in its own turn, in order, through the tool turn.
    async fn record(case: &Case, calls: &[(AgentPhase, ToolCall, ToolResult)]) -> AgentState {
        let mut state = create_initial_state("write a note".into());
        for (phase, made, result) in calls {
            let answer = ToolExecutionResult {
                content: result.content.clone(),
                is_error: result.is_error,
                metadata: None,
            };
            let tool = if made.name == "file_write" {
                &case.write
            } else {
                &case.read
            };
            tool.answers(Ok(answer));
            state =
                tool_turn::turn(&case.host.orch, state, *phase, std::slice::from_ref(made)).await;
        }
        state
    }

    /// The original stubs error recovery to give no advice, so that a step's summary is the
    /// tool's own words. The run context takes the real engine only, so where the summary is
    /// read the turn is composed of the parts the tool turn calls: the tools run and tracked,
    /// then the steps recorded.
    async fn record_without_advice(
        case: &Case,
        calls: &[(AgentPhase, ToolCall, ToolResult)],
    ) -> AgentState {
        let mut state = create_initial_state("write a note".into());
        for (phase, made, result) in calls {
            let split = split(&case.host.orch, std::slice::from_ref(made), *phase);
            let runnable = split.runnable.clone();
            let mut answer = result.clone();
            answer.tool_call_id = made.id.clone();
            let results = trackers::unadvised(split, answer, *phase).await;
            state.phase = *phase;
            state =
                sb_turn::agents::orchestrator_loop_utils::record_step_results_and_check_reflection(
                    &state, &runnable, &results, 3.0,
                )
                .unwrap()
                .agent_state;
        }
        state
    }

    fn step(phase: AgentPhase, id: &str, result: ToolResult) -> (AgentPhase, ToolCall, ToolResult) {
        (phase, write_of(id), result)
    }

    fn verdict_for(
        state: &AgentState,
    ) -> sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelinePlan {
        use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
        use sb_verify::agents::autonomy::self_verification::VerificationState;
        use sb_verify::agents::autonomy::verifier_pipeline::{
            ReviewTask, VerifierPipelineParams, plan_verifier_pipeline,
        };

        let mut state = state.clone();
        state.phase = AgentPhase::Executing;
        let task = ReviewTask {
            r#type: "implementation".to_owned(),
            complexity: TaskComplexity::Simple,
            criticality: TaskCriticality::Low,
        };
        let verification = VerificationState {
            pending_files: Vec::new(),
            touched_files: vec!["notes/a.txt".to_owned()],
            has_compilable_changes: false,
            last_build_ok: None,
            last_verification_at: None,
            unity_console_errors: Vec::new(),
            unity_error_resolution_attempts: 0,
            build_gate_exhausted: false,
        };
        let prompt = JsString::from("Write notes/a.txt");
        let draft = JsString::from("Wrote notes/a.txt.");
        thread_local!(static RUNS: Cell<u32> = const { Cell::new(0) });
        RUNS.set(RUNS.get() + 1);
        plan_verifier_pipeline(&VerifierPipelineParams {
            prompt: &prompt,
            draft: &draft,
            state: &state,
            task: &task,
            verification_state: &verification,
            build_verification_gate: None,
            conformance_gate: None,
            log_entries: &[],
            chat_id: "chat-phase-refusal",
            task_started_at_ms: sb_rt::date_now() - 60_000.0 - f64::from(RUNS.get()),
            build_tools_available: Some(true),
            available_tool_names: None,
            project_path: None,
            tools_root: None,
        })
        .unwrap()
    }

    #[test]
    fn refused_while_planning_then_written_while_executing_the_verifier_approves_in_a_project_with_nothing_to_verify_with()
     {
        run(async {
            use sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelineDecision;
            let case = case();
            let refused = refused_while_planning(&case, "p1").await;
            let state = record(
                &case,
                &[
                    step(AgentPhase::Planning, "p1", refused),
                    step(AgentPhase::Executing, "w1", written("w1")),
                ],
            )
            .await;
            let plan = verdict_for(&state);

            let steps: Vec<(&str, bool)> = state
                .step_results
                .iter()
                .map(|s| (s.tool_name.as_str(), s.success))
                .collect();
            assert_eq!(steps, [("file_write", true)]);
            assert!(plan.evidence.review.recent_failures.is_empty());
            assert_eq!(plan.gate, None);
            assert_eq!(plan.initial_decision, VerifierPipelineDecision::Approve);
        });
    }

    #[test]
    fn a_write_that_ran_and_failed_still_waits_for_a_verification_even_when_the_next_write_succeeds()
     {
        run(async {
            use sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelineDecision;
            let case = case();
            let state = record_without_advice(
                &case,
                &[
                    step(AgentPhase::Executing, "f1", failed_at_run_time("f1")),
                    step(AgentPhase::Executing, "w1", written("w1")),
                ],
            )
            .await;
            let plan = verdict_for(&state);

            let failures: Vec<String> = plan
                .evidence
                .review
                .recent_failures
                .iter()
                .map(|f| f.to_string_lossy())
                .collect();
            assert_eq!(
                failures,
                ["file_write: Error: could not write file (EISDIR)"]
            );
            assert_eq!(plan.initial_decision, VerifierPipelineDecision::Continue);
            assert!(
                plan.gate
                    .unwrap()
                    .to_string_lossy()
                    .contains("[TARGETED VERIFICATION REQUIRED]")
            );
        });
    }

    #[test]
    fn three_refusals_while_planning_leave_the_reflection_cadence_of_the_executing_batches_after_them_as_it_was()
     {
        run(async {
            use sb_turn::agents::orchestrator_loop_utils::record_step_results_and_check_reflection;
            let cadence = |start: AgentState| -> Vec<bool> {
                let mut state = start;
                let mut reflected = Vec::new();
                for i in 0..10 {
                    state.phase = AgentPhase::Executing;
                    let id = format!("w{i}");
                    let step = record_step_results_and_check_reflection(
                        &state,
                        &[write_of(&id)],
                        &[written(&id)],
                        3.0,
                    )
                    .unwrap();
                    reflected.push(step.should_reflect);
                    state = step.agent_state;
                }
                reflected
            };
            let case = case();
            let mut calls = Vec::new();
            for id in ["p1", "p2", "p3"] {
                let refused = refused_while_planning(&case, id).await;
                calls.push(step(AgentPhase::Planning, id, refused));
            }
            let refused = record(&case, &calls).await;

            let baseline = cadence(create_initial_state("write a note".into()));
            assert_eq!(
                baseline,
                [
                    false, false, true, false, false, true, false, false, true, false
                ]
            );
            assert_eq!(cadence(refused), baseline);
        });
    }

    #[test]
    fn a_refusal_does_not_turn_the_models_done_into_continue_a_write_that_ran_and_failed_still_does()
     {
        run(async {
            use sb_turn::agents::orchestrator_runtime_utils::reflection::decision::{
                ReflectionDecision, validate_reflection_decision,
            };
            let decided = |mut state: AgentState| {
                state.phase = AgentPhase::Reflecting;
                validate_reflection_decision(ReflectionDecision::Done, &state).unwrap()
            };
            let case = case();
            let refused = refused_while_planning(&case, "p1").await;
            let after_refusal = record(
                &case,
                &[
                    step(AgentPhase::Planning, "p1", refused),
                    step(AgentPhase::Executing, "w1", written("w1")),
                ],
            )
            .await;
            let kept = decided(after_refusal);
            assert_eq!(kept.decision, ReflectionDecision::Done);
            assert_eq!(kept.override_reason, None);

            let after_real_failure = record(
                &case,
                &[
                    step(AgentPhase::Executing, "f1", failed_at_run_time("f1")),
                    step(AgentPhase::Executing, "w1", written("w1")),
                ],
            )
            .await;
            assert_eq!(
                decided(after_real_failure).decision,
                ReflectionDecision::Continue
            );
        });
    }

    // A write refused while planning reaches no tracker.

    mod trackers {
        //! `executeAndTrackTools` with trackers that only count.

        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        use sb_contracts::AppError;
        use sb_contracts::agents::agent_state::AgentPhase;
        use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
        use sb_contracts::agents::supervisor::supervisor_types::WorkerRunResult;
        use sb_js::JsString;
        use sb_js::json::Object;
        use sb_kernel::agent_core::engine::phase_write_access::PhaseCallSplit;
        use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
        use sb_turn::agents::orchestrator_loop_shared::{
            ExecuteAndTrackToolsParams, execute_and_track_tools,
        };
        use sb_turn::agents::orchestrator_tool_execution::{
            BatchJournal, Conforming, PlanTracking, Recovering, ToolTrackingParams, Verifying,
            WorkerCollector, track_and_record_tool_results,
        };
        use sb_verify::agents::autonomy::error_recovery::ErrorAnalysis;
        use sb_verify::agents::autonomy::execution_journal::ToolBatch;

        #[derive(Default)]
        pub struct Seen {
            pub planned: Cell<usize>,
            pub planner_errors: Cell<usize>,
            pub verified: Cell<usize>,
            pub conformed: Cell<usize>,
            pub analyzed: Cell<usize>,
            pub emitted: Cell<usize>,
            pub traced: Cell<usize>,
            pub batches: RefCell<Vec<(Vec<ToolCall>, Vec<ToolResult>)>>,
        }

        fn bump(cell: &Cell<usize>) {
            cell.set(cell.get() + 1);
        }

        struct Fake(Rc<Seen>);

        impl PlanTracking for Fake {
            fn track_tool_call(
                &mut self,
                _: &str,
                _: bool,
                _: &Object,
                _: &JsString,
                _: Option<&Object>,
            ) {
                bump(&self.0.planned);
            }
            fn record_error(&mut self, _: JsString) {
                bump(&self.0.planner_errors);
            }
        }
        impl Verifying for Fake {
            fn track(&mut self, _: &str, _: &Object, _: &ToolResult) -> Result<(), AppError> {
                bump(&self.0.verified);
                Ok(())
            }
            fn ingest_worker_result(&mut self, _: &WorkerRunResult) {}
        }
        impl Conforming for Fake {
            fn track_tool_call(
                &mut self,
                _: &str,
                _: &Object,
                _: bool,
                _: &JsString,
                _: Option<&Object>,
            ) -> Result<(), AppError> {
                bump(&self.0.conformed);
                Ok(())
            }
        }
        impl Recovering for Fake {
            fn analyze(
                &mut self,
                _: &str,
                _: &ToolResult,
            ) -> Result<Option<ErrorAnalysis>, AppError> {
                bump(&self.0.analyzed);
                Ok(Some(ErrorAnalysis {
                    has_errors: true,
                    error_count: 1.0,
                    summary: "s".into(),
                    recovery_injection:
                        "\n[ERROR RECOVERY: file_read]\nFix: try an alternative approach.".into(),
                    learned_solutions: None,
                    signature: None,
                }))
            }
        }
        impl BatchJournal for Fake {
            fn record_tool_batch(&mut self, batch: &ToolBatch<'_>) {
                self.0
                    .batches
                    .borrow_mut()
                    .push((batch.tool_calls.to_vec(), batch.tool_results.to_vec()));
            }
        }

        struct Unadvised;
        impl Recovering for Unadvised {
            fn analyze(
                &mut self,
                _: &str,
                _: &ToolResult,
            ) -> Result<Option<ErrorAnalysis>, AppError> {
                Ok(None)
            }
        }

        /// One executing turn of one call with the autonomy bundle's trackers, and error
        /// recovery that gives no advice.
        pub async fn unadvised(
            split: PhaseCallSplit,
            answer: ToolResult,
            phase: AgentPhase,
        ) -> Vec<ToolResult> {
            let session: SessionRef = Rc::new(RefCell::new(Session::default()));
            execute_and_track_tools(ExecuteAndTrackToolsParams {
                chat_id: "chat1".to_owned(),
                response_text: JsString::new(),
                tool_calls: split.runnable.clone(),
                split: Some(split),
                session,
                execute_tool_calls: Box::new(move |_, ran| {
                    let results = ran.iter().map(|_| answer.clone()).collect();
                    Box::pin(std::future::ready(Ok(results)))
                }),
                track: Box::new(move |chat_id, calls, results| {
                    let mut bundle =
                        sb_turn::agents::orchestrator_autonomy_tracker::create_autonomy_bundle(
                            super::tool_turn::bundle_params(),
                        )
                        .unwrap();
                    track_and_record_tool_results(ToolTrackingParams {
                        chat_id,
                        tool_calls: calls,
                        tool_results: results,
                        task_planner: &mut bundle.task_planner,
                        self_verification: &mut bundle.self_verification,
                        strada_conformance: &mut bundle.strada_conformance,
                        error_recovery: &mut Unadvised,
                        execution_journal: &mut bundle.execution_journal,
                        agent_phase: phase,
                        provider_name: "mock",
                        model_id: Some("m"),
                        emit_tool_result: &|_, _, _, _| Ok(()),
                        worker_collector: None,
                        workspace_id: None,
                    })
                }),
            })
            .await
            .unwrap()
        }

        /// One planning turn. The answers the session gets come back in the model's order.
        pub async fn track(
            seen: &Rc<Seen>,
            split: PhaseCallSplit,
            answer: fn(&ToolCall) -> ToolResult,
        ) -> Vec<ToolResult> {
            let session: SessionRef = Rc::new(RefCell::new(Session::default()));
            let fakes = Rc::clone(seen);
            let made = split.as_made.clone();
            let refusals = split.refusals.clone();
            let tool_results = execute_and_track_tools(ExecuteAndTrackToolsParams {
                chat_id: "chat1".to_owned(),
                response_text: JsString::new(),
                tool_calls: split.runnable.clone(),
                split: Some(split),
                session,
                execute_tool_calls: Box::new(move |_, ran| {
                    let results = ran.iter().map(answer).collect();
                    Box::pin(std::future::ready(Ok(results)))
                }),
                track: Box::new(move |chat_id, calls, results| {
                    let mut collector = WorkerCollector::default();
                    let emitted = Rc::clone(&fakes);
                    let emit = move |_: &str,
                                     _: &ToolCall,
                                     _: &ToolResult,
                                     _: Option<
                        &sb_contracts::learning::error_signature::ErrorSignature,
                    >| {
                        bump(&emitted.emitted);
                        Ok(())
                    };
                    let outcome = track_and_record_tool_results(ToolTrackingParams {
                        chat_id,
                        tool_calls: calls,
                        tool_results: results,
                        task_planner: &mut Fake(Rc::clone(&fakes)),
                        self_verification: &mut Fake(Rc::clone(&fakes)),
                        strada_conformance: &mut Fake(Rc::clone(&fakes)),
                        error_recovery: &mut Fake(Rc::clone(&fakes)),
                        execution_journal: &mut Fake(Rc::clone(&fakes)),
                        agent_phase: AgentPhase::Planning,
                        provider_name: "mock",
                        model_id: None,
                        emit_tool_result: &emit,
                        worker_collector: Some(&mut collector),
                        workspace_id: None,
                    });
                    fakes.traced.set(collector.tool_trace.len());
                    outcome
                }),
            })
            .await
            .unwrap();
            let mut ran = tool_results.into_iter();
            made.iter()
                .map(|call| {
                    refusals
                        .iter()
                        .find(|r| r.tool_call_id == call.id)
                        .cloned()
                        .unwrap_or_else(|| ran.next().unwrap())
                })
                .collect()
        }
    }

    #[test]
    fn no_planner_verification_conformance_worker_trace_error_recovery_advice_learning_signal_or_journal_entry()
     {
        run(async {
            let case = case();
            let seen = Rc::new(trackers::Seen::default());
            let made = split(&case.host.orch, &[write_of("p1")], AgentPhase::Planning);
            let results = trackers::track(&seen, made, |_| written("p1")).await;

            assert_eq!(seen.planned.get(), 0);
            assert_eq!(seen.planner_errors.get(), 0);
            assert_eq!(seen.verified.get(), 0);
            assert_eq!(seen.conformed.get(), 0);
            assert_eq!(seen.traced.get(), 0);
            assert_eq!(seen.analyzed.get(), 0);
            assert_eq!(seen.emitted.get(), 0);
            assert!(seen.batches.borrow().is_empty());
            // The model reads the refusal as the gate writes it.
            assert_eq!(
                content(&results[0]),
                phase_write_refusal(AgentPhase::Planning)
            );
        });
    }

    #[test]
    fn a_read_that_ran_and_failed_beside_it_is_tracked_as_before() {
        run(async {
            // A write cannot run while planning, so the call that fails beside it is a read.
            let case = case();
            let seen = Rc::new(trackers::Seen::default());
            let made = split(
                &case.host.orch,
                &[write_of("p1"), read_of("f1")],
                AgentPhase::Planning,
            );
            let results = trackers::track(&seen, made, |tc| {
                failed_at_run_time(&tc.id.as_str().unwrap().to_string_lossy())
            })
            .await;

            assert_eq!(seen.planned.get(), 1);
            assert_eq!(seen.analyzed.get(), 1);
            assert_eq!(seen.emitted.get(), 1);
            assert_eq!(seen.traced.get(), 1);
            assert!(content(&results[1]).contains("[ERROR RECOVERY: file_read]"));
            let batches = seen.batches.borrow();
            assert_eq!(batches.len(), 1);
            assert_eq!(batches[0].0, [read_of("f1")]);
            assert_eq!(batches[0].1, [results[1].clone()]);
        });
    }
}
