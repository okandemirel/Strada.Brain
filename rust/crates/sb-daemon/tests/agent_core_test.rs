//! `agent-core.test.ts`.

#![allow(clippy::unwrap_used)]

mod agent_core_support;

use std::rc::Rc;

use agent_core_support::rig::{
    Retriever, Rig, Setup, advance_ms, block, obs, once, quiet, repeating, run,
};
use sb_daemon::agent_core::agent_core::workspace_policy_for;
use sb_daemon::agent_core::agent_core_types::{ActionDecision, ActionType, InstinctRetrieverRef};
use sb_daemon::agent_core::observation_types::{ObservationSource as S, Observer};
use sb_daemon::agent_core::observers::index::BuildStateObserver;
use sb_daemon::agent_core::priority_scorer::PriorityScorer;
use sb_daemon::agent_core::reasoning_prompt::{
    ReasoningPromptParams, build_reasoning_prompt, parse_reasoning_response,
};
use sb_js::JsString;
use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
use sb_rt::Task;
use sb_verify::agents::autonomy::self_verification::GlobalBuildState;

const WAIT: &str = r#"{"action":"wait","reasoning":"ok"}"#;
const FIX: &str = r#"{"action":"execute","goal":"Fix the build","reasoning":"build is red"}"#;

/// The real observer over a build that stays broken.
fn broken_build() -> Rc<dyn Observer> {
    Rc::new(BuildStateObserver::new(Rc::new(|| GlobalBuildState {
        pending_files: vec!["Player.cs".to_owned()],
        has_compilable_changes: true,
        last_build_ok: Some(false),
    })))
}

#[test]
fn provider_throws_after_a_latching_observer_reported_the_broken_build_it_comes_back_later() {
    run(async {
        let rig = Rig::new(Setup {
            sources: vec![broken_build()],
            ..Setup::default()
        });
        rig.llm.fails("provider outage");
        rig.tick().await;
        assert_eq!((rig.llm.calls(), rig.submits()), (1, 0));
        rig.llm.says(FIX);
        advance_ms(61_000);
        rig.tick().await;
        assert_eq!((rig.llm.calls(), rig.submits()), (2, 1));
    });
}

/// The workspace policy the goal was submitted with.
async fn submitted_policy(
    source: S,
    summary: &str,
    goal: &str,
    extra: &[(S, &str, f64)],
) -> Option<String> {
    let mut all = vec![obs(source, summary, 90.0)];
    all.extend(extra.iter().map(|&(s, t, p)| obs(s, t, p)));
    let rig = Rig::with(
        repeating(all),
        &format!(r#"{{"action":"execute","goal":"{goal}","reasoning":"worth a look"}}"#),
    );
    rig.tick().await;
    assert_eq!(rig.submits(), 1);
    let (_, _, _, origin, policy) = rig.tasks.submits.borrow()[0].clone();
    assert_eq!(origin.as_deref(), Some("daemon"));
    policy
}

#[test]
fn a_git_observations_goal_is_submitted_with_workspace_policy_none_a_build_goal_keeps_the_lease() {
    run(async {
        const TREE: &str =
            "Uncommitted changes in the project's working tree (outside Strada's own output): 40";
        const BROKEN: &str = "Build broken: 3 compile errors";
        let none = Some("none".to_owned());
        assert_eq!(
            submitted_policy(
                S::Git,
                TREE,
                "Investigate the uncommitted changes and categorize them",
                &[]
            )
            .await,
            none
        );
        assert_eq!(
            submitted_policy(S::Build, BROKEN, "Look into it", &[]).await,
            None
        );
        assert_eq!(
            submitted_policy(
                S::Build,
                BROKEN,
                "Investigate the uncommitted working-tree changes",
                &[(S::Git, TREE, 60.0)]
            )
            .await,
            none
        );
        assert_eq!(
            submitted_policy(
                S::Git,
                TREE,
                "Fix the compile errors in WeatherStation.cs",
                &[(S::Build, BROKEN, 60.0)]
            )
            .await,
            None
        );
        assert_eq!(
            submitted_policy(
                S::Git,
                TREE,
                "Review the staged changes and say what they touch",
                &[]
            )
            .await,
            none
        );
        assert_eq!(
            submitted_policy(
                S::Git,
                TREE,
                "Add a git status button to the dashboard",
                &[]
            )
            .await,
            None
        );
        assert_eq!(
            submitted_policy(
                S::Git,
                TREE,
                "Review the staged changes and write a summary",
                &[]
            )
            .await,
            none
        );
        assert_eq!(
            submitted_policy(S::Git, TREE, "Write a git status panel component", &[]).await,
            None
        );
    });
}

#[test]
fn skips_tick_when_no_observations() {
    run(async {
        let rig = Rig::new(Setup::default());
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 0);
    });
}

