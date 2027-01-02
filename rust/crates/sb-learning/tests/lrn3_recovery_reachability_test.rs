//! `src/learning/recovery-reachability.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use lrn3_hooks_support::*;
use sb_contracts::learning::hooks::error_learning_hooks::ErrorContext;
use sb_contracts::learning::types::{
    CONFIDENCE_THRESHOLDS, Instinct, InstinctStatus, InstinctType,
};
use sb_js::json::Object;
use sb_learning::learning::hooks::error_learning_hooks::*;
use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
use sb_learning::learning::storage::learning_storage::LearningStorage;

struct Setup {
    storage: LearningStorage,
    pipeline: LearningPipeline,
    hooks: ErrorLearningHooks,
}

fn setup(world: &World) -> Setup {
    let (pipeline, hooks) = enabled_hooks(&world.storage);
    Setup {
        storage: world.storage.clone(),
        pipeline,
        hooks,
    }
}

/// The way a real run teaches a fix: it fails, then repairs the same target in the same run.
async fn learn_fix(s: &Setup, tool: &str, args: &Object, error: &str, run: &str) -> Instinct {
    let before: Vec<String> = all(&s.storage).into_iter().map(|i| i.id).collect();
    let call = |args: &Object| {
        let mut made = event("session-learn", Some(run), tool, &[]);
        made.applied_instinct_ids = None;
        made.input = args.clone().into();
        made
    };
    handle(&s.pipeline, failed(call(args), "build", error)).await;
    let mut repaired = call(args);
    repaired.output = "the repair succeeded".into();
    handle(&s.pipeline, repaired).await;
    let mut minted: Vec<Instinct> = all(&s.storage)
        .into_iter()
        .filter(|i| !before.contains(&i.id) && i.r#type == InstinctType::ErrorFix)
        .collect();
    assert_eq!(minted.len(), 1);
    minted.remove(0)
}

/// Successful runs that report applying the rule.
async fn reinforce(s: &Setup, id: &str, tool: &str, args: &Object, runs: usize) -> Instinct {
    for n in 0..runs {
        let run = format!("run-reinforce-{n}");
        let mut used = event("session-reinforce", Some(&run), tool, &[id]);
        used.input = args.clone().into();
        used.output = "the repair succeeded".into();
        handle(&s.pipeline, used).await;
        settle(
            &s.pipeline,
            "session-reinforce",
            true,
            Some(0.95),
            Some(&run),
        );
    }
    get(&s.storage, id)
}

/// A rule in the shape the store holds from before repairs had to name a target.
fn legacy_rule(
    storage: &LearningStorage,
    id: &str,
    tool: &str,
    trigger: &str,
    action: &str,
    kind: &str,
) {
    let max_initial = CONFIDENCE_THRESHOLDS::MAX_INITIAL;
    let mut made = instinct(&format!(
        r#""id":"{id}","name":"{kind}:{tool}:1788120205388","type":"{kind}","status":"proposed",
        "confidence":{max_initial},
        "contextConditions":[{{"id":"ctx_{id}","type":"tool_name","value":"{tool}","match":"include"}}]"#
    ));
    made.trigger_pattern = trigger.into();
    made.action = action.into();
    store(storage, &made);
}

fn errored(tool: &str, output: &str) -> ErrorContext {
    context(tool, output, "session-recur")
}

fn offer(s: &Setup, tool: &str, output: &str) -> RecoveryOffer {
    s.hooks
        .on_before_error_analysis(&errored(tool, output))
        .unwrap()
}

fn injection(offer: &RecoveryOffer) -> String {
    offer.recovery_injection.to_string_lossy()
}

const CS0246: &str = "Assets/Scripts/Player.cs(12,5): error CS0246: The type or namespace name 'ScoreService' could not be found";
const SCENE: &str = "Error: cannot open Assets/Scenes/Main.unity because the scene file is missing";

mod error_recovery_offers_a_fix_the_pipeline_learned {
    use super::*;

    #[test]
    fn the_same_coded_compiler_error_brings_back_the_fix_learned_for_it() {
        with_world(|w| async move {
            let s = setup(&w);
            let args = input("command", "dotnet build Game.csproj");
            let rule = learn_fix(&s, "dotnet_build", &args, CS0246, "run-learn-cs").await;
            assert_eq!(rule.status, InstinctStatus::Proposed);
            assert_eq!(rule.confidence, CONFIDENCE_THRESHOLDS::MAX_INITIAL);

            let found = offer(&s, "dotnet_build", CS0246);
            assert!(offered(&found).contains(&rule.id));
            assert!(injection(&found).contains("[LEARNED SOLUTIONS]"));
            let start: String = rule.action.to_string_lossy().chars().take(40).collect();
            assert!(injection(&found).contains(&start));
        });
    }

    #[test]
    fn the_same_uncoded_error_brings_back_its_fix_by_message_alone() {
        with_world(|w| async move {
            let s = setup(&w);
            let args = input("path", "Assets/Scenes/Main.unity");
            let rule = learn_fix(&s, "file_read", &args, SCENE, "run-learn-msg").await;
            assert_eq!(rule.confidence, CONFIDENCE_THRESHOLDS::MAX_INITIAL);

            let found = offer(&s, "file_read", SCENE);
            assert!(offered(&found).contains(&rule.id));
            assert!(injection(&found).contains("[LEARNED SOLUTIONS]"));
        });
    }

    #[test]
    fn a_fresh_rule_that_only_shares_the_tool_with_a_different_error_is_still_not_offered() {
        with_world(|w| async move {
            let s = setup(&w);
            let args = input("path", "Assets/Scenes/Main.unity");
            learn_fix(&s, "file_read", &args, SCENE, "run-learn-other").await;

            let found = offer(
                &s,
                "file_read",
                "Error: permission denied while reading ProjectSettings/TagManager.asset",
            );
            assert!(found.suggestions.is_empty());
            assert_eq!(injection(&found), "");
        });
    }
}

mod the_fresh_rule_allowance_is_for_the_same_error_and_a_named_repair_only {
    use super::*;

    #[test]
    fn a_rule_reinforced_past_0_75_is_not_offered_for_an_unrelated_error_on_the_same_tool() {
        with_world(|w| async move {
            let s = setup(&w);
            let args = input("file_path", "/proj/Assembly-CSharp.csproj");
            let error = "error CS0006: Metadata file '/proj/Library/ScriptAssemblies/Strada.Core.dll' could not be found";
            let learned = learn_fix(&s, "dotnet_build", &args, error, "run-learn-cs0006").await;
            let rule = reinforce(&s, &learned.id, "dotnet_build", &args, 4).await;
            assert!(rule.confidence >= 0.75);
            assert!(rule.confidence < 0.5 / 0.6);

            assert!(offered(&offer(&s, "dotnet_build", error)).contains(&rule.id));

            let unrelated = offer(
                &s,
                "dotnet_build",
                "error CS1061: 'BoardController' does not contain a definition for 'SpawnTile'",
            );
            let matches: Vec<String> = unrelated
                .suggestions
                .iter()
                .map(|m| format!("{:?} {:.3}", m.r#type, m.confidence))
                .collect();
            assert_eq!(matches, Vec::<String>::new());
            assert_eq!(injection(&unrelated), "");
        });
    }

    fn unverified_repair_is_not_offered(action: &'static str) {
        with_world(move |w| async move {
            let s = setup(&w);
            let error = "Error: file not found: Assets/Modules/LedgerModule/Scripts/Module/LedgerModuleConfig.cs [ERROR RECOVERY: file_read] Fix: Analyze the error and try an alternative approach.";
            legacy_rule(
                &s.storage,
                "instinct_retry_only",
                "file_read",
                error,
                action,
                "error_fix",
            );

            let found = offer(&s, "file_read", error);
            assert!(found.suggestions.is_empty());
            assert_eq!(injection(&found), "");
        });
    }

    #[test]
    fn a_fresh_rule_with_no_verified_repair_pre_d39_retry_is_not_offered_for_its_own_error() {
        unverified_repair_is_not_offered(
            "When file_read fails with this pattern, the resolution involved: retrying with corrected input",
        );
    }

    #[test]
    fn a_fresh_rule_with_no_verified_repair_pre_d39_unrelated_command_is_not_offered_for_its_own_error()
     {
        unverified_repair_is_not_offered(
            "When file_read fails with this pattern, the resolution involved: git log --oneline -3",
        );
    }

    #[test]
    fn a_fresh_rule_with_no_verified_repair_retry_with_no_target_is_not_offered_for_its_own_error()
    {
        unverified_repair_is_not_offered(
            "When file_read fails with this pattern, the resolution was to retry with corrected input",
        );
    }

    #[test]
    fn refused_matches_do_not_take_the_slots_of_the_fresh_rule_the_error_is_about() {
        with_world(|w| async move {
            let s = setup(&w);
            for n in [1, 2, 3] {
                store(
                    &s.storage,
                    &instinct(&format!(
                        r#""id":"instinct_other_{n}","name":"other-{n}","confidence":0.81,
                        "triggerPattern":"error CS010{n}: an unrelated failure number {n}",
                        "action":"Fix unrelated failure number {n} by editing its own file",
                        "contextConditions":[{{"id":"ctx_other_{n}","type":"tool_name","value":"dotnet_build","match":"include"}}],
                        "stats":{{"timesSuggested":5,"timesApplied":5,"timesFailed":0,"successRate":1,"averageExecutionMs":0}}"#
                    )),
                );
            }
            let args = input("command", "dotnet build Game.csproj");
            let rule = learn_fix(&s, "dotnet_build", &args, CS0246, "run-learn-slots").await;

            assert_eq!(offered(&offer(&s, "dotnet_build", CS0246)), [rule.id]);
        });
    }

    #[test]
    fn a_correction_at_the_cap_is_not_offered_on_the_fresh_fix_allowance() {
        with_world(|w| async move {
            let s = setup(&w);
            let trigger = "total=1 passed=1 failed=0 skipped=0 runResult=Passed unityExit=0";
            legacy_rule(
                &s.storage,
                "instinct_auto_resolved",
                "unity_playmode_verify",
                trigger,
                r#"Auto-resolved: unity_playmode_verify failed with "PlayMode verification FAILED: 1 of 1 tests failed" then succeeded with "PlayMode verification passed""#,
                "correction",
            );

            let found = offer(
                &s,
                "unity_playmode_verify",
                &format!("PlayMode verification FAILED: the scene did not load\n{trigger}"),
            );
            assert!(found.suggestions.is_empty());
        });
    }

    #[test]
    fn a_rule_whose_repair_is_only_a_retry_is_still_offered_once_it_clears_the_general_gate() {
        with_world(|w| async move {
            let s = setup(&w);
            let error = "Error: Path resolves outside the project directory (/var/folders/T/strada-workspaces/task-1)";
            legacy_rule(
                &s.storage,
                "instinct_retry_earned",
                "list_directory",
                error,
                "When list_directory fails with this pattern, the resolution involved: retrying with corrected input",
                "error_fix",
            );
            let mut earned = get(&s.storage, "instinct_retry_earned");
            earned.confidence = 0.6;
            s.storage.update_instinct(&earned).unwrap();

            assert_eq!(
                offered(&offer(&s, "list_directory", error)),
                ["instinct_retry_earned"]
            );
        });
    }
}
