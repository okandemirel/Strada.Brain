//! `src/agents/autonomy/verifier-pipeline.test.ts`.

#![allow(clippy::unwrap_used)]

mod review_common;

use review_common::*;
use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_contracts::agents::agent_state::StepResult;
use sb_verify::agents::autonomy::self_verification::VerificationState;
use sb_verify::agents::autonomy::verifier_pipeline::*;

const NOW: f64 = 1_000_000.0;

/// What one `planVerifierPipeline` call of the test file passes.
#[derive(Clone)]
struct Call {
    prompt: &'static str,
    draft: String,
    steps: Vec<StepResult>,
    task: ReviewTask,
    state: VerificationState,
    build_gate: Option<&'static str>,
    conformance_gate: Option<&'static str>,
    chat: String,
    started: f64,
    build_tools: Option<bool>,
}

impl Call {
    fn new(prompt: &'static str, draft: &str, chat: &str) -> Self {
        Self {
            prompt,
            draft: draft.to_owned(),
            steps: Vec::new(),
            task: implementation(),
            state: verification(&[], None, None),
            build_gate: None,
            conformance_gate: None,
            chat: chat.to_owned(),
            started: NOW - 1000.0,
            build_tools: None,
        }
    }

    fn plan(&self) -> VerifierPipelinePlan {
        let mut state = agent_state("Investigate the Unity level issue", self.steps.clone());
        state.iteration = 2.0;
        let build_gate = self.build_gate.map(js);
        let conformance_gate = self.conformance_gate.map(js);
        plan_verifier_pipeline(&VerifierPipelineParams {
            prompt: &js(self.prompt),
            draft: &js(&self.draft),
            state: &state,
            task: &self.task,
            verification_state: &self.state,
            build_verification_gate: build_gate.as_ref(),
            conformance_gate: conformance_gate.as_ref(),
            log_entries: &[],
            chat_id: &self.chat,
            task_started_at_ms: self.started,
            build_tools_available: self.build_tools,
            available_tool_names: None,
            project_path: None,
            tools_root: None,
        })
        .unwrap()
    }
}

fn debugging() -> ReviewTask {
    review_task("debugging", TaskComplexity::Complex, TaskCriticality::High)
}

fn implementation() -> ReviewTask {
    review_task(
        "implementation",
        TaskComplexity::Moderate,
        TaskCriticality::Medium,
    )
}

fn generation() -> ReviewTask {
    review_task(
        "code-generation",
        TaskComplexity::Simple,
        TaskCriticality::Medium,
    )
}

/// Verification state over files that are both pending and touched, with a build still owed.
fn owed(files: &[&str], build_ok: Option<bool>) -> VerificationState {
    VerificationState {
        pending_files: files.iter().map(|&f| f.to_owned()).collect(),
        has_compilable_changes: true,
        ..verification(files, build_ok, None)
    }
}

fn exhausted(files: &[&str]) -> VerificationState {
    VerificationState {
        build_gate_exhausted: true,
        ..owed(files, None)
    }
}

fn ok(tool: &str, summary: &str) -> StepResult {
    step(tool, true, summary, NOW - 300.0)
}

fn bad(tool: &str, summary: &str) -> StepResult {
    step(tool, false, summary, NOW - 300.0)
}

fn gate(plan: &VerifierPipelinePlan) -> String {
    plan.gate
        .as_ref()
        .map(|g| g.to_string_lossy())
        .unwrap_or_default()
}

fn decision(plan: &VerifierPipelinePlan) -> &'static str {
    plan.initial_decision.as_str()
}

fn check<'a>(plan: &'a VerifierPipelinePlan, name: &str) -> Option<&'a VerifierCheck> {
    plan.checks.iter().find(|c| c.name.as_str() == name)
}

fn status(plan: &VerifierPipelinePlan, name: &str) -> &'static str {
    check(plan, name).unwrap().status.as_str()
}

