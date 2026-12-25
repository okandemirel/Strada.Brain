//! The cases of `src/dashboard/metrics.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_records::dashboard::metrics::{DashboardSnapshot, MemoryStats, MetricsCollector};

fn count(counts: &Object, name: &str) -> Option<f64> {
    counts.get(name).and_then(Value::as_number)
}

fn providers(snap: &DashboardSnapshot) -> Vec<&str> {
    snap.recent_token_usage
        .iter()
        .map(|u| u.provider.as_str())
        .collect()
}

fn call(mc: &MetricsCollector, name: &str, duration_ms: f64, success: bool) {
    mc.record_tool_call(name, duration_ms, success, None)
        .unwrap();
}

#[test]
fn starts_with_zero_counters() {
    let snap = MetricsCollector::new().get_snapshot(None);
    assert_eq!(snap.total_messages, 0.0);
    assert_eq!(snap.total_tokens.input, 0.0);
    assert_eq!(snap.total_tokens.output, 0.0);
    assert_eq!(snap.active_sessions, 0.0);
}

#[test]
fn records_messages() {
    let mc = MetricsCollector::new();
    mc.record_message();
    mc.record_message();
    assert_eq!(mc.get_snapshot(None).total_messages, 2.0);
}

#[test]
fn accumulates_token_usage() {
    let mc = MetricsCollector::new();
    mc.record_token_usage(100.0, 50.0, "claude");
    mc.record_token_usage(200.0, 80.0, "claude");
    let snap = mc.get_snapshot(None);
    assert_eq!(snap.total_tokens.input, 300.0);
    assert_eq!(snap.total_tokens.output, 130.0);
    assert_eq!(snap.provider_name, "claude");
}

#[test]
fn keeps_recent_token_usage_entries() {
    let mc = MetricsCollector::new();
    mc.record_token_usage(100.0, 50.0, "claude");
    mc.record_token_usage(200.0, 80.0, "openai");
    assert_eq!(providers(&mc.get_snapshot(None)), ["claude", "openai"]);
}

#[test]
fn records_tool_calls_and_errors() {
    let mc = MetricsCollector::new();
    call(&mc, "file_read", 10.0, true);
    call(&mc, "file_read", 15.0, true);
    call(&mc, "file_write", 50.0, false);
    let snap = mc.get_snapshot(None);
    assert_eq!(count(&snap.tool_call_counts, "file_read"), Some(2.0));
    assert_eq!(count(&snap.tool_call_counts, "file_write"), Some(1.0));
    assert_eq!(count(&snap.tool_error_counts, "file_write"), Some(1.0));
    assert_eq!(count(&snap.tool_error_counts, "file_read"), None);
}

#[test]
fn keeps_a_credential_in_a_failed_tools_output_out_of_every_error_reader() {
    let mc = MetricsCollector::new();
    // Built, not literal, so no scanner mistakes the fixture for a live key.
    let pat = format!("ghp_{}", "a1".repeat(18));
    let gcp = format!("AIza{}c", "b2".repeat(17));
    let output = format!(
        "$ git push https://x-access-token:{pat}@github.com/o/r.git\nfetch https://maps.example/api?key={gcp}"
    );
    mc.record_tool_call(
        "shell_exec",
        5.0,
        false,
        Some(&JsString::from(output.as_str())),
    )
    .unwrap();
    let snapshot = mc.get_snapshot(None).to_value();
    let from_snapshot = json::stringify(snapshot.get("recentToolErrors").unwrap()).unwrap();
    let from_recent: String = mc
        .get_recent_tool_errors()
        .iter()
        .flat_map(|(_, errors)| errors.borrow().clone())
        .map(|e| e.message.to_string_lossy())
        .collect();
    for served in [from_snapshot, from_recent] {
        assert!(!served.contains(&pat));
        assert!(!served.contains(&gcp));
        assert!(served.contains("[REDACTED_GITHUB_TOKEN]"), "{served}");
    }
}

#[test]
fn tracks_active_sessions() {
    let mc = MetricsCollector::new();
    mc.set_active_sessions(5.0);
    assert_eq!(mc.get_snapshot(None).active_sessions, 5.0);
}

fn memory(total_entries: f64, has_analysis_cache: bool) -> MemoryStats {
    MemoryStats {
        total_entries,
        has_analysis_cache,
    }
}

#[test]
fn includes_memory_stats_when_provided() {
    let stats = memory(42.0, true);
    let snap = MetricsCollector::new().get_snapshot(Some(stats));
    assert_eq!(snap.memory_stats, Some(stats));
}