#[test]
fn skips_tick_when_budget_floor_reached() {
    run(async {
        let rig = Rig::new(Setup {
            sources: vec![repeating(vec![obs(S::Build, "Build failed", 90.0)])],
            config: Default::default(),
            ..Setup::default()
        });
        rig.budget.pct.set(0.95);
        advance_ms(31_000);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 0);
    });
}

#[test]
fn skips_tick_while_every_provider_is_cooling_down_keeping_the_observations() {
    run(async {
        let rig = Rig::with(once(vec![obs(S::Build, "Build failed", 90.0)]), WAIT);
        rig.health.record_overloaded("ac-cool", "quota wall");
        set_live_chain_member_names(&["ac-cool".to_owned()]);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 0);
        set_live_chain_member_names(&[]);
        assert_eq!(rig.held_back(), ["build"]);
    });
}

#[test]
fn skips_tick_when_rate_limited() {
    run(async {
        let mut setup = Setup {
            sources: vec![repeating(vec![obs(S::Build, "Build failed", 90.0)])],
            ..Setup::default()
        };
        setup.config.min_reasoning_interval_ms = Some(60_000.0);
        let rig = Rig::new(setup);
        rig.llm.says(WAIT);
        advance_ms(61_000);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);
        // Past the dedup window too would be past the interval: a new observation instead.
        rig.engine.inject(obs(S::Git, "something new", 90.0));
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);
    });
}

#[test]
fn prevents_concurrent_ticks() {
    run(async {
        let rig = Rig::with(repeating(vec![obs(S::Build, "Fail", 90.0)]), WAIT);
        let held = Task::pending();
        *rig.llm.held.borrow_mut() = Some(held.clone());
        let first = sb_rt::start(rig.core.tick());
        rig.engine.inject(obs(S::Git, "another thing", 90.0));
        rig.tick().await;
        assert_eq!(rig.llm.calls(), 1);
        held.settle(());
        first.await;
    });
}

#[test]
fn submits_goal_on_execute_decision() {
    run(async {
        let rig = Rig::with(
            repeating(vec![obs(S::Build, "Build failed", 90.0)]),
            r#"{"action":"execute","goal":"Fix the build error in src/foo.cs","reasoning":"Build is broken"}"#,
        );
        rig.tick().await;
        let (chat, channel, goal, origin, policy) = rig.tasks.submits.borrow()[0].clone();
        assert_eq!(
            (
                chat.as_str(),
                channel.as_str(),
                goal.to_string_lossy().as_str()
            ),
            ("agent-core", "daemon", "Fix the build error in src/foo.cs")
        );
        assert_eq!((origin.as_deref(), policy), (Some("daemon"), None));
    });
}

// ── parseReasoningResponse ─────────────────────────────────────────────────

fn parsed(text: &str) -> ActionDecision {
    parse_reasoning_response(Some(&JsString::from(text)))
}

#[test]
fn parses_json_block_response() {
    let d = parsed(
        "Some text\n```json\n{\"action\":\"execute\",\"goal\":\"Fix it\",\"reasoning\":\"broken\"}\n```\nMore text",
    );
    assert_eq!(d.action, ActionType::Execute);
    assert_eq!(d.goal.unwrap().to_string_lossy(), "Fix it");
}