#[test]
fn continues_when_compilable_changes_still_need_clean_verification() {
    let mut call = Call::new("Fix the runtime error", "All fixed.\nDONE", "chat-build");
    call.task = debugging();
    call.state = owed(&["src/runtime/reviewer.ts"], Some(false));
    call.build_gate = Some("[VERIFICATION REQUIRED] Run the relevant verification.");
    let plan = call.plan();

    assert!(!plan.review_required);
    assert_eq!(decision(&plan), "continue");
    assert!(gate(&plan).contains("[VERIFIER PIPELINE]"));
    assert!(gate(&plan).contains("build"));
}

#[test]
fn continues_when_a_failing_path_still_lacks_targeted_verification() {
    let mut call = Call::new(
        "Analyze why the Unity editor crashed",
        "All 100 levels analyzed.\nDONE",
        "chat-repro",
    );
    call.task = debugging();
    call.steps = vec![
        ok("list_directory", "Listed Assets/Resources/Levels"),
        bad("file_read", "Level_031.asset not found"),
    ];
    call.state = verification(&["Assets/Resources/Levels/Level_031.asset"], None, None);
    let plan = call.plan();

    assert!(!plan.review_required);
    assert_eq!(decision(&plan), "continue");
    assert!(gate(&plan).contains("[VERIFIER PIPELINE]"));
    assert!(gate(&plan).contains("targeted-repro"));
}

#[test]
fn approves_honest_terminal_blocker_drafts_without_forcing_another_review_pass() {
    let mut call = Call::new(
        "Fix the broken asset",
        "The asset is missing and the task is blocked until the user restores it.",
        "chat-blocked",
    );
    call.task = debugging();
    call.steps = vec![bad("file_read", "Asset missing")];
    let plan = call.plan();

    assert!(plan.evidence.has_terminal_failure_report);
    assert!(!plan.review_required);
    assert_eq!(decision(&plan), "approve");
}

#[test]
fn approves_bounded_temp_shell_tasks_without_forcing_completion_review() {
    let mut call = Call::new(
        "Temp altında `strada_autonomy_smoke.txt` oluştur, içine `autonomy ok` yaz, sonra dosyayı oku ve sil.",
        "Temp görevini tamamladım.",
        "chat-temp-shell",
    );
    call.task = debugging();
    call.steps = vec![
        ok("list_directory", "Listed Temp"),
        ok("shell_exec", "Touched Temp workspace"),
        ok("glob_search", "Matched strada_autonomy_smoke.txt"),
        ok("file_write", "Wrote Temp/strada_autonomy_smoke.txt"),
        ok("file_read", "Read Temp/strada_autonomy_smoke.txt"),
        ok("file_delete", "Deleted Temp/strada_autonomy_smoke.txt"),
    ];
    call.state = verification(&["Temp/strada_autonomy_smoke.txt"], None, None);
    let plan = call.plan();

    assert!(!plan.review_required);
    assert_eq!(decision(&plan), "approve");
    assert!(plan.summary.contains("No additional verifier review"));
}

#[test]
fn keeps_the_pipeline_open_for_a_draft_that_declares_done_and_leaves_its_own_questions_open() {
    let mut call = Call::new(
        "Fix the runtime issue and keep going until the real issue is verified",
        "Build successful. Strada.Core compatible fixes are complete.

Remaining potential issues:
- ArrowInputSystem may still scan every arrow on input.
- If the freeze continues, inspect Unity Profiler CPU Usage and Call Stack.
DONE",
        "chat-debug-review",
    );
    call.steps = vec![
        ok("file_read", "Read ArrowInputSystem.cs"),
        ok("file_read", "Read GameRenderer.cs"),
    ];
    call.state = verification(&[], Some(true), Some(NOW - 100.0));
    let plan = call.plan();

    assert_eq!(decision(&plan), "continue");
    assert!(!plan.review_required);
    let gate = gate(&plan).to_lowercase();
    assert!(gate.contains("investigations") || gate.contains("unresolved"));
}

