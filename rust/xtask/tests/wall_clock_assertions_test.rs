//! `src/tests/wall-clock-assertions.test.ts` over the Rust tree. Detector for
//! docs/contracts/wall-clock-assertions.md, rule no-new-wall-clock-bound. The other rule,
//! repo-scan-carries-its-limit, is about vitest's per-test limit; cargo test has none.

#![allow(clippy::unwrap_used)]

mod checks_common;
mod common;

use std::sync::OnceLock;

use common::World;
use sb_testkit::tests::helpers::local_fixtures::repo_root;
use sb_testkit::tests::helpers::publishable_files::publishable_files;
use sb_testkit::tests::wall_clock_assertions_taint::{
    Bound, Measure, count_by_file, judge_bounds, measure_wall_clock, wall_clock_bounds,
};

const SELF: &str = "rust/xtask/tests/wall_clock_assertions_test.rs";

/// Clock-tainted ordering assertions per test file, as this detector sees them, measured when
/// the Rust checks were built. Lower a count when you replace a bound with a counted event, an
/// injected clock or the order of events, or put a wall-clock-frozen mark on one whose clock
/// cannot move; delete its line at zero. Never raise one, never add one.
const WALL_CLOCK_BASELINE: &[(&str, usize)] = &[
    ("rust/crates/sb-acceptance/tests/replay_w6a.rs", 1),
    ("rust/crates/sb-agent/tests/ported_ag2_main_credit.rs", 2),
    ("rust/crates/sb-agent/tests/ported_ag2_turns_messages.rs", 1),
    ("rust/crates/sb-agent/tests/ported_ag2_turns_tools.rs", 1),
    (
        "rust/crates/sb-agent/tests/ported_agt4_provider_failover.rs",
        1,
    ),
    ("rust/crates/sb-app/tests/upd_edges.rs", 1),
    ("rust/crates/sb-app/tests/w10_boot1_check_links.rs", 2),
    ("rust/crates/sb-app/tests/w10_boot1b_support/mod.rs", 1),
    (
        "rust/crates/sb-app/tests/w10_itg1_bootstrap_stages_support/mod.rs",
        1,
    ),
    ("rust/crates/sb-app/tests/w10_itg2_flows/rag_search.rs", 4),
    ("rust/crates/sb-app/tests/w10_itg3_campaign_cost.rs", 1),
    (
        "rust/crates/sb-app/tests/w10_itg3_chat_write_support/mod.rs",
        1,
    ),
    ("rust/crates/sb-app/tests/w10_set1_cases_status.rs", 1),
    ("rust/crates/sb-app/tests/w10_set2_cases.rs", 1),
    ("rust/crates/sb-app/tests/w10_swt1_cli.rs", 1),
    ("rust/crates/sb-browser/tests/policy_cookies.rs", 1),
    (
        "rust/crates/sb-campaign/src/campaign/campaign_manager/tests_camt1_d.rs",
        2,
    ),
    (
        "rust/crates/sb-campaign/src/campaign/campaign_manager/tests_camt3_a.rs",
        1,
    ),
    (
        "rust/crates/sb-campaign/src/campaign/campaign_manager/tests_camt3_b.rs",
        7,
    ),
    (
        "rust/crates/sb-campaign/src/campaign/campaign_manager/tests_camt3_support.rs",
        1,
    ),
    (
        "rust/crates/sb-campaign/src/campaign/campaign_manager/tests_camt4/ledger_lifecycle.rs",
        3,
    ),
    (
        "rust/crates/sb-campaign/src/campaign/campaign_manager/tests_support/mod.rs",
        1,
    ),
    ("rust/crates/sb-channels/tests/discord_bot_test.rs", 1),
    (
        "rust/crates/sb-channels/tests/discord_rate_limiter_test.rs",
        5,
    ),
    ("rust/crates/sb-channels/tests/discord_rest_f1_diff.rs", 1),
    ("rust/crates/sb-channels/tests/message_queue_test.rs", 2),
    ("rust/crates/sb-channels/tests/ported_w3_ch3.rs", 3),
    ("rust/crates/sb-codeintel/tests/csharp_parser_test.rs", 2),
    ("rust/crates/sb-config/tests/interop.rs", 1),
    ("rust/crates/sb-daemon/tests/common/world.rs", 1),
    ("rust/crates/sb-daemon/tests/digest_formatter_test.rs", 2),
    ("rust/crates/sb-daemon/tests/triggers_b/mod.rs", 1),
    (
        "rust/crates/sb-devtools/src/scripts/ci/live_verify_weights.rs",
        1,
    ),
    ("rust/crates/sb-engine/tests/ported_eng2_tool_turn.rs", 1),
    ("rust/crates/sb-engine/tests/replay_eng2_pure.rs", 1),
    ("rust/crates/sb-extensions/tests/file_utils_test.rs", 1),
    ("rust/crates/sb-extensions/tests/project_files_test.rs", 1),
    (
        "rust/crates/sb-extensions/tests/skill_import_scan_test.rs",
        1,
    ),
    ("rust/crates/sb-extensions/tests/web_search_test.rs", 2),
    ("rust/crates/sb-goals/tests/goal_decomposer_test.rs", 1),
    ("rust/crates/sb-goals/tests/goal_storage_test.rs", 1),
    ("rust/crates/sb-instance/tests/runtime_lock_test.rs", 1),
    ("rust/crates/sb-js/src/jsre/mod.rs", 1),
    (
        "rust/crates/sb-kernel/tests/w5_krn2_router_signals_test.rs",
        6,
    ),
    ("rust/crates/sb-launcher/tests/launcher_test.rs", 1),
    (
        "rust/crates/sb-learning/tests/lrn2_learning_queue_bounds_test.rs",
        1,
    ),
    (
        "rust/crates/sb-learning/tests/lrn2_learning_queue_test.rs",
        1,
    ),
    (
        "rust/crates/sb-learning/tests/lrn2_pattern_matcher_bounds_test.rs",
        2,
    ),
    (
        "rust/crates/sb-learning/tests/lrn3_exposure_time_test.rs",
        1,
    ),
    (
        "rust/crates/sb-learning/tests/lrn4_chain_detector_test.rs",
        1,
    ),
    (
        "rust/crates/sb-learning/tests/lrn4_chain_parallel_test.rs",
        2,
    ),
    (
        "rust/crates/sb-memory/tests/agentdb_decay_writes_test.rs",
        2,
    ),
    ("rust/crates/sb-memory/tests/agentdb_retrieval_test.rs", 8),
    ("rust/crates/sb-memory/tests/agentdb_tiering_test.rs", 8),
    ("rust/crates/sb-memory/tests/auto_tiering_test.rs", 2),
    (
        "rust/crates/sb-memory/tests/consolidation_engine_test.rs",
        1,
    ),
    ("rust/crates/sb-net/tests/fetch_with_retry_test.rs", 3),
    ("rust/crates/sb-net/tests/media_processor_test.rs", 1),
    ("rust/crates/sb-nodehost/tests/helper_test.rs", 1),
    (
        "rust/crates/sb-nodehost/tests/w10_node1_lifecycle_test.rs",
        3,
    ),
    (
        "rust/crates/sb-orchestrate/tests/delt1_manager/lifecycle.rs",
        1,
    ),
    (
        "rust/crates/sb-orchestrate/tests/ported_dead_provider_stops_getting_work.rs",
        1,
    ),
    (
        "rust/crates/sb-orchestrate/tests/ported_dispatcher_waves.rs",
        5,
    ),
    (
        "rust/crates/sb-orchestrate/tests/ported_verifier_seats.rs",
        2,
    ),
    (
        "rust/crates/sb-orchestrate/tests/ported_verify_deadline.rs",
        1,
    ),
    ("rust/crates/sb-proc/tests/bounded_process_test.rs", 3),
    ("rust/crates/sb-proc/tests/process_runner_test.rs", 4),
    ("rust/crates/sb-proc/tests/system_test.rs", 2),
    (
        "rust/crates/sb-providers/tests/openai_subscription_auth_test.rs",
        1,
    ),
    ("rust/crates/sb-providers/tests/w3_prv2_openai_test.rs", 1),
    (
        "rust/crates/sb-providers/tests/w3_prv3_chain_more_test.rs",
        3,
    ),
    ("rust/crates/sb-providers/tests/w3_prv3_chain_test.rs", 8),
    (
        "rust/crates/sb-providers/tests/w3_prv3_health_credential_test.rs",
        1,
    ),
    (
        "rust/crates/sb-providers/tests/w3_prv3_health_registry_test.rs",
        5,
    ),
    ("rust/crates/sb-providers/tests/w3_prv4_codex_test.rs", 1),
    (
        "rust/crates/sb-providers/tests/w3_prv4_manager_store_test.rs",
        1,
    ),
    ("rust/crates/sb-providers/tests/w3_prv4_outage_test.rs", 4),
    ("rust/crates/sb-records/tests/crash_recovery_test.rs", 1),
    ("rust/crates/sb-records/tests/daemon_storage_test.rs", 2),
    ("rust/crates/sb-records/tests/identity_state_test.rs", 1),
    ("rust/crates/sb-records/tests/interop.rs", 1),
    ("rust/crates/sb-records/tests/metrics_test.rs", 1),
    ("rust/crates/sb-records/tests/task_storage_test.rs", 2),
    ("rust/crates/sb-replay/tests/sink.rs", 1),
    ("rust/crates/sb-retrieval/tests/chunker_test.rs", 1),
    ("rust/crates/sb-retrieval/tests/file_pattern_test.rs", 2),
    ("rust/crates/sb-retrieval/tests/hnsw_performance_test.rs", 1),
    (
        "rust/crates/sb-retrieval/tests/hnsw_vector_store_test.rs",
        1,
    ),
    ("rust/crates/sb-retrieval/tests/vault_canvas_test.rs", 1),
    ("rust/crates/sb-retrieval/tests/vault_glob_match_test.rs", 1),
    ("rust/crates/sb-retrieval/tests/w10_vault_unity_test.rs", 1),
    (
        "rust/crates/sb-retrieval/tests/w4_ret2_pipe_hnsw_test.rs",
        1,
    ),
    ("rust/crates/sb-retrieval/tests/w4_vault_unity_test.rs", 1),
    ("rust/crates/sb-rt/tests/kernel.rs", 2),
    ("rust/crates/sb-rt/tests/project_write_lock_test.rs", 3),
    ("rust/crates/sb-session/tests/manager_core_test.rs", 1),
    ("rust/crates/sb-session/tests/refresher_test.rs", 1),
    ("rust/crates/sb-speech/tests/local_stt_engine_test.rs", 1),
    (
        "rust/crates/sb-tasks/tests/command_handler_stores_test.rs",
        2,
    ),
    ("rust/crates/sb-tasks/tests/executor_crash.rs", 1),
    (
        "rust/crates/sb-tasks/tests/ported_executor_main_recovery.rs",
        2,
    ),
    (
        "rust/crates/sb-tasks/tests/ported_executor_main_results.rs",
        1,
    ),
    ("rust/crates/sb-testkit/tests/doubles.rs", 2),
    ("rust/crates/sb-testkit/tests/replay.rs", 1),
    ("rust/crates/sb-tools/tests/search_glob_cost_test.rs", 4),
    ("rust/crates/sb-tools/tests/search_regex_timeout_test.rs", 2),
    ("rust/crates/sb-tools/tests/w6t2_dotnet_tools_test.rs", 1),
    ("rust/crates/sb-turn/tests/b_quota_reset_from_message.rs", 4),
    ("rust/crates/sb-turn/tests/common/world.rs", 1),
    ("rust/crates/sb-values/tests/system_values.rs", 1),
    (
        "rust/crates/sb-verify/tests/w4ver4_progress_assessment.rs",
        2,
    ),
    ("rust/crates/sb-verify/tests/w4ver4_replay.rs", 1),
    ("rust/crates/sb-web/src/channels/web/transport/http.rs", 4),
    ("rust/crates/sb-web/tests/common/web.rs", 1),
    ("rust/crates/sb-web/tests/w10_web3_routes_provider.rs", 1),
    ("rust/crates/sb-web/tests/w10_web4_support/client.rs", 3),
    ("rust/crates/sb-web/tests/w10_webt1_held_out.rs", 1),
    ("rust/crates/sb-web/tests/w10_webt1_owner_budget_test.rs", 1),
    (
        "rust/crates/sb-web/tests/w10_webt2_canvas_routes_test.rs",
        1,
    ),
    ("rust/crates/sb-web/tests/w10_webt3_held_out.rs", 1),
    (
        "rust/crates/sb-workspace/tests/workspace_change_review.rs",
        1,
    ),
    ("rust/xtask/tests/check_test.rs", 1),
];