#[test]
fn tracks_uptime() {
    let snap = MetricsCollector::new().get_snapshot(None);
    assert!(snap.uptime >= 0.0 && snap.uptime < 1000.0);
}

#[test]
fn caps_recent_token_usage_at_100_entries() {
    let mc = MetricsCollector::new();
    for i in 0..110 {
        mc.record_token_usage(10.0, 5.0, format!("provider-{i}"));
    }
    let snap = mc.get_snapshot(None);
    assert_eq!(snap.recent_token_usage.len(), 100);
    assert_eq!(providers(&snap)[0], "provider-10");
    assert_eq!(providers(&snap)[99], "provider-109");
}

#[test]
fn does_not_exceed_100_entries_even_after_many_small_bursts() {
    let mc = MetricsCollector::new();
    for _ in 0..100 {
        mc.record_token_usage(1.0, 1.0, "burst");
    }
    assert_eq!(mc.get_snapshot(None).recent_token_usage.len(), 100);
    mc.record_token_usage(1.0, 1.0, "overflow");
    let snap = mc.get_snapshot(None);
    assert_eq!(snap.recent_token_usage.len(), 100);
    assert_eq!(providers(&snap)[99], "overflow");
}

#[test]
fn still_accumulates_total_tokens_when_recent_entries_are_evicted() {
    let mc = MetricsCollector::new();
    for _ in 0..150 {
        mc.record_token_usage(10.0, 5.0, "p");
    }
    let snap = mc.get_snapshot(None);
    assert_eq!(snap.recent_token_usage.len(), 100);
    assert_eq!(snap.total_tokens.input, 1500.0);
    assert_eq!(snap.total_tokens.output, 750.0);
}

fn security(mc: &MetricsCollector) -> (f64, f64) {
    let stats = mc.get_snapshot(None).security_stats.unwrap();
    (stats.secrets_sanitized, stats.tools_blocked)
}

#[test]
fn records_secret_sanitized_events_with_default_count() {
    let mc = MetricsCollector::new();
    mc.record_secret_sanitized(None);
    mc.record_secret_sanitized(None);
    assert_eq!(security(&mc).0, 2.0);
}

#[test]
fn records_secret_sanitized_events_with_explicit_count() {
    let mc = MetricsCollector::new();
    mc.record_secret_sanitized(Some(5.0));
    mc.record_secret_sanitized(Some(3.0));
    assert_eq!(security(&mc).0, 8.0);
}

#[test]
fn records_secret_sanitized_with_count_of_zero() {
    let mc = MetricsCollector::new();
    mc.record_secret_sanitized(Some(0.0));
    assert_eq!(security(&mc).0, 0.0);
}

#[test]
fn records_tool_blocked_events() {
    let mc = MetricsCollector::new();
    for _ in 0..3 {
        mc.record_tool_blocked();
    }
    assert_eq!(security(&mc).1, 3.0);
}

#[test]
fn security_stats_start_at_zero() {
    assert_eq!(security(&MetricsCollector::new()), (0.0, 0.0));
}

#[test]
fn returns_null_memory_stats_when_no_argument_is_passed() {
    assert_eq!(
        MetricsCollector::new().get_snapshot(None).memory_stats,
        None
    );
}

/// The port has one absent argument; its JSON is the `null` the original serves.
#[test]
fn returns_null_memory_stats_when_undefined_is_passed_explicitly() {
    let snap = MetricsCollector::new().get_snapshot(None).to_value();
    assert_eq!(snap.get("memoryStats"), Some(&Value::Null));
}

#[test]
fn returns_provided_memory_stats_with_zero_entries() {
    let stats = memory(0.0, false);
    let snap = MetricsCollector::new().get_snapshot(Some(stats));
    assert_eq!(snap.memory_stats, Some(stats));
}

#[test]
fn returns_a_defensive_copy_of_recent_token_usage() {
    let mc = MetricsCollector::new();
    mc.record_token_usage(100.0, 50.0, "test");
    let first = mc.get_snapshot(None);
    let second = mc.get_snapshot(None);
    assert_eq!(first.recent_token_usage, second.recent_token_usage);
    assert!(!std::ptr::eq(
        first.recent_token_usage.as_ptr(),
        second.recent_token_usage.as_ptr()
    ));
}

#[test]
fn defaults_read_only_mode_to_false() {
    assert!(!MetricsCollector::new().get_snapshot(None).read_only_mode);
}

#[test]
fn reflects_read_only_mode_changes_in_snapshot() {
    let mc = MetricsCollector::new();
    mc.set_read_only_mode(true);
    assert!(mc.get_snapshot(None).read_only_mode);
    mc.set_read_only_mode(false);
    assert!(!mc.get_snapshot(None).read_only_mode);
}

