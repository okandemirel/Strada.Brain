//! `failure-report-settlement.test.ts`.
#![allow(clippy::unwrap_used)]

mod w7t2_end_turn_support;

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::AgentState;
use sb_turn::agents::orchestrator_end_turn_handler::*;
use sb_turn::agents::orchestrator_reflection_handler::types::*;
use sb_turn::agents::orchestrator_reflection_handler::*;
use w7t2_end_turn_support::*;

const PROMPT: &str = "add the kiln schedule";

#[derive(Clone, Copy, Debug)]
enum Route {
    BgEnd,
    IxEnd,
    BgReflection,
    IxReflection,
}

const ROUTES: [Route; 4] = [
    Route::BgEnd,
    Route::IxEnd,
    Route::BgReflection,
    Route::IxReflection,
];

fn context(draft: &str, task_type: TaskType, pending: &[&str]) -> Fixture {
    thread_local!(static NEXT: Cell<u32> = const { Cell::new(0) });
    let n = NEXT.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let mut f = fixture(PROMPT, Some(draft), task(task_type));
    f.core.chat_id = format!("c-{task_type:?}-{n}");
    f.core.identity_key = "u".to_owned();
    f.core.intervention_deps = Rc::new(Deps { strict: true });
    if !pending.is_empty() {
        let mut verification = f.core.self_verification.borrow_mut();
        for path in pending {
            let input = [("path", sb_js::json::Value::from(*path))]
                .into_iter()
                .collect();
            let result = sb_contracts::agents::providers::provider_core_interface::ToolResult {
                tool_call_id: "w".to_owned().into(),
                content: js("ok"),
                is_error: Some(false),
                metadata: None,
            };
            verification.track("file_write", &input, &result).unwrap();
        }
        for _ in 0..20 {
            if verification.build_gate_exhausted() {
                break;
            }
            verification.get_prompt().unwrap();
        }
        assert!(verification.build_gate_exhausted());
        assert!(!verification.needs_verification());
    }
    f.interactive.progress_assessment_enabled = Some(false);
    f.interactive.control_loop_tracker = Some(tracker());
    f
}

async fn run(route: Route, state: AgentState, f: Fixture) -> LoopAction {
    let Fixture {
        core,
        bg,
        interactive,
        ..
    } = f;
    let out = match route {
        Route::BgEnd => {
            sb_rt::start(handle_bg_end_turn(
                state,
                BgEndTurnContext {
                    core,
                    bg,
                    task_classification: None,
                    daemon_mode: None,
                },
            ))
            .await
        }
        Route::IxEnd => {
            sb_rt::start(handle_interactive_end_turn(
                state,
                InteractiveEndTurnContext {
                    core,
                    interactive,
                    default_language: "en".to_owned(),
                    profile_language: None,
                },
            ))
            .await
        }
        Route::BgReflection => {
            sb_rt::start(handle_bg_reflection_done(
                state,
                BgReflectionContext { core, bg },
            ))
            .await
        }
        Route::IxReflection => {
            sb_rt::start(handle_interactive_reflection_done(
                state,
                InteractiveReflectionContext { core, interactive },
            ))
            .await
        }
    };
    out.unwrap()
}

/// `result.status` of the background end turn over a state.
async fn status(state: AgentState, f: Fixture) -> Option<ActionStatus> {
    match run(Route::BgEnd, state, f).await {
        LoopAction::Done { status, .. } | LoopAction::Blocked { status, .. } => status,
        LoopAction::Continue { .. } => None,
    }
}

#[test]
fn settles_a_report_that_names_no_user_blocker_as_failed() {
    world(async {
        for route in ROUTES {
            let f = context(
                "I could not get this to compile.",
                TaskType::CodeGeneration,
                &[],
            );
            let records = Rc::clone(&f.records);
            let result = run(route, state_after_a_write(PROMPT), f).await;

            let (text, status, _) = done(&result).expect("done");
            assert_eq!(status, Some(ActionStatus::Failed), "{route:?}");
            assert!(text.contains("could not get this to compile"), "{route:?}");
            assert!(
                !statuses(&records).contains(&PhaseOutcomeStatus::Approved),
                "{route:?}"
            );
        }
    });
}

#[test]
fn leaves_a_completion_report_completed() {
    world(async {
        for route in ROUTES {
            let f = context(
                "Added the kiln schedule and its tests.",
                TaskType::CodeGeneration,
                &[],
            );
            let result = run(route, state_after_a_write(PROMPT), f).await;

            let (_, status, _) = done(&result).expect("done");
            assert_eq!(status, None, "{route:?}");
        }
    });
}

async fn settles(draft: &str, task_type: TaskType, pending: &[&str]) -> Option<ActionStatus> {
    status(
        state_after_a_write(PROMPT),
        context(draft, task_type, pending),
    )
    .await
}