/// The `// wall-clock-frozen: <why>` marks per test file. A mark loosens the ratchet the way a
/// raised baseline line does.
const WALL_CLOCK_FROZEN_MARKS: &[(&str, usize)] = &[];

const NEW_BOUND_ADVICE: &str = "A test gained an ordering assertion on a value from a real clock \
(docs/contracts/wall-clock-assertions.md). Assert the behaviour instead of the machine's speed: an \
injected clock, a counted call, or the order of events. If its clock truly cannot move, say why in \
a '// wall-clock-frozen: <why>' line right above it and count it in WALL_CLOCK_FROZEN_MARKS. Raising \
WALL_CLOCK_BASELINE is a loosened pin.";

/// The Rust sources of the checkout: the detector reads the test code in them.
fn rust_files(root: &str) -> Vec<String> {
    publishable_files(root)
        .unwrap()
        .into_iter()
        .filter(|f| f.starts_with("rust/") && f.ends_with(".rs"))
        .collect()
}

fn repo_measure() -> &'static Measure {
    static MEASURE: OnceLock<Measure> = OnceLock::new();
    MEASURE.get_or_init(|| {
        let root = repo_root();
        measure_wall_clock(&root, &rust_files(&root)).unwrap()
    })
}

#[test]
fn no_test_file_gained_a_wall_clock_bound() {
    let judged = judge_bounds(&repo_measure().bounds, WALL_CLOCK_BASELINE);
    assert!(
        judged.added.is_empty(),
        "{NEW_BOUND_ADVICE}\n{}",
        judged.added.join("\n")
    );
}