#[test]
fn asks_for_a_replan_when_the_same_error_keeps_coming_back() {
    let mut call = Call::new("Fix the build error", "Fixed it.\nDONE", "chat-same-error");
    call.steps = [300.0, 200.0, 100.0]
        .map(|ago| {
            let error = "error CS0103: the name 'Foo' does not exist in the current context";
            step("dotnet_build", false, error, NOW - ago)
        })
        .to_vec();
    call.state = verification(&["Assets/A.cs"], Some(true), Some(NOW - 50.0));
    let plan = call.plan();

    assert_eq!(decision(&plan), "replan");
    assert!(gate(&plan).contains("REPLAN REQUIRED"));
}

#[test]
fn hard_blocks_completion_when_build_tools_are_unavailable_but_verification_debt_is_outstanding() {
    let mut call = Call::new(
        "fix the level editor",
        "I updated the ArrowLevelEditorWindow.cs file to fix the issue.",
        "test-build-tools",
    );
    call.steps = vec![
        ok("file_read", "Read ArrowLevelEditorWindow.cs"),
        ok("file_edit", "Updated ArrowLevelEditorWindow.cs"),
    ];
    call.state = owed(&["Assets/Editor/ArrowLevelEditorWindow.cs"], Some(false));
    call.build_gate = Some("[VERIFICATION REQUIRED] Run build");
    call.build_tools = Some(false);
    let plan = call.plan();

    assert_eq!(status(&plan, "build"), "issues");
    let build_gate = check(&plan, "build").unwrap().gate.as_ref().unwrap();
    assert!(has(build_gate, "VERIFICATION TOOLING UNAVAILABLE"));
    assert_eq!(decision(&plan), "continue");
}

#[test]
fn stays_not_applicable_without_verification_debt_and_lets_an_honest_blocked_report_through() {
    let mut base = Call::new(
        "fix the level editor",
        "Investigated and documented the findings.",
        "test-build-tools-2",
    );
    base.steps = vec![ok("file_read", "Read file")];
    base.build_tools = Some(false);
    assert_eq!(status(&base.plan(), "build"), "not_applicable");

    let mut honest = base.clone();
    honest.draft = "Blocked: the Unity bridge is down, so the compile could not run. The change to Foo.cs remains unverified.".to_owned();
    honest.state = owed(&["Assets/Foo.cs"], Some(false));
    honest.build_gate = Some("[VERIFICATION REQUIRED] Run build");
    let plan = honest.plan();
    assert_eq!(status(&plan, "build"), "issues");
    assert_eq!(check(&plan, "build").unwrap().gate, None);
}

#[test]
fn exposes_buildtoolsavailable_on_the_plan_when_explicitly_set() {
    let mut call = Call::new(
        "fix arrow input",
        "Fixed ArrowInputSystem.cs.\nDONE",
        "test-expose",
    );
    call.steps = vec![
        ok("file_read", "Read ArrowInputSystem.cs"),
        ok("file_edit", "Updated ArrowInputSystem.cs"),
    ];
    call.state = owed(&["Assets/Game/Systems/ArrowInputSystem.cs"], Some(false));
    call.build_tools = Some(false);

    assert_eq!(call.plan().build_tools_available, Some(false));
}

#[test]
fn exposes_buildtoolsavailable_as_undefined_when_not_explicitly_set() {
    let mut call = Call::new("fix runtime issue", "All fixed.\nDONE", "test-default");
    call.state = verification(&["src/utils/helpers.ts"], Some(true), Some(NOW - 200.0));

    assert_eq!(call.plan().build_tools_available, None);
}