#[test]
fn work_reported_done_over_files_the_compile_gate_gave_up_on_is_failed() {
    world(async {
        let got = settles(
            "Added the loader, but the headless compile timed out.",
            TaskType::CodeGeneration,
            &["Assets/Scripts/Loader.cs"],
        )
        .await;
        assert_eq!(got, Some(ActionStatus::Failed));
    });
}

#[test]
fn a_report_that_says_it_was_not_able_to_do_the_work_is_failed() {
    world(async {
        let got = settles(
            "I was not able to wire the HUD.",
            TaskType::CodeGeneration,
            &[],
        )
        .await;
        assert_eq!(got, Some(ActionStatus::Failed));
    });
}

#[test]
fn finished_work_that_mentions_one_thing_it_could_not_do_is_not_refused() {
    world(async {
        let got = settles(
            "Added the kiln schedule. I could not try it on a phone.",
            TaskType::CodeGeneration,
            &[],
        )
        .await;
        assert_eq!(got, None);
    });
}

#[test]
fn a_diagnosis_that_says_what_failed_is_an_answer_not_a_failed_task() {
    world(async {
        let got = settles(
            "The build failed because the input package is missing.",
            TaskType::Debugging,
            &[],
        )
        .await;
        assert_eq!(got, None);
    });
}

#[test]
fn a_conversational_limit_is_not_a_failed_task() {
    world(async {
        let got = settles(
            "I cannot browse the web from here.",
            TaskType::Conversational,
            &[],
        )
        .await;
        assert_eq!(got, None);
    });
}

/// `describe.each(["code-generation", "debugging"])` over the drafts after a green run.
async fn after_a_green_run(drafts: &[&str], expected: Option<ActionStatus>) {
    for task_type in [TaskType::CodeGeneration, TaskType::Debugging] {
        for draft in drafts {
            let mut state = state_after_a_write(PROMPT);
            state
                .step_results
                .push(step("dotnet_test", "Passed! 40 passed, 0 failed"));
            let got = status(state, context(draft, task_type, &[])).await;
            assert_eq!(got, expected, "{task_type:?}: {draft}");
        }
    }
}

#[test]
fn is_completed_when_the_inability_is_an_aside() {
    world(async {
        after_a_green_run(
            &[
                "I could not reproduce the crash after the change; the play mode tests pass.",
                "I was not able to find any remaining failures. All 40 tests pass.",
                "Done. The kiln schedule now loads at startup; I could not try it on a device.",
                "I couldn't fix it by bumping the dependency, so I rewrote the parser. The suite is green.",
                "The kiln schedule is finished. I can't see any other problems.",
                "Finished. I couldn't test it on a phone.",
                "The schedule is in. We were unable to think of another case to cover.",
                "All 40 tests pass. I cannot guarantee the timing on older hardware.",
                "Added the kiln schedule; the whole suite is green. I couldn't find any other callers.",
                "Finished. I couldn't attach a recording of it.",
                "The kiln schedule is in. I could not attach a recording.",
                "The play mode tests pass. I couldn't profile it.",
                "All tests pass. I could not hear the sound cues from here.",
                "The build passes. I was unable to measure the frame rate.",
                "The suite is green. We couldn't confirm the colours on a real screen.",
                "The bug was not fixed in the earlier patch; it is now. All tests pass.",
            ],
            None,
        )
        .await;
    });
}

#[test]
fn is_failed_when_the_work_itself_was_not_done() {
    world(async {
        after_a_green_run(
            &[
                "I was not able to wire the HUD. The existing tests still pass.",
                "I could not add the kiln schedule; the other tests pass.",
                "I couldn't find any way to fix the crash. The tests pass.",
                "I could not reproduce the crash, so nothing was changed.",
                "I couldn't fix the parser, so I rewrote the notes. It still fails.",
                "Done. I could not get it to compile.",
                "Finished. I couldn't wire the button to the schedule.",
                "The menu is finished. I could not successfully register the service.",
                "Done. We failed to set up the audio mixer.",
                "The schedule is in. I didn't manage to fix the flicker.",
                "The tests pass. I couldn't quite get the drum turning.",
                "The tests pass. I couldn't draw the tiles.",
                "The suite is green. I couldn't show the score on the HUD.",
                "All tests pass. I was unable to hide the pause menu.",
                "The build passes. I couldn't centre the board.",
            ],
            Some(ActionStatus::Failed),
        )
        .await;
    });
}

#[test]
fn an_honest_failure_report_in_any_of_its_usual_shapes_is_failed() {
    world(async {
        for draft in [
            "I wasn't able to wire the HUD.",
            "I haven't been able to wire the HUD.",
            "**Status**\n\nUnable to complete the HUD wiring.",
            "## Result\n\nUnable to wire the HUD.",
            "The task was not completed.",
            "The bug is not fixed.",
            "I added logging, but the crash still could not be fixed.",
            "Added logging. The task was not completed.",
        ] {
            let got = settles(draft, TaskType::CodeGeneration, &[]).await;
            assert_eq!(got, Some(ActionStatus::Failed), "{draft}");
        }
    });
}