#[test]
fn the_baseline_is_lowered_as_soon_as_a_bound_goes_away() {
    let judged = judge_bounds(&repo_measure().bounds, WALL_CLOCK_BASELINE);
    assert!(
        judged.stale.is_empty(),
        "lower these lines in WALL_CLOCK_BASELINE in {SELF} (delete at zero): {:?}",
        judged.stale
    );
}

#[test]
fn every_wall_clock_frozen_mark_gives_its_reason_sits_on_a_counted_assertion_and_is_pinned_here() {
    let measure = repo_measure();
    let stray: Vec<String> = measure
        .stray
        .iter()
        .map(|m| format!("{}:{} {}", m.file, m.line, m.reason))
        .collect();
    assert_eq!(
        stray,
        Vec::<String>::new(),
        "a mark goes right above a clock-tainted assertion and says why"
    );
    let marked: Vec<Bound> = measure.marked.iter().map(|(b, _)| b.clone()).collect();
    let pinned: Vec<(String, usize)> = WALL_CLOCK_FROZEN_MARKS
        .iter()
        .map(|(f, n)| ((*f).to_owned(), *n))
        .collect();
    assert_eq!(
        count_by_file(&marked),
        pinned,
        "the marks per file must equal WALL_CLOCK_FROZEN_MARKS"
    );
}