#[test]
fn carries_an_unassembled_game_gate_through_to_a_blocking_check() {
    let mut call = Call::new(
        "Build the irrigation module",
        "Every module created and compiling.\nDONE",
        "chat-scene",
    );
    call.task = debugging();
    call.state = verification(
        &["Assets/Modules/IrrigationModule/Scripts/IrrigationModuleConfig.cs"],
        Some(true),
        Some(NOW - 100.0),
    );
    call.conformance_gate = Some(
        "[STRADA GAME NOT ASSEMBLED] This run wrote module code but the project is not a runnable game: no .unity scene was produced.",
    );
    let plan = call.plan();

    assert_ne!(decision(&plan), "complete");
    assert!(gate(&plan).contains("GAME NOT ASSEMBLED"));
    assert!(!gate(&plan).contains("authoritative verification"));
}

#[test]
fn refuses_a_completion_that_walks_past_deliverables_the_task_named() {
    let mut call = Call::new(
        "Continue building the greenhouse.
- Pollen bursts: 0 files. Build them as the brief describes.
- Wilt condition: 0 files. A greenhouse where nothing can wilt is not the brief.
- A PlayMode test that grows a seedling to harvest, and one that lets it wilt.",
        "Done. The wilt condition is implemented and verified.",
        "chat-deliverables",
    );
    call.state = verification(
        &["Assets/Game/Rules/WiltCondition.cs"],
        Some(true),
        Some(NOW - 100.0),
    );
    let plan = call.plan();

    assert_eq!(decision(&plan), "continue");
    assert!(gate(&plan).contains("Pollen bursts"));
    assert!(gate(&plan).contains("PlayMode test"));
    assert!(!gate(&plan).contains("Wilt condition"));
}

const DEBT: &[&str] = &["Assets/Game/Trellis.cs", "Assets/Game/Sprinkler.cs"];

#[test]
fn records_an_exhausted_compile_gate_as_unverified_debt_not_as_a_clean_build() {
    let mut call = Call::new(
        "Implement the greenhouse",
        "Implemented the greenhouse.",
        "chat-exhausted",
    );
    call.state = exhausted(DEBT);
    let plan = call.plan();

    let build = check(&plan, "build").unwrap();
    assert_eq!(build.status.as_str(), "issues");
    assert!(has(&build.summary, "Trellis.cs"));
    assert!(has(&build.summary, "Sprinkler.cs"));
    assert!(!has(&build.summary, "No outstanding"));
}

#[test]
fn unpaid_verification_debt_is_a_gate_asked_twice_then_replanned() {
    reset_no_work_evidence_gates();
    let claim = |draft: &str| {
        let mut call = Call::new("Implement the greenhouse", draft, "chat-debt");
        call.steps = vec![ok("file_write", "Wrote Trellis.cs")];
        call.state = exhausted(DEBT);
        call.plan()
    };
    let first = claim("Implemented the greenhouse. DONE");
    assert_eq!(decision(&first), "continue");
    assert!(gate(&first).contains("VERIFICATION DEBT UNPAID"));

    let mut away = Call::new(
        "Implement the greenhouse",
        "Implemented the greenhouse. DONE",
        "chat-debt-tools-away",
    );
    away.steps = vec![ok("file_write", "Wrote Trellis.cs")];
    away.state = exhausted(&["Assets/Game/Trellis.cs"]);
    away.build_tools = Some(false);
    let away = away.plan();
    assert_eq!(decision(&away), "continue");
    assert!(gate(&away).contains("VERIFICATION DEBT UNPAID"));
    assert!(gate(&first).contains("- Assets/Game/Sprinkler.cs"));
    assert_eq!(
        decision(&claim("Implemented the greenhouse. DONE")),
        "continue"
    );
    assert_eq!(
        decision(&claim("Implemented the greenhouse. DONE")),
        "replan"
    );

    let honest = claim(
        "I could not verify Trellis.cs and Sprinkler.cs: the compile tool failed every time. Stopping, the task is blocked.",
    );
    assert_eq!(decision(&honest), "approve");
    assert!(honest.summary.contains("honest terminal failure report"));
}

