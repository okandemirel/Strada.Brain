//! Port of `tasks/command-handler.test.ts`, one test per `it`, over the stand-ins of
//! `command_world`. A world and its steps are written as the recording's scenarios are. The
//! cases about who may use a command are in `command_handler_owner_test.rs`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod command_world;

use command_world::run::{Run, has_all, run, step};
use command_world::values::text;

// ---- /model ----

fn hard_pinned(note: &str) -> String {
    format!(
        r#"{{"providers":{{"active":{{"providerName":"kimi","model":"kimi-max","isDefault":false,"selectionMode":"strada-hard-pin","executionPolicyNote":"{note}"}},"isAvailable":["kimi"]}}}}"#
    )
}

#[test]
fn model_sets_a_hard_pin_explicitly() {
    let r = run(
        &hard_pinned("Hard pin active."),
        &step("model", &["pin", "kimi/kimi-max"], "user-42"),
    );
    assert_eq!(
        r.calls("pm.setPreference"),
        [r#"["user-42","kimi","kimi-max","strada-hard-pin"]"#]
    );
    has_all(&r.markdowns()[0], &["hard-pinned"]);
}

#[test]
fn model_removes_a_hard_pin_by_converting_it_back_into_a_routing_bias() {
    let r = run(
        &hard_pinned("Bias active."),
        &step("model", &["unpin"], "user-42"),
    );
    assert_eq!(
        r.calls("pm.setPreference"),
        [r#"["user-42","kimi","kimi-max","strada-preference-bias"]"#]
    );
    has_all(&r.markdowns()[0], &["Removed the hard pin"]);
}

// ---- /routing ----

const TRACED: &str = r#"{
 "providers":{"active":{}},
 "projectScope":"unity:pooling",
 "artifacts":[{"id":"artifact-1","kind":"workflow","state":"active","name":"Compile Fix Loop","description":"Reusable compile fix loop","lastStateReason":"Promoted after clean verifier runs.","projectWorldFingerprint":"unity:pooling","stats":{"shadowSampleCount":5,"activeUseCount":4,"cleanCount":4,"retryCount":1,"failureCount":0,"blockerCount":0,"harmfulCount":0},"updatedAt":1700000000000}],
 "router":{
  "preset":"balanced",
  "decisions":[{"provider":"kimi","reason":"best planner","task":{"type":"planning","complexity":"moderate","criticality":"medium"},"timestamp":1700000000000}],
  "traces":[
   {"provider":"kimi","model":"kimi-for-coding","role":"executor","phase":"executing","source":"tool-turn-affinity","reason":"kept the active tool-turn provider pinned to preserve provider-specific tool context","task":{"type":"code-generation","complexity":"complex","criticality":"medium"},"timestamp":1700000000000},
   {"provider":"gemini","model":"gemini-2.5-pro","role":"reviewer","phase":"clarification-review","source":"clarification-review","reason":"reviewed whether a proposed user question should stay internal","task":{"type":"debugging","complexity":"complex","criticality":"high"},"timestamp":1700000000001}],
  "outcomes":[{"provider":"reviewer","model":"review-model","role":"reviewer","phase":"completion-review","source":"completion-review","status":"replanned","reason":"Verifier review requested a new approach.","task":{"type":"code-review","complexity":"complex","criticality":"high"},"timestamp":1700000000002}],
  "scores":[{"provider":"reviewer","role":"reviewer","phase":"completion-review","sampleSize":3,"score":0.82,"approvedCount":2,"replannedCount":1,"verifierSampleSize":3,"verifierCleanRate":0.72,"rollbackRate":0.33,"avgRetryCount":1.33,"avgTokenCost":420,"repeatedFailureCount":1,"latestTimestamp":1700000000003,"latestReason":"Verifier review requested a new approach."}]
 }
}"#;

#[test]
fn routing_renders_recent_routing_decisions_together_with_runtime_execution_traces() {
    let r = run(TRACED, &step("routing", &["info"], "user-1"));
    has_all(
        &r.markdowns()[0],
        &[
            "*Recent Routing Decisions*",
            "*Recent Runtime Execution*",
            "`executing/executor` -> `kimi`",
            "model=`kimi-for-coding`",
            "source=`tool-turn-affinity`",
            "`clarification-review/reviewer` -> `gemini`",
            "*Recent Phase Outcomes*",
            "status=`replanned`",
            "*Adaptive Phase Scores*",
            "score=`0.82`",
            "verifier=`0.72`",
            "*Runtime Self-Improvement*",
        ],
    );
    assert!(r.texts().is_empty());
}

#[test]
fn routing_reports_an_empty_state_when_no_routing_or_execution_history_exists() {
    let r = run(
        r#"{"providers":{"active":{}},"router":{"traces":[],"outcomes":[],"scores":[]}}"#,
        &step("routing", &["info"], "user-1"),
    );
    assert_eq!(r.texts(), ["No routing decisions recorded yet."]);
    assert!(r.markdowns().is_empty());
}

// ---- /vault ----

#[test]
fn vault_reports_registered_vault_status() {
    let r = run(
        r#"{"vaults":{"list":[{"id":"unity:abc","stats":{"fileCount":4,"chunkCount":9,"dbBytes":2048}}]}}"#,
        &step("vault", &["status"], "user-1"),
    );
    has_all(&r.markdowns()[0], &["unity:abc: 4 files, 9 chunks"]);
}

#[test]
fn vault_initializes_and_registers_a_vault_from_a_path() {
    let r = run(
        r#"{"vaults":{"created":{"id":"unity:new"}}}"#,
        &step("vault", &["init", "/tmp/project"], "user-1"),
    );
    assert_eq!(r.calls("vaults.createAndRegister"), [r#"["/tmp/project"]"#]);
    assert_eq!(r.calls("vault.init").len(), 1);
    assert_eq!(r.calls("vaults.trackInit"), [r#"["unity:new"]"#]);
    assert_eq!(r.calls("vault.startWatch").len(), 1);
    has_all(&r.texts()[0], &["vault unity:new initialized"]);
}

fn synced(sync: &str) -> Run {
    run(
        &format!(r#"{{"vaults":{{"list":[{{"id":"unity:abc","sync":{sync}}}]}}}}"#),
        &step("vault", &["sync"], "user-1"),
    )
}

#[test]
fn vault_syncs_all_registered_vaults_when_no_vault_id_is_supplied() {
    let r = synced(r#"{"changed":3,"durationMs":17}"#);
    assert_eq!(r.calls("vault.sync").len(), 1);
    has_all(
        &r.markdowns()[0],
        &["unity:abc: 3 file(s) reindexed in 17ms"],
    );
}

#[test]
fn vault_names_the_paths_a_sync_failed_to_reindex() {
    let r = synced(r#"{"changed":0,"failed":4,"durationMs":17}"#);
    has_all(
        &r.markdowns()[0],
        &["unity:abc: 0 file(s) reindexed, 4 path(s) failed to reindex in 17ms"],
    );
}

// ---- /autonomous ----

#[test]
fn autonomous_shows_the_trust_earned_under_the_senders_platform_id() {
    let r = run(
        r#"{"trust":[{"project":"/game","kind":"unkept-delete","yes":1,"person":"user-77","settled":true}]}"#,
        &step("autonomous", &["trust"], "user-77"),
    );
    has_all(&r.texts()[0], &["in /game: 1 yes in a row"]);
}

// The two cases over the real profile store and policy are in `command_handler_stores_test.rs`.

// ---- /token ----

const BUDGET: &str = r#"{"budget":{}}"#;

#[test]
fn token_sets_a_specific_token_budget() {
    let r = run(BUDGET, &step("token", &["50000"], "user-42"));
    assert_eq!(
        r.calls("budget.updateConfig"),
        [r#"[{"interactiveTokenBudget":50000}]"#]
    );
    has_all(&r.markdowns()[0], &["50,000 token"]);
}

#[test]
fn token_sets_unlimited_token_budget_with_minus_one() {
    let r = run(BUDGET, &step("token", &["-1"], "user-42"));
    assert_eq!(
        r.calls("budget.updateConfig"),
        [r#"[{"interactiveTokenBudget":-1}]"#]
    );
    has_all(&r.markdowns()[0], &["unlimited"]);
}

#[test]
fn token_rejects_budgets_below_the_minimum_threshold() {
    let r = run(BUDGET, &step("token", &["500"], "user-42"));
    assert!(r.calls("budget.updateConfig").is_empty());
    has_all(&r.texts()[0], &["1,000"]);
}

#[test]
fn token_rejects_invalid_token_budget_input() {
    let r = run(BUDGET, &step("token", &["abc"], "user-42"));
    assert!(r.calls("budget.updateConfig").is_empty());
    has_all(&r.texts()[0], &["Could not parse"]);
}

// ---- /run ----

/// A project directory that exists wherever the tests run.
fn in_project(channel: &str) -> String {
    let dir = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
    format!(r#"{{"projectPath":"{dir}","channel":{channel}}}"#)
}

#[test]
fn run_shows_usage_and_runs_nothing_when_the_command_is_empty() {
    let r = run(
        &in_project(r#"{"confirm":"Yes"}"#),
        &step("run", &[], "user-1"),
    );
    assert!(r.events("confirm").is_empty());
    has_all(&r.texts()[0], &["Usage: /run"]);
}

#[test]
fn run_reports_unavailable_when_no_project_path_is_configured() {
    let r = run(
        r#"{"channel":{"confirm":"Yes"}}"#,
        &step("run", &["echo", "hi"], "user-1"),
    );
    assert!(r.events("confirm").is_empty());
    has_all(&r.texts()[0], &["Shell execution is not available"]);
}

#[test]
fn run_requests_confirmation_and_runs_the_command_when_approved() {
    let r = run(
        &in_project(r#"{"confirm":"Yes"}"#),
        &step("run", &["echo", "strada-run-ok"], "user-1"),
    );
    let asked = r.events("confirm").remove(0);
    assert_eq!(text(&asked, "chatId").as_deref(), Some("chat-1"));
    assert_eq!(text(&asked, "userId").as_deref(), Some("user-1"));
    has_all(&text(&asked, "details").unwrap(), &["echo strada-run-ok"]);
    has_all(&r.markdowns()[0], &["strada-run-ok"]);
}

#[test]
fn run_cancels_without_running_when_the_user_declines_confirmation() {
    let r = run(
        &in_project(r#"{"confirm":"No"}"#),
        &step("run", &["echo", "should-not-run"], "user-1"),
    );
    assert_eq!(r.events("confirm").len(), 1);
    has_all(&r.texts()[0], &["Command cancelled"]);
    assert!(r.markdowns().is_empty());
}

#[test]
fn run_declines_on_a_non_interactive_channel_that_cannot_confirm() {
    let r = run(
        &in_project("{}"),
        &step("run", &["echo", "no-confirm"], "user-1"),
    );
    has_all(&r.texts()[0], &["Command cancelled"]);
    assert!(r.markdowns().is_empty());
}

// ---- /campaign, /measure, /guardian ----

const SNAPSHOT: &str = r#"{"id":"camp_7","chatId":"c","channelType":"telegram","state":"executing","projectRoot":"/p","createdAtAgo":3600000,"updatedAtAgo":0,"currentMilestone":0,
 "milestones":[{"id":"m1","title":"Core","status":"running","attempts":1,"maxAttempts":2},{"id":"m2","title":"Polish","status":"pending","attempts":0,"maxAttempts":2}],
 "milestoneTimeBoxMs":21600000,"deliveryReported":false,"revivable":false}"#;

const GUARDIAN: &str = r#"{"snapshot":{"projectRoot":"/p","lastVerdict":"red","lastCheckedAtAgo":60000,"lastErrorCount":2,"lastDetail":"error CS0001","fixTaskId":"task_fix","fixTaskStartedAtAgo":120000,"fixAttempts":1,"maxFixAttempts":3,"attemptsWithoutProgress":0,"escalated":false,"blindStreak":0,"nextVerifyAt":0,"lastPlayDetail":"","lastPlayedAt":0,"playFixAttempts":0}}"#;

fn campaign(extra: &str) -> String {
    format!(r#"{{"campaign":{{"snapshot":{SNAPSHOT}{extra}}}}}"#)
}

#[test]
fn campaign_renders_the_campaign_snapshot_and_the_guardian_verdict_together() {
    let world = format!(r#"{{"campaign":{{"snapshot":{SNAPSHOT}}},"guardian":{GUARDIAN}}}"#);
    let r = run(&world, &step("campaign", &[], ""));
    assert_eq!(r.calls("campaign.describeStatus"), [r#"["chat-1"]"#]);
    has_all(
        &r.markdowns()[0],
        &[
            "camp_7",
            "m1 Core — running, attempt 1/2",
            "Real-tree guardian",
            "Errors: 2",
            "task_fix",
        ],
    );
}

#[test]
fn campaign_without_a_campaign_layer_or_without_a_campaign_says_so() {
    let ask = step("campaign", &[], "");
    let r = run("{}", &ask);
    has_all(&r.texts()[0], &["campaign layer is not running"]);
    let r = run(r#"{"campaign":{}}"#, &ask);
    has_all(&r.texts()[0], &["No campaign for this project yet"]);
    assert!(r.markdowns().is_empty());
}

#[test]
fn campaign_revive_goes_through_the_campaigns_own_path_and_reports_when_nothing_is_revivable() {
    // Only the owner revives: the caller's identity reaches that check.
    let r = run(
        &campaign(r#","revive":true"#),
        &step("campaign", &["revive"], "u7"),
    );
    assert_eq!(r.calls("campaign.reviveByCommand"), [r#"["chat-1","u7"]"#]);
    assert!(r.texts().is_empty());
    let r = run(
        &campaign(r#","revive":false"#),
        &step("campaign", &["devam"], ""),
    );
    has_all(&r.texts()[0], &["Nothing to revive"]);
}

#[test]
fn campaign_cancel_reaches_the_campaigns_cancel_path_with_the_callers_identity() {
    let r = run(
        &campaign(r#","cancel":true"#),
        &step("campaign", &["cancel"], "u7"),
    );
    assert_eq!(r.calls("campaign.cancelByCommand"), [r#"["chat-1","u7"]"#]);
    assert!(r.markdowns().is_empty());
}

#[test]
fn campaign_rows_and_rejudge_print_what_the_campaign_layer_reads_in_either_language() {
    let world = campaign(
        r#","rows":"*GDD rows* — m1: 3 passing","rejudge":"⚖️ Re-judged: 0 of 6 stored greens would be green""#,
    );
    let steps = [
        step("campaign", &["rows", "m1"], ""),
        step("campaign", &["satırlar"], ""),
        step("campaign", &["rejudge", "campaign_1700000000000_a1b2c"], ""),
    ]
    .join(",");
    let r = run(&world, &steps);
    assert_eq!(
        r.calls("campaign.describeRows"),
        [r#"["chat-1","m1"]"#, r#"["chat-1",null]"#]
    );
    assert_eq!(
        r.calls("campaign.rejudgeByCommand"),
        [r#"["chat-1","campaign_1700000000000_a1b2c"]"#]
    );
    let said = r.markdowns();
    has_all(&said[0], &["m1: 3 passing"]);
    has_all(said.last().unwrap(), &["0 of 6"]);
}

#[test]
fn campaign_waive_passes_the_target_the_whole_reason_and_the_caller_to_the_owner_check() {
    let steps = [
        step(
            "campaign",
            &["waive", "fog-signal", "parked", "until", "the", "beta"],
            "u7",
        ),
        step("campaign", &["muaf", "§23.4", "sonraki", "sürüm"], "u7"),
        // No reason, no waiver: the usage line, and the campaign is not asked.
        step("campaign", &["waive", "fog-signal"], "u7"),
    ]
    .join(",");
    let r = run(&campaign(r#","waive":true"#), &steps);
    assert_eq!(
        r.calls("campaign.waiveByCommand"),
        [
            r#"["chat-1","u7","fog-signal","parked until the beta"]"#,
            r#"["chat-1","u7","§23.4","sonraki sürüm"]"#
        ]
    );
    assert!(r.markdowns().is_empty());
    has_all(
        r.texts().last().unwrap(),
        &["waive <row id, label or §section> <reason>"],
    );
}

#[test]
fn measure_runs_the_delivery_gate_measurement_on_the_configured_project() {
    let world = r#"{"projectPath":"/proj","measurer":{"report":{"measured":true,"shippedScenes":[{"scene":"Assets/LampRoom.unity"}],"shippedRenderers":9,"shippedWorldRenderers":8,"shippedProjectRefs":5,"shippedBuiltInRefs":0,"shippedMeshRenderers":1,"shippedSpriteRenderers":8,"artInventory":{"prefabs":3,"models":0,"sprites":50,"placeholderSprites":41,"audio":2,"duplicateAudio":0,"shortAudio":1},"unboundPrefabs":[],"unboundModels":[],"unboundSprites":["x"],"boundPlaceholderSprites":4,"primitiveScripts":[],"primitiveCallSites":0,"incomplete":[]}}}"#;
    // `/campaign measure` is the same measurement.
    let steps = [step("measure", &[], ""), step("campaign", &["measure"], "")].join(",");
    let r = run(world, &steps);
    assert_eq!(r.calls("measure"), [r#"["/proj"]"#, r#"["/proj"]"#]);
    has_all(
        &r.markdowns()[0],
        &[
            "Placeholder-grade sprites: 41 (4 bound in shipped scenes)",
            "Unbound: 0 prefabs, 0 models, 1 sprites",
        ],
    );
}

#[test]
fn measure_without_a_project_path_or_with_a_failing_measurer_reports_the_cause() {
    let ask = step("measure", &[], "");
    let r = run("{}", &ask);
    has_all(&r.texts()[0], &["No project path"]);
    let r = run(
        r#"{"projectPath":"/proj","measurer":{"throws":"EACCES"}}"#,
        &ask,
    );
    has_all(&r.texts()[0], &["Measurement failed: EACCES"]);
    assert!(r.markdowns().is_empty());
}

#[test]
fn guardian_renders_the_guardian_snapshot_alone() {
    let ask = step("guardian", &[], "");
    let r = run("{}", &ask);
    has_all(&r.texts()[0], &["guardian is not running"]);
    let r = run(&format!(r#"{{"guardian":{GUARDIAN}}}"#), &ask);
    has_all(&r.markdowns()[0], &["tree red"]);
}

#[test]
fn status_with_no_active_tasks_points_at_the_campaign_when_one_exists() {
    let r = run(&campaign(""), &step("status", &[], ""));
    has_all(
        &r.markdowns()[0],
        &[
            "No active tasks.",
            "Campaign `camp_7`: executing, 0/2 milestones green · on m1 (attempt 1/2)",
        ],
    );
}

#[test]
fn help_lists_the_build_commands() {
    let r = run("{}", &step("help", &[], ""));
    has_all(&r.markdowns()[0], &["/campaign", "/measure", "/guardian"]);
}

// ---- /resume ----

fn resume_of(status: Option<&str>, id: &str) -> Vec<String> {
    let tasks = status.map_or(String::new(), |status| {
        format!(r#"{{"id":"{id}","chatId":"chat-1","status":"{status}"}}"#)
    });
    let world = format!(r#"{{"tasks":[{tasks}],"tm":{{"resume":false}}}}"#);
    run(&world, &step("resume", &[id], "user-1")).texts()
}

#[test]
fn resume_names_the_tasks_real_status_and_the_command_that_applies() {
    assert_eq!(
        resume_of(Some("blocked"), "task_1"),
        ["Task task_1 is blocked, not paused. Use /retry to run it again."]
    );
}

#[test]
fn resume_of_a_paused_task_that_still_cannot_resume_says_why() {
    has_all(
        &resume_of(Some("paused"), "task_1")[0],
        &["is paused but could not be resumed"],
    );
}

#[test]
fn resume_of_an_unknown_id_is_said_to_be_unknown() {
    assert_eq!(
        resume_of(None, "task_9"),
        ["Could not resume task task_9: no such task."]
    );
}

// The source reads the text of `command-handler.ts`; here the call itself is checked.
#[test]
fn cancel_marks_the_cancellation_as_a_persons_so_a_campaign_obeys_it() {
    let r = run(
        r#"{"tasks":[{"id":"task_1","chatId":"chat-1"}]}"#,
        &step("cancel", &["task_1"], ""),
    );
    assert_eq!(r.calls("tm.cancel"), [r#"["task_1",{"reason":"user"}]"#]);
}