#[test]
fn defaults_provider_name_to_unknown() {
    assert_eq!(
        MetricsCollector::new().get_snapshot(None).provider_name,
        "unknown"
    );
}

#[test]
fn updates_provider_name_to_last_recorded_provider() {
    let mc = MetricsCollector::new();
    mc.record_token_usage(10.0, 5.0, "openai");
    mc.record_token_usage(20.0, 10.0, "gemini");
    assert_eq!(mc.get_snapshot(None).provider_name, "gemini");
}

#[test]
fn get_start_time_returns_a_reasonable_epoch_timestamp() {
    let before = sb_rt::date_now();
    let mc = MetricsCollector::new();
    let after = sb_rt::date_now();
    assert!(mc.get_start_time() >= before && mc.get_start_time() <= after);
}

#[test]
fn handles_interleaved_operations_across_all_recording_methods() {
    let mc = MetricsCollector::new();
    mc.record_message();
    mc.record_token_usage(100.0, 50.0, "claude");
    call(&mc, "exec", 30.0, true);
    mc.record_secret_sanitized(Some(2.0));
    mc.record_tool_blocked();
    mc.record_message();
    mc.record_token_usage(200.0, 80.0, "openai");
    call(&mc, "exec", 10.0, false);
    mc.record_secret_sanitized(None);
    mc.record_tool_blocked();
    mc.set_active_sessions(3.0);
    let snap = mc.get_snapshot(None);
    assert_eq!(snap.total_messages, 2.0);
    assert_eq!(snap.total_tokens.input, 300.0);
    assert_eq!(snap.total_tokens.output, 130.0);
    assert_eq!(snap.recent_token_usage.len(), 2);
    assert_eq!(count(&snap.tool_call_counts, "exec"), Some(2.0));
    assert_eq!(count(&snap.tool_error_counts, "exec"), Some(1.0));
    assert_eq!(security(&mc), (3.0, 2.0));
    assert_eq!(snap.active_sessions, 3.0);
    assert_eq!(snap.provider_name, "openai");
}

/// The original queues fifty microtasks on its one thread; the port's collector is `!Send`
/// and its recorders are synchronous, so the same fifty run in turn.
#[test]
fn handles_concurrent_style_recording_without_corruption() {
    let mc = Rc::new(MetricsCollector::new());
    let done = Rc::clone(&mc);
    sb_rt::run(async move {
        let started: Vec<_> = (0..50)
            .map(|i| {
                let mc = Rc::clone(&done);
                sb_rt::start(async move {
                    mc.record_message();
                    mc.record_token_usage(10.0, 5.0, format!("p-{i}"));
                    call(&mc, &format!("tool-{}", i % 5), 10.0, i % 3 != 0);
                })
            })
            .collect();
        for one in started {
            one.await;
        }
    })
    .unwrap();
    let snap = mc.get_snapshot(None);
    assert_eq!(snap.total_messages, 50.0);
    assert_eq!(snap.total_tokens.input, 500.0);
    assert_eq!(snap.total_tokens.output, 250.0);
    assert_eq!(snap.recent_token_usage.len(), 50);
    assert_eq!(snap.tool_call_counts.len(), 5);
}

#[test]
fn tracks_errors_independently_per_tool_name() {
    let mc = MetricsCollector::new();
    call(&mc, "read", 5.0, true);
    call(&mc, "read", 5.0, false);
    call(&mc, "write", 10.0, false);
    call(&mc, "write", 10.0, false);
    call(&mc, "delete", 15.0, true);
    let snap = mc.get_snapshot(None);
    let calls = |name| count(&snap.tool_call_counts, name);
    let errors = |name| count(&snap.tool_error_counts, name);
    assert_eq!(calls("read"), Some(2.0));
    assert_eq!(calls("write"), Some(2.0));
    assert_eq!(calls("delete"), Some(1.0));
    assert_eq!(errors("read"), Some(1.0));
    assert_eq!(errors("write"), Some(2.0));
    assert_eq!(errors("delete"), None);
}

#[test]
fn snapshot_is_not_affected_by_subsequent_mutations() {
    let mc = MetricsCollector::new();
    mc.record_message();
    mc.record_token_usage(100.0, 50.0, "claude");
    let snap = mc.get_snapshot(None);
    mc.record_message();
    mc.record_message();
    mc.record_token_usage(200.0, 100.0, "openai");
    assert_eq!(snap.total_messages, 1.0);
    assert_eq!(snap.total_tokens.input, 100.0);
    assert_eq!(snap.recent_token_usage.len(), 1);
    assert_eq!(snap.provider_name, "claude");
}