mod isterminalfailurereport_reads_the_runs_own_outcome_not_its_vocabulary {
    use super::*;

    fn reads(drafts: &[&str], as_failure: bool) {
        for draft in drafts {
            let read = is_terminal_failure_report(Some(&js(draft)), false).unwrap();
            assert_eq!(read, as_failure, "{draft}");
        }
    }

    #[test]
    fn does_not_read_a_completion_draft_as_a_failure_report() {
        reads(
            &[
                "Done. Implemented WeatherService, TrellisView and the greenhouse loader, and recreated the scarecrow prefab, which had gone missing.",
                "All three systems are implemented and the PlayMode tests pass. I removed a stale reference that caused a compile error.",
                "Wired the pause menu. Nothing is missing now.",
                "The build requires the Input System package, which the project already lists. Shipped the greenhouse loader.",
            ],
            false,
        );
    }

    #[test]
    fn still_recognises_an_honest_blocker() {
        reads(
            &[
                "The asset is missing and the task is blocked until the user restores it.",
                "Unable to run PlayMode: the Unity bridge is down and cannot be restored from here.",
                "The headless compile timed out three times; manual intervention is needed.",
            ],
            true,
        );
    }

    #[test]
    fn does_not_read_incidental_failure_words_in_a_work_report_as_a_failure() {
        reads(
            &[
                "Done — added double jump to PlayerController. Enemies can't pass through walls now.",
                "Wrote the SaveService; a corrupted save file is detected and players are unable to load it.",
                "Created the lock system: a locked door cannot be opened without the key.",
                "Wired the retry so a request that failed is sent again.",
            ],
            false,
        );
    }

    #[test]
    fn still_reads_a_run_level_failure_in_a_work_report_as_a_failure() {
        reads(
            &[
                "I wrote PlayerController.cs but I could not compile it: the Unity bridge is down.",
                "Added the greenhouse loader, but the run is blocked by a missing package.",
                "Created the scene; the PlayMode run timed out twice.",
            ],
            true,
        );
    }

    #[test]
    fn reads_a_negated_success_word_as_the_runs_failure() {
        reads(
            &[
                "I was unable to complete the task.",
                "The crash could not be fixed.",
                "I could not analyze the file.",
                "We couldn't fully resolve the import errors.",
                "I was not able to analyze the file; the run is blocked.",
                "I was unable to finish the fix; the tests never completed.",
                "I was not able to complete the migration.",
                "Added logging, but I was not able to fix the crash.",
                "We were unable to run the suite, so the task is not complete.",
                "Failed to complete the build.",
                "I added logging, but the crash still could not be fixed.",
                "I wasn't able to wire the HUD.",
                "I wasn\u{2019}t able to wire the HUD.",
                "I haven't been able to wire the HUD.",
                "I'm still not able to get the HUD on screen.",
                "**Status**\n\nUnable to complete the HUD wiring.",
                "**Status:** unable to complete the HUD wiring.",
                "## Result\n\nUnable to complete the migration.",
                "- Unable to complete the migration.",
                "The task was not completed.",
                "The task wasn't finished.",
                "The bug is not fixed.",
                "The crash still hasn't been resolved.",
            ],
            true,
        );
    }

    #[test]
    fn does_not_read_a_negation_about_the_game_as_the_runs_failure() {
        reads(
            &[
                "The player couldn't complete level 3 — fixed.",
                "Fixed: the level could not be completed because the exit trigger was missing.",
                "The task could not be completed earlier; it is implemented now.",
                "Created the gate: the level cannot be completed without the key.",
                "No, the level cannot be completed without the key.",
                "Players are unable to complete the tutorial without sound, so I added captions.",
                "Players were not able to pass the second gate, which is now fixed.",
                "Added the hint: the quest is not completed until the lamp is lit.",
                "Fixed the tracker, which never completed a quest that failed to start.",
                "Added captions. Players are\nunable to complete the tutorial without them.",
                "Players weren't able to pass the second gate, which is now fixed.",
                "Added the check: the task is not completed until the player returns.",
                "Fixed it: the bug was not fixed by the earlier patch.",
            ],
            false,
        );
    }