fn fixture(files: &[(&str, String)]) -> (World, String, Vec<String>) {
    let world = World::new();
    for (rel, body) in files {
        world.write(rel, body);
    }
    let root = world.root.to_string_lossy().into_owned();
    let mut rels: Vec<String> = files.iter().map(|(r, _)| (*r).to_owned()).collect();
    rels.sort();
    (world, root, rels)
}

/// A fixture test function of `(line, form)` pairs: the file and the `line:form` the detector
/// must report.
fn spec(entries: &[(&str, &str)]) -> (String, Vec<String>) {
    let lines: Vec<&str> = entries.iter().map(|(l, _)| *l).collect();
    let body = format!("#[test]\nfn seen() {{\n{}\n}}\n", lines.join("\n"));
    let want = entries
        .iter()
        .enumerate()
        .filter(|(_, (_, form))| !form.is_empty())
        .map(|(i, (_, form))| format!("{} {form}", i + 3))
        .collect();
    (body, want)
}

fn found(root: &str, rels: &[String]) -> Vec<String> {
    wall_clock_bounds(root, rels)
        .unwrap()
        .iter()
        .map(|b| format!("{} {}", b.line, b.form))
        .collect()
}

#[test]
fn counts_an_ordering_assertion_with_a_clock_tainted_side_whatever_its_direction_or_arrangement() {
    let (body, want) = spec(&[
        ("let t = date_now();", ""),
        ("assert!(date_now() - t < 500.0);", "target"),
        ("assert!(date_now() - t <= 500.0, \"late\");", "target"),
        ("assert!(!(performance_now() - t > 500.0));", "target"),
        ("debug_assert!(sb_rt::date_now() - t < 500.0);", "target"),
        ("let start = std::time::Instant::now();", ""),
        (
            "assert!(start.elapsed() < Duration::from_millis(500));",
            "target",
        ),
        ("assert!(Instant::now() - start < LIMIT);", "target"),
        ("assert!(SystemTime::now() > UNIX_EPOCH);", "target"),
        ("let elapsed = date_now() - t;", ""),
        ("assert!(elapsed < 500.0);", "target"),
        ("assert!(entry.cooldown_until - t <= 500.0);", "target"),
        ("assert!(result.expires_at <= t + 36.0 * HOUR);", "bound"),
        (
            "assert!(entry.cooldown_until - date_now() > 60_000.0 - 500.0);",
            "target",
        ),
        (
            "assert!(entry.cooldown_until > date_now() + 60_000.0 - 500.0);",
            "bound",
        ),
        ("assert!(t + 5_000.0 >= result.expires_at);", "target"),
        ("let deadline = date_now() + 5_000.0;", ""),
        ("assert!(date_now() < deadline);", "both"),
        ("let early = date_now() - 1.0;", ""),
        ("assert!(result.expires_at <= early + 5_000.0);", "bound"),
        ("let remaining_ms = || reset_at - date_now();", ""),
        ("assert!(remaining_ms() > 2.0 * HOUR);", "target"),
        ("let mut times = Vec::new();", ""),
        (
            "for q in queries { let s = performance_now(); search(q); times.push(performance_now() - s); }",
            "",
        ),
        (
            "assert!(times.iter().sum::<f64>() / (times.len() as f64) < 10.0);",
            "target",
        ),
        ("for ms in &times { assert!(*ms < 10.0); }", "target"),
        ("times.iter().for_each(|ms| assert!(*ms < 10.0));", "target"),
        (
            "fn measured() -> Run { let s = date_now(); work(); Run { result: 1.0, ms: date_now() - s } }",
            "",
        ),
        ("let Run { ms, .. } = measured();", ""),
        ("assert!(ms < 500.0);", "target"),
        ("let run = measured();", ""),
        ("assert!(run.ms < 500.0);", "target"),
        ("assert!(run[\"ms\"] < 500.0);", "target"),
        ("assert!(measured().await.ms < 500.0);", "target"),
        ("let mut took = 0.0;", ""),
        ("took = date_now() - t;", ""),
        ("assert!(took < 500.0);", "target"),
        ("let mut lap = Lap { ms: 0.0 };", ""),
        ("lap = Lap { ms: date_now() - t };", ""),
        ("assert!(lap.ms < 500.0);", "target"),
        ("let mut stats = Stats { elapsed: 0.0 };", ""),
        ("stats.elapsed = date_now() - t;", ""),
        ("assert!(stats.elapsed < 500.0);", "target"),
        ("let mut holder = Holder { times: Vec::new() };", ""),
        ("let kept = &mut holder.times;", ""),
        ("kept.push(date_now() - t);", ""),
        ("assert!(holder.times[0] < 500.0);", "target"),
        ("let [first] = [date_now() - t];", ""),
        ("assert!(first < 500.0);", "target"),
        (
            "let Outer { inner: Inner { ms: deep }, .. } = Outer { inner: Inner { ms: date_now() - t }, ms: 0.0 };",
            "",
        ),
        ("assert!(deep < 500.0);", "target"),
        (
            "assert!(ms_since_failure(t + 90_000.0) < 95_000.0);",
            "target",
        ),
        ("assert!(uptime() < 5.0);", "target"),
        ("let mut laps = HashMap::new();", ""),
        ("laps.insert(\"a\", date_now() - t);", ""),
        ("assert!(laps[\"a\"] < 500.0);", "target"),
        ("let end = date_now();", ""),
        ("assert!(end < t + 500.0);", "both"),
        ("assert!(end >= t);", "both"),
        (
            "assert!((0.0..500.0).contains(&(date_now() - t)));",
            "target",
        ),
        (
            "assert!(date_now() - t > 0.0 && date_now() - t < 500.0);",
            "target",
        ),
        (
            "if let Some(x) = Some(date_now() - t) { assert!(x < 5.0); }",
            "target",
        ),
        ("match now_ms() { v => assert!(v < 5.0) }", "target"),
        ("let fast = performance_now() - t;", ""),
        ("let slow = performance_now() - end;", ""),
        ("assert!(fast < slow);", "both"),
    ]);
    let (_world, root, rels) = fixture(&[("tests/seen_test.rs", body)]);
    assert_eq!(found(&root, &rels), want);
}