#[test]
fn parses_bare_json_response() {
    assert_eq!(
        parsed(r#"{"action":"wait","reasoning":"nothing to do"}"#).action,
        ActionType::Wait
    );
}

#[test]
fn returns_wait_on_null_input() {
    assert_eq!(parse_reasoning_response(None).action, ActionType::Wait);
}

#[test]
fn returns_wait_on_unparseable_input() {
    assert_eq!(parsed("just some text").action, ActionType::Wait);
}

#[test]
fn returns_wait_on_unknown_action() {
    assert_eq!(
        parsed(r#"{"action":"destroy","reasoning":"chaos"}"#).action,
        ActionType::Wait
    );
}

#[test]
fn handles_all_7_action_types() {
    for action in ActionType::ALL {
        let json = format!(
            r#"{{"action":"{}","goal":"x","message":"x","question":"x","batchObservationIds":["id1"],"deferMinutes":10,"adjustments":{{"priorityThreshold":50}},"reasoning":"y"}}"#,
            action.as_str()
        );
        assert_eq!(parsed(&json).action, action);
    }
}

#[test]
fn parses_batch_action_with_batch_observation_ids() {
    let d = parsed(
        r#"{"action":"batch","batchObservationIds":["a","b","c"],"goal":"fix all","reasoning":"related"}"#,
    );
    assert_eq!(d.action, ActionType::Batch);
    assert_eq!(
        d.batch_observation_ids.unwrap(),
        ["a", "b", "c"].map(JsString::from)
    );
    assert_eq!(d.goal.unwrap().to_string_lossy(), "fix all");
}

#[test]
fn clamps_batch_observation_ids_to_max_20() {
    let ids: Vec<String> = (0..25).map(|i| format!("\"id-{i}\"")).collect();
    let d = parsed(&format!(
        r#"{{"action":"batch","batchObservationIds":[{}],"goal":"big batch","reasoning":"many"}}"#,
        ids.join(",")
    ));
    assert_eq!(d.batch_observation_ids.unwrap().len(), 20);
}

fn defer_minutes(n: &str) -> Option<f64> {
    parsed(&format!(
        r#"{{"action":"defer","deferMinutes":{n},"reasoning":"r"}}"#
    ))
    .defer_minutes
}

#[test]
fn parses_defer_action_with_defer_minutes() {
    assert_eq!(
        parsed(r#"{"action":"defer","deferMinutes":15,"reasoning":"not urgent"}"#).action,
        ActionType::Defer
    );
    assert_eq!(defer_minutes("15"), Some(15.0));
}

#[test]
fn clamps_defer_minutes_0_to_1() {
    assert_eq!(defer_minutes("0"), Some(1.0));
}

#[test]
fn clamps_defer_minutes_999_to_120() {
    assert_eq!(defer_minutes("999"), Some(120.0));
}

#[test]
fn parses_adjust_action_with_adjustments() {
    let d = parsed(
        r#"{"action":"adjust","adjustments":{"priorityThreshold":50,"sourceBoost":{"source":"build","delta":10},"reasoningIntervalMs":15000},"reasoning":"tune"}"#,
    );
    assert_eq!(d.action, ActionType::Adjust);
    let a = d.adjustments.unwrap();
    assert_eq!(a.priority_threshold, Some(50.0));
    let boost = a.source_boost.unwrap();
    assert_eq!(
        (boost.source.to_string_lossy().as_str(), boost.delta),
        ("build", 10.0)
    );
    assert_eq!(a.reasoning_interval_ms, Some(15_000.0));
}

#[test]
fn clamps_priority_threshold_200_to_100() {
    let d =
        parsed(r#"{"action":"adjust","adjustments":{"priorityThreshold":200},"reasoning":"high"}"#);
    assert_eq!(d.adjustments.unwrap().priority_threshold, Some(100.0));
}

#[test]
fn clamps_reasoning_interval_ms_100_to_5000() {
    let d = parsed(
        r#"{"action":"adjust","adjustments":{"reasoningIntervalMs":100},"reasoning":"fast"}"#,
    );
    assert_eq!(d.adjustments.unwrap().reasoning_interval_ms, Some(5000.0));
}

// ── buildReasoningPrompt ───────────────────────────────────────────────────

fn prompt(source: S, summary: &str, pct: f64, foreground: f64, insights: &[&str]) -> String {
    let insights: Vec<JsString> = insights.iter().map(|&i| i.into()).collect();
    build_reasoning_prompt(&ReasoningPromptParams {
        observations: &[obs(source, summary, 90.0)],
        budget_remaining_pct: pct,
        active_task_count: 0.0,
        active_foreground_task_count: foreground,
        learned_insights: &insights,
        recent_history: &[],
    })
    .to_string_lossy()
}

#[test]
fn includes_observations_in_prompt() {
    run(async {
        let p = prompt(S::Build, "Build failed", 80.0, 0.0, &[]);
        for part in [
            "Build failed",
            "Budget remaining: 80%",
            "Foreground user tasks: 0",
        ] {
            assert!(p.contains(part), "{part}");
        }
    });
}

#[test]
fn includes_learned_insights() {
    run(async {
        let p = prompt(
            S::Git,
            "changes",
            90.0,
            1.0,
            &["Always run tests after build"],
        );
        assert!(p.contains("Always run tests after build"));
        assert!(p.contains("avoid notify/escalate unless the situation is truly urgent"));
    });
}

// ── PriorityScorer ─────────────────────────────────────────────────────────

#[test]
fn deduplicates_recently_acted_observations_0_to_60s_band() {
    run(async {
        let scorer = PriorityScorer::new(None);
        let o = obs(S::Build, "Build failed", 80.0);
        assert_eq!(scorer.score_all(vec![o.clone()]).await[0].priority, 95.0);
        scorer.record_action(&o);
        assert_eq!(scorer.score_all(vec![o]).await[0].priority, 65.0);
    });
}

#[test]
fn sorts_by_priority_descending() {
    run(async {
        let scorer = PriorityScorer::new(None);
        let all = vec![obs(S::User, "idle", 20.0), obs(S::Build, "fail", 90.0)];
        let result = scorer.score_all(all).await;
        assert!(result[0].priority > result[1].priority);
    });
}

#[test]
fn source_severity_build_gets_boosted_more_than_file_watch() {
    run(async {
        let scorer = PriorityScorer::new(None);
        let all = vec![
            obs(S::FileWatch, "File changed", 50.0),
            obs(S::Build, "Build failed", 50.0),
        ];
        let result = scorer.score_all(all).await;
        assert_eq!((result[0].source, result[0].priority), (S::Build, 65.0));
        assert_eq!((result[1].source, result[1].priority), (S::FileWatch, 50.0));
    });
}

#[test]
fn graduated_recency_0_60s_minus_30_60_180s_minus_20_180_300s_minus_10() {
    run(async {
        let scorer = PriorityScorer::new(None);
        let o = quiet(obs(S::FileWatch, "File changed", 60.0));
        scorer.record_action(&o);
        for (wait, expected) in [(0, 30.0), (90_000, 40.0), (120_000, 50.0), (120_000, 60.0)] {
            advance_ms(wait);
            assert_eq!(
                scorer.score_all(vec![o.clone()]).await[0].priority,
                expected
            );
        }
    });
}

#[test]
fn instinct_match_count_1_plus_8_2_plus_12_3_or_more_plus_15() {
    run(async {
        let o = quiet(obs(S::FileWatch, "File changed", 40.0));
        for (count, expected) in [(1, 48.0), (2, 52.0), (4, 55.0)] {
            let retriever: Rc<dyn InstinctRetrieverRef> = Rc::new(Retriever {
                insights: vec!["insight"; count],
                ..Retriever::default()
            });
            let scorer = PriorityScorer::new(Some(retriever));
            assert_eq!(
                scorer.score_all(vec![o.clone()]).await[0].priority,
                expected
            );
        }
    });
}

#[test]
fn actionability_actionable_high_priority_gets_plus_5_non_actionable_does_not() {
    run(async {
        let scorer = PriorityScorer::new(None);
        let all = vec![
            obs(S::FileWatch, "File changed", 55.0),
            quiet(obs(S::FileWatch, "File changed too", 55.0)),
        ];
        let result = scorer.score_all(all).await;
        assert_eq!((result[0].priority, result[0].actionable), (60.0, true));
        assert_eq!((result[1].priority, result[1].actionable), (55.0, false));
    });
}

#[test]
fn actionability_no_boost_when_priority_at_most_50() {
    run(async {
        let scorer = PriorityScorer::new(None);
        let result = scorer
            .score_all(vec![obs(S::FileWatch, "File changed", 45.0)])
            .await;
        assert_eq!(result[0].priority, 45.0);
    });
}

// ── workspacePolicyFor ─────────────────────────────────────────────────────

fn policy(goal: &str) -> Option<&'static str> {
    workspace_policy_for([S::Git], &goal.into())
}

#[test]
fn runs_in_the_real_tree_for_anything_that_describes_the_trees_state() {
    for goal in [
        "Investigate the uncommitted changes and categorize them",
        "Review the staged changes and write a summary",
        "Review the staged changes and write  a summary",
        "Review the staged changes and write the report",
        "Document the uncommitted changes in docs/status.md",
        "Give me a note about the working tree",
        "List the untracked files",
        "Explain the git diff",
    ] {
        assert_eq!(policy(goal), Some("none"), "{goal}");
    }
}

#[test]
fn a_goal_that_says_it_changes_nothing_or_opens_with_a_describing_verb_reads_the_real_tree() {
    for goal in [
        "Review the uncommitted fix for crashes. Do not change files.",
        "Review the uncommitted fix for crashes",
        "Investigate the staged changes that add the new loader",
        "Audit the working tree and list what the refactor touched",
        "Implement the loader without changing the uncommitted work",
    ] {
        assert_eq!(policy(goal), Some("none"), "{goal}");
    }
    assert_eq!(policy("Fix the uncommitted-changes observer"), None);
    assert_eq!(
        policy("Implement the loader, then review the staged changes it produces"),
        None
    );
}

#[test]
fn keeps_the_lease_when_the_goal_builds_something_whatever_else_it_says() {
    for goal in [
        "Implement a git status panel",
        "Implement a git status panel and write a report of the implementation",
        "Add a stash browser to the dashboard",
        "Fix the uncommitted-changes observer",
        "Refactor the working-tree scanner",
    ] {
        assert_eq!(policy(goal), None, "{goal}");
    }
}

#[test]
fn a_tree_word_used_as_a_noun_phrase_is_a_feature_name_not_the_tree() {
    for goal in [
        "Document the git status panel in docs/panel.md",
        "Document the git diff viewer in docs/viewer.md",
        "Describe the git status command we expose",
    ] {
        assert_eq!(policy(goal), None, "{goal}");
    }
    assert_eq!(policy("Document the uncommitted changes"), Some("none"));
}

#[test]
fn leaves_every_other_goal_alone() {
    let goal = JsString::from("Investigate the uncommitted changes");
    assert_eq!(workspace_policy_for([S::Build], &goal), None);
    assert_eq!(policy("Investigate the failing build"), None);
    assert_eq!(workspace_policy_for([], &goal), None);
}

// ── Replies with no decision in them ───────────────────────────────────────

#[test]
fn separates_a_malformed_answer_from_a_deliberate_wait() {
    for text in [
        "",
        "I think we should hold off for now.",
        "```json\n{\"action\":\"wait\"\n```",
        "```json\n{\"action\":\"fly\"}\n```",
    ] {
        let d = parsed(text);
        assert_eq!((d.action, d.unparsed), (ActionType::Wait, true), "{text}");
    }
    assert!(parse_reasoning_response(None).unparsed);
    let real = parsed(&block(
        r#"{"action":"wait","reasoning":"nothing actionable"}"#,
    ));
    assert_eq!((real.action, real.unparsed), (ActionType::Wait, false));
    assert_eq!(real.reasoning.to_string_lossy(), "nothing actionable");
}

/// The original reads `agent-core.ts`; this reads the port of the same arm.
#[test]
fn puts_the_observations_back_rather_than_consuming_them_on_an_unreadable_reply() {
    let source = include_str!("../src/agent_core/agent_core.rs");
    let part_at = |start: &str, parts: &[&str]| {
        let at = source.find(start).unwrap();
        let block: String = source.get(at..).unwrap().chars().take(1800).collect();
        for part in parts {
            assert!(block.contains(part), "{part}");
        }
    };
    // The arm hands the unreadable reply to `unread`, which requeues, bounded.
    part_at(
        "ActionType::Wait =>",
        &["decision.unparsed", ".unread(&decision, &round.batch)"],
    );
    part_at(
        "fn unread(",
        &[
            "charge_unparsed(batch)",
            "requeue_unacted(batch, ",
            "unparsed-decision",
        ],
    );
}

#[test]
fn flags_an_empty_object_an_array_and_a_missing_action() {
    for body in [
        "{}",
        "[]",
        r#"{"reasoning":"repair build"}"#,
        r#"{"action":""}"#,
        r#"{"action":"   "}"#,
        r#"[{"action":"execute"}]"#,
    ] {
        let d = parsed(&block(body));
        assert_eq!((d.action, d.unparsed), (ActionType::Wait, true), "{body}");
    }
    let d = parsed(&block(
        r#"{"action":"execute","goal":"fix the build","reasoning":"red"}"#,
    ));
    assert_eq!(d.action, ActionType::Execute);
    assert_eq!(d.goal.unwrap().to_string_lossy(), "fix the build");
}

#[test]
fn stops_requeueing_after_a_few_rounds_and_says_so_once() {
    run(async {
        let rig = Rig::with(
            once(vec![obs(S::Test, "SaveGame_RoundTrip failing", 90.0)]),
            WAIT,
        );
        rig.llm.says_text("not JSON at all");
        rig.core.on_user_activity(Some("op-chat"));
        for _ in 0..6 {
            rig.tick().await;
            advance_ms(2 * 60_000);
        }
        assert_eq!(rig.submits(), 0);
        // Once the patience is spent the recheck is an hour away: the rounds stop.
        let spent = rig.llm.calls();
        assert!(spent < 6, "{spent}");
        advance_ms(60 * 60_000);
        rig.tick().await;
        assert_eq!(rig.llm.calls(), spent + 1);
        let warnings: Vec<_> = rig
            .sent()
            .into_iter()
            .filter(|(_, text)| text.contains("could not read my own reasoning"))
            .collect();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].0, "op-chat");
    });
}