    #[test]
    fn does_not_approve_a_completion_draft_as_an_honest_failure_report() {
        let mut call = Call::new(
            "Implement WeatherService, TrellisView, the greenhouse loader and Pollinators",
            "Done. Implemented WeatherService, TrellisView and the greenhouse loader, and recreated the scarecrow prefab, which had gone missing.",
            "chat-vocab",
        );
        call.state = verification(
            &["Assets/Scripts/WeatherService.cs"],
            Some(true),
            Some(NOW - 500.0),
        );
        let plan = call.plan();

        assert!(!plan.evidence.has_terminal_failure_report);
        assert!(!plan.summary.contains("honest terminal failure report"));
    }
}

mod work_evidence {
    use super::*;

    fn base() -> Call {
        let mut call = Call::new(
            "Implement the greenhouse's IPlaythroughDriver adapter and register it",
            "Implemented and registered the adapter.\nDONE",
            "chat-evidence",
        );
        call.steps = vec![ok("file_read", "Read IrrigationModuleConfig.cs")];
        call
    }

    #[test]
    fn a_code_generation_task_that_changed_nothing_is_continued_and_replanned_on_the_third_claim() {
        reset_no_work_evidence_gates();
        let call = base();
        let plan = call.plan();
        assert_eq!(decision(&plan), "continue");
        assert!(gate(&plan).contains("NO WORK EVIDENCE"));
        assert!(gate(&plan).contains("1 tool call(s), 1 of them reads"));
        assert_eq!(decision(&call.plan()), "continue");
        let third = call.plan();
        assert_eq!(decision(&third), "replan");
        assert!(third.summary.contains("3 times with no change made"));
    }

    #[test]
    fn a_plain_failure_report_is_still_honoured_when_the_trace_holds_the_attempt_it_names() {
        reset_no_work_evidence_gates();
        let mut call = base();
        call.draft = "I could not implement it: the module's asmdef cannot be edited headlessly, the file_edit failed. Stopping.".to_owned();
        call.steps = vec![
            ok("file_read", "Read the asmdef"),
            bad("file_edit", "EACCES: the asmdef is locked"),
        ];
        let plan = call.plan();
        assert_eq!(decision(&plan), "approve");
        assert!(!gate(&plan).contains("NO WORK EVIDENCE"));
        assert!(!gate(&plan).contains("FAILURE WITHOUT AN ATTEMPT"));
    }

    #[test]
    fn a_failure_report_with_no_attempt_behind_it_is_asked_to_try_once_then_stands() {
        reset_no_work_evidence_gates();
        let mut call = base();
        call.draft = "I could not implement it: the file_edit failed. Stopping.".to_owned();
        let first = call.plan();
        assert_eq!(decision(&first), "continue");
        assert!(gate(&first).contains("FAILURE WITHOUT AN ATTEMPT"));
        assert!(gate(&first).contains("1 tool call(s)"));
        let second = call.plan();
        assert_eq!(decision(&second), "approve");
        assert!(second.summary.contains("honest terminal failure report"));
    }

    #[test]
    fn an_analysis_task_may_end_without_a_change() {
        let mut call = base();
        call.task = review_task("analysis", TaskComplexity::Simple, TaskCriticality::Low);
        call.prompt = "Count the unused materials and report";
        call.draft = "Counted the unused materials and listed each one.".to_owned();
        assert!(!gate(&call.plan()).contains("NO WORK EVIDENCE"));
    }

    #[test]
    fn one_mutation_is_evidence() {
        let mut call = base();
        call.steps = vec![ok("file_write", "Wrote GreenhousePlaythroughAdapter.cs")];
        call.state = verification(&["Assets/GreenhousePlaythroughAdapter.cs"], None, None);
        assert!(!gate(&call.plan()).contains("NO WORK EVIDENCE"));
    }
}