#[test]
fn counts_an_assertion_under_a_fake_clock_too_frozen_or_not_whether_it_holds_still_is_not_read_from_the_source()
 {
    let (body, want) = spec(&[
        (
            "{ tokio::time::pause(); let s = Instant::now(); assert!(s.elapsed() < LIMIT); }",
            "target",
        ),
        (
            "{ tokio::time::advance(HOUR); assert!(date_now() - 1.0 < 5.0); }",
            "target",
        ),
        (
            "{ let _frozen = FrozenClock::install(); assert!(performance_now() - 1.0 < 5.0); }",
            "target",
        ),
        (
            "{ set_system_time(5.0); assert!(date_now() - 1.0 < 5.0); }",
            "target",
        ),
        (
            "{ let guard = MockClock::at(5.0); assert!(now_ms() - 1.0 < 5.0); drop(guard); }",
            "target",
        ),
        (
            "with_fake_time(|| assert!(date_now() - 1.0 < 5.0));",
            "target",
        ),
        (
            "run_paused(async { let s = Instant::now(); assert!(Instant::now() - s < LIMIT); });",
            "target",
        ),
        (
            "{ manual_ticks(); assert!(uptime() - 1.0 < 5.0); }",
            "target",
        ),
        (
            "{ use_fake_timers(); assert!(entry.retry_after > date_now()); }",
            "bound",
        ),
    ]);
    let (_world, root, rels) = fixture(&[("tests/faked_test.rs", body)]);
    assert_eq!(found(&root, &rels), want);
}

#[test]
fn leaves_out_an_assertion_with_no_clock_in_it_and_one_under_a_wall_clock_frozen_mark_that_gives_its_reason()
 {
    let excluded = [
        "#[test]",
        "fn clean() {",
        "    assert!(rows.len() < 5);",
        "    assert!(x > limit + 1);",
        "    let mut time = 1_000_000.0;",
        "    time += HOUR;",
        "    assert!(entry.cooldown_until < time + HOUR);",
        "    assert!(clock.now() - 5.0 < 5.0);",
        "}",
        "#[test]",
        "fn shadowed(date_now: fn() -> f64) { assert!(date_now() - 5.0 < 5.0); }",
    ]
    .join("\n");
    let marked = [
        "#[test]",
        "fn frozen() {",
        "  let t0 = date_now();",
        "  // wall-clock-frozen: the clock is installed two lines up, nothing advances it",
        "  assert!(date_now() - t0 < 5.0);",
        "  //wall-clock-frozen:   the spy answers 1000 on every call   ",
        "  assert!(entry.cooldown_until - date_now() > 5.0);",
        "  // wall-clock-frozen: short",
        "  assert!(date_now() - t0 < 5.0);",
        "  // wall-clock-frozen: a mark two lines above its assertion marks nothing",
        "",
        "  assert!(date_now() - t0 < 5.0);",
        "  // wall-clock-frozen: a mark above an assertion with no clock in it",
        "  assert!(rows.len() < 5);",
        "  assert!(date_now() - t0 < 5.0); // wall-clock-frozen: a trailing comment is not a mark",
        "}",
    ]
    .join("\n");
    let (_world, root, rels) = fixture(&[
        ("tests/excluded_test.rs", excluded),
        ("tests/marked_test.rs", marked),
        (
            "tests/unparsed_test.rs",
            "// wall-clock-frozen: a mark in a file with no clock read\nfn f() {}\n".to_owned(),
        ),
    ]);
    let measure = measure_wall_clock(&root, &rels).unwrap();
    let at = |b: &Bound| format!("{}:{}", b.file, b.line);
    assert_eq!(
        measure.bounds.iter().map(at).collect::<Vec<_>>(),
        [
            "tests/marked_test.rs:9",
            "tests/marked_test.rs:12",
            "tests/marked_test.rs:15"
        ]
    );
    assert_eq!(
        measure
            .marked
            .iter()
            .map(|(b, r)| format!("{} {r}", at(b)))
            .collect::<Vec<_>>(),
        [
            "tests/marked_test.rs:5 the clock is installed two lines up, nothing advances it",
            "tests/marked_test.rs:7 the spy answers 1000 on every call",
        ]
    );
    assert_eq!(
        measure
            .stray
            .iter()
            .map(|m| format!("{}:{} {}", m.file, m.line, m.reason))
            .collect::<Vec<_>>(),
        [
            "tests/marked_test.rs:8 short",
            "tests/marked_test.rs:10 a mark two lines above its assertion marks nothing",
            "tests/marked_test.rs:13 a mark above an assertion with no clock in it",
            "tests/unparsed_test.rs:1 a mark in a file with no clock read",
        ]
    );
}

#[test]
fn cannot_see_a_clock_read_through_what_the_contract_lists_under_what_it_cannot_see() {
    let body = [
        "use crate::timing::timed;",
        "struct Stopwatch(f64);",
        "impl Stopwatch { fn new() -> Self { Self(date_now()) } fn took(&self) -> f64 { date_now() - self.0 } }",
        "#[test]",
        "fn blind() {",
        "    assert!(timed(work) < 5.0);",
        "    log_call(date_now() - 160_000.0);",
        "    assert!(median_ms() < 165_000.0);",
        "    fn fast(ms: f64) { assert!(ms < 100.0); }",
        "    fast(date_now() - 5.0);",
        "    fn fill(into: &mut Holder) { into.ms = date_now() - 5.0; }",
        "    let mut held = Holder::default();",
        "    fill(&mut held);",
        "    assert!(held.ms < 5.0);",
        "    let c = Stopwatch::new();",
        "    assert!(c.took() < 5.0);",
        "    let read = date_now;",
        "    assert!(read() - 5.0 < 5.0);",
        "    assert_eq!(date_now() - 5.0 < 500.0, true);",
        "    if date_now() - 5.0 >= 500.0 { panic!() }",
        "    assert!(Some(date_now() - 5.0).is_some_and(|ms| ms < 500.0));",
        "    assert!((date_now() - 5.0).lt(&500.0));",
        "    assert!(matches!(date_now() - 5.0, ms if ms < 500.0));",
        "}",
    ]
    .join("\n");
    let (_world, root, rels) = fixture(&[("tests/blind_test.rs", body)]);
    assert_eq!(found(&root, &rels), Vec::<String>::new());
}

#[test]
fn counts_too_much_where_the_contract_says_it_errs_toward_counting() {
    let (body, want) = spec(&[
        ("assert!(deadline - date_now() < 60_000.0);", "target"),
        ("let after = date_now();", ""),
        ("assert!(state.stamp <= after);", "bound"),
        (
            "{ tokio::time::pause(); assert!(date_now() - 1.0 < 5.0); }",
            "target",
        ),
        (
            "assert!(items.iter().filter(|i| i.at < date_now()).count() < 3);",
            "target",
        ),
        ("let tasks = make_tasks(date_now());", ""),
        ("let mut asked = Vec::new();", ""),
        ("tasks.on_status(|id| asked.push(id));", ""),
        ("assert!(asked.len() < 3);", "target"),
    ]);
    let (_world, root, rels) = fixture(&[("tests/over_test.rs", body)]);
    assert_eq!(found(&root, &rels), want);
}