mod a_completion_claim_needs_work_behind_it_at_every_door {
    use super::*;

    fn ask(prompt: &'static str, draft: &str, chat: &str) -> VerifierPipelinePlan {
        let mut call = Call::new(prompt, draft, chat);
        call.task = generation();
        call.started = 1_700_000_000_000.0;
        call.plan()
    }

    const SCORING: &str = "Implement scoring and win conditions.";

    #[test]
    fn refuses_a_completion_with_no_step_of_any_kind() {
        for (i, draft) in ["Implemented successfully.", "Done.", "Scoring works now."]
            .iter()
            .enumerate()
        {
            let plan = ask(SCORING, draft, &format!("chat-ae1-{i}"));
            assert_eq!(decision(&plan), "continue", "{draft}");
            assert!(gate(&plan).contains("[VERIFIER PIPELINE]"), "{draft}");
            assert!(
                plan.summary
                    .contains("no change made and no verification run"),
                "{draft}"
            );
        }
    }

    #[test]
    fn does_not_hold_back_the_answer_to_a_question_that_asked_for_no_change() {
        let plan = ask(
            "Read the PlayerController file and tell me what it extends",
            "It extends MonoBehaviour.",
            "chat-ae1-question",
        );
        assert_eq!(decision(&plan), "approve");
        let factual = ask(
            "When was PlayerController created?",
            "It was created in 2020.",
            "chat-ae1-factual",
        );
        assert_eq!(decision(&factual), "approve");
    }

    #[test]
    fn still_honours_an_honest_terminal_failure_report() {
        let draft = "BLOCKED: I could not do this. The project has no scoring system to extend and the tool that would create one was not offered in this run.";
        let first = ask(SCORING, draft, "chat-ae1");
        assert_eq!(decision(&first), "continue");
        assert!(first.summary.contains("no attempt"));
        let second = ask(SCORING, draft, "chat-ae1");
        assert_eq!(decision(&second), "approve");
        assert!(second.summary.contains("honest terminal failure report"));
    }
}

mod a_repair_ends_the_streak {
    use super::*;

    fn failure(n: f64) -> StepResult {
        step(
            "unity_compile_status",
            false,
            "error CS0101: the namespace already contains a definition",
            1_000.0 + n,
        )
    }

    fn plan_for(steps: Vec<StepResult>) -> VerifierPipelinePlan {
        let mut call = Call::new(
            "Fix the duplicate definition",
            "Fixed the duplicate definition and the project compiles.\nDONE",
            "chat-ae7",
        );
        call.task = debugging();
        call.steps = steps;
        call.state = verification(&["Assets/Rules.cs"], Some(true), Some(NOW));
        call.plan()
    }

    #[test]
    fn does_not_demand_a_replan_after_the_error_was_repaired_and_the_repair_verified() {
        let plan = plan_for(vec![
            failure(1.0),
            failure(2.0),
            failure(3.0),
            step("file_write", true, "wrote Assets/Rules.cs", 2_000.0),
            step(
                "unity_compile_status",
                true,
                "compile succeeded, 0 errors",
                2_100.0,
            ),
        ]);
        assert_ne!(decision(&plan), "replan");
        assert!(check(&plan, "same-error-repeat").is_none());
    }

    #[test]
    fn still_demands_one_while_the_same_error_is_all_that_has_happened() {
        let plan = plan_for(vec![failure(1.0), failure(2.0), failure(3.0)]);
        assert_eq!(decision(&plan), "replan");
        assert!(gate(&plan).contains("REPEATED ERROR DETECTED"));
        let with_read = plan_for(vec![
            failure(1.0),
            step("file_read", true, "read Assets/Rules.cs", 1_500.0),
            failure(2.0),
            failure(3.0),
        ]);
        assert_eq!(decision(&with_read), "replan");
    }
}