#[test]
fn knows_a_clock_by_what_it_is_imported_as_and_a_stand_in_by_what_it_is() {
    let real = "use std::time::{Instant as Tick, SystemTime};\nuse sb_rt::date_now as wall;\n#[test]\nfn f() {\n\
        let t = Tick::now();\nassert!(Tick::now() - t < LIMIT);\nassert!(wall() < 5.0);\nassert!(std::time::Instant::now() > t);\n\
        assert!(SystemTime::now() > EPOCH);\n}\n";
    let fake = "use crate::fake::Instant;\nuse crate::fake::Utc as Local;\nstruct SystemTime;\nconst fn now_ms() -> f64 { 1000.0 }\n#[test]\nfn f() {\n\
        assert!(Instant::now() - 5 < 5);\nassert!(Local::now() < 5);\nassert!(SystemTime::now() > EPOCH);\nassert!(now_ms() - 5.0 < 5.0);\n\
        assert!(crate::fake::Instant::now() < 5);\n}\n";
    let own = "fn now_ms() -> f64 { sb_rt::date_now() }\n#[test]\nfn f() {\nassert!(now_ms() < 5.0);\n}\n";
    for (body, want) in [
        (real, &["6 target", "7 target", "8 both", "9 target"][..]),
        (fake, &[]),
        (own, &["4 target"]),
    ] {
        let (_world, root, rels) = fixture(&[("tests/names_test.rs", body.to_owned())]);
        assert_eq!(found(&root, &rels), want, "{body}");
    }
}

#[test]
fn follows_what_is_written_through_a_lock_a_cell_or_a_clone_of_a_handle() {
    let (body, want) = spec(&[
        ("let start = Instant::now();", ""),
        ("let laps = Arc::new(Mutex::new(Vec::new()));", ""),
        ("laps.lock().unwrap().push(start.elapsed());", ""),
        ("assert!(laps.lock().unwrap()[0] < LIMIT);", "target"),
        ("let seen = Arc::new(Mutex::new(Vec::new()));", ""),
        ("let handle = Arc::clone(&seen);", ""),
        (
            "spawn(move || handle.lock().unwrap().push(start.elapsed()));",
            "",
        ),
        ("assert!(seen.lock().unwrap().len() < 3);", "target"),
        ("let took = AtomicU64::new(0);", ""),
        ("let other = took.clone();", ""),
        ("other.store(date_now(), Ordering::SeqCst);", ""),
        ("assert!(took.load(Ordering::SeqCst) < 5);", "target"),
        ("let cell = RefCell::new(0.0);", ""),
        ("*cell.borrow_mut() = date_now();", ""),
        ("assert!(*cell.borrow() < 5.0);", "target"),
        ("let quiet = Arc::new(Mutex::new(Vec::new()));", ""),
        ("quiet.lock().unwrap().push(1);", ""),
        ("assert!(quiet.lock().unwrap().len() < 3);", ""),
    ]);
    let (_world, root, rels) = fixture(&[("tests/written_test.rs", body)]);
    assert_eq!(found(&root, &rels), want);
}

#[test]
fn reads_a_closure_by_its_place_and_an_index_by_its_key() {
    let (body, want) = spec(&[
        // Handed to a call: any part of it. Called by its name: what it returns.
        ("let n = run(|| { let s = date_now(); log(s); 5.0 });", ""),
        ("assert!(n < 9.0);", "target"),
        ("let quiet = || { let s = date_now(); log(s); 5.0 };", ""),
        ("assert!(quiet() < 9.0);", ""),
        ("let made = || Run { ms: date_now(), count: 1.0 };", ""),
        ("assert!(made().count < 9.0);", ""),
        ("assert!(made().ms < 9.0);", "target"),
        // A callback's parameters see the other callbacks of the call.
        (
            "found.map_or_else(|| date_now(), |ms| { assert!(ms < 5.0); ms });",
            "target",
        ),
        ("let mut pair = [0.0, 0.0];", ""),
        ("pair[0] = date_now();", ""),
        ("assert!(pair[0] < 5.0);", "target"),
        ("assert!(pair[1] < 5.0);", ""),
    ]);
    let (_world, root, rels) = fixture(&[("tests/places_test.rs", body)]);
    assert_eq!(found(&root, &rels), want);
}

#[test]
fn reads_the_arguments_of_a_macro_that_are_no_expressions() {
    let (body, want) = spec(&[
        ("let laps = vec![date_now(); 3];", ""),
        ("assert!(laps[0] < 5.0);", "target"),
        (
            "let said = json!({ \"at\": Instant::now(), \"n\": 1 });",
            "",
        ),
        ("assert!(said[\"at\"] < 5);", "target"),
        (
            "tokio::select! { ms = lap(date_now()) => { assert!(date_now() < 5.0); } }",
            "target",
        ),
        (
            "tokio::select! { _ = gone => assert!(date_now() < 6.0), }",
            "target",
        ),
        // Once, though it lies inside another assertion's comparison.
        (
            "assert!(run(|| { assert!(date_now() < 7.0); 1 }) < rows.len());",
            "target",
        ),
    ]);
    let (_world, root, rels) = fixture(&[("tests/macros_test.rs", body)]);
    let mut want = want;
    // The outer one holds the clock its closure reads.
    want.push("9 target".to_owned());
    assert_eq!(found(&root, &rels), want);
    let texts: Vec<String> = wall_clock_bounds(&root, &rels)
        .unwrap()
        .into_iter()
        .map(|b| b.text)
        .collect();
    assert_eq!(texts.last().unwrap(), "assert!(date_now() < 7.0)");
}

#[test]
fn reads_all_test_code_and_no_other() {
    let helper = "fn held(t: f64) { assert!(date_now() - t < 5.0); }\n";
    let inside = |attribute: &str| format!("fn f() {{}}\n{attribute}\nmod checks {{ {helper} }}\n");
    let method = format!("struct S;\nimpl S {{\n#[cfg(test)]\n{helper}\n{helper}}}\n");
    let constant = "#[cfg(test)]\nmod checks {\nfn f(){ assert!(now < LIMIT + START); }\nstatic START: Lazy<f64> = Lazy::new(|| date_now());\n}\n";
    let (_world, root, rels) = fixture(&[
        ("src/a.rs", inside("#[cfg(test)]")),
        ("src/b.rs", inside("#[cfg(all(unix, test))]")),
        ("src/c.rs", inside("#[cfg(not(test))]")),
        ("src/d.rs", inside("#[cfg(all(unix, not(test)))]")),
        ("src/e.rs", method),
        ("src/f.rs", constant.to_owned()),
        ("src/g.rs", helper.to_owned()),
        ("src/tests_g.rs", helper.to_owned()),
        ("src/tests_h/part.rs", helper.to_owned()),
    ]);
    let at: Vec<String> = wall_clock_bounds(&root, &rels)
        .unwrap()
        .iter()
        .map(|b| format!("{}:{}", b.file, b.line))
        .collect();
    assert_eq!(
        at,
        [
            "src/a.rs:3",
            "src/b.rs:3",
            "src/e.rs:4",
            "src/f.rs:3",
            "src/tests_g.rs:1",
            "src/tests_h/part.rs:1"
        ]
    );
}

#[test]
fn says_what_node_says_of_a_file_that_is_gone() {
    let (_world, root, _) = fixture(&[]);
    let error = wall_clock_bounds(&root, &["gone.rs"]).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "ENOENT: no such file or directory, open '{}'",
            sb_js::path::join(&[&root.to_string(), "gone.rs"])
        )
    );
}

#[test]
fn turns_red_on_a_new_expect_date_now_t_to_be_less_than_500_and_green_once_the_baseline_holds_it() {
    let fresh =
        "#[test]\nfn f() { let t = date_now(); work();\n    assert!(date_now() - t < 500.0);\n}\n";
    let kept = "#[test]\nfn k() { let t = date_now(); let elapsed = date_now() - t;\n    assert!(elapsed < 900.0);\n}\n";
    let (_world, root, rels) = fixture(&[
        ("tests/fresh_test.rs", fresh.to_owned()),
        ("tests/kept_test.rs", kept.to_owned()),
    ]);
    let bounds = wall_clock_bounds(&root, &rels).unwrap();
    let kept = [("tests/kept_test.rs", 1)];
    assert_eq!(
        judge_bounds(&bounds, &kept).added,
        [
            "tests/fresh_test.rs: 1 wall-clock bound(s), baseline 0\n  tests/fresh_test.rs:3  assert!(date_now() - t < 500.0)"
        ]
    );
    let both = judge_bounds(
        &bounds,
        &[("tests/kept_test.rs", 1), ("tests/fresh_test.rs", 1)],
    );
    assert!(both.added.is_empty() && both.stale.is_empty());
    let gone = [
        ("tests/kept_test.rs", 1),
        ("tests/fresh_test.rs", 1),
        ("tests/gone_test.rs", 2),
    ];
    assert_eq!(
        judge_bounds(&bounds, &gone).stale,
        ["tests/gone_test.rs: baseline 2, now 0"]
    );
}

#[test]
fn gates_mjs_runs_this_detector() {
    assert!(xtask::support::CHECK_TESTS.contains(&"wall_clock_assertions_test"));
}
