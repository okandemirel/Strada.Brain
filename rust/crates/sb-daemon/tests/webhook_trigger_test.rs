//! `daemon/triggers/webhook-trigger.test.ts`. The original's `getPendingEvents` is not
//! ported (nothing but its tests reads it), so the buffer is seen through the summary.

#![allow(clippy::unwrap_used)]

mod triggers_b;

use sb_contracts::daemon::daemon_types::{ITrigger, TriggerState, TriggerType};
use sb_daemon::daemon::triggers::webhook_trigger::{
    RateLimit, WebhookAuth, WebhookRateLimiter, WebhookTrigger, parse_rate_limit,
    validate_webhook_auth,
};
use sb_js::json::{Object, Value};
use sb_rt::date_now;
use triggers_b::world;

fn trigger() -> WebhookTrigger {
    WebhookTrigger::new("test-webhook", &"Process incoming events".into(), None)
}

fn push(t: &WebhookTrigger, action: &str, source: Option<&str>) {
    t.push_event(action.into(), source.map(Into::into), None);
}

fn fires(t: &WebhookTrigger) -> bool {
    t.should_fire(date_now()).unwrap()
}

fn description(t: &WebhookTrigger) -> String {
    t.metadata().description.to_string_lossy()
}

/// What a fire would say of the buffer now.
fn preview(t: &WebhookTrigger) -> String {
    let preview = t.preview_fire_description(date_now()).unwrap().unwrap();
    preview.to_string_lossy()
}

#[test]
fn webhook_trigger_metadata_has_correct_name_type_and_initial_description() {
    world(async {
        let t = trigger();
        assert_eq!(t.metadata().name, "test-webhook");
        assert_eq!(t.metadata().r#type, TriggerType::Webhook);
        assert_eq!(description(&t), "Process incoming events");
    });
}

#[test]
fn webhook_trigger_preview_fire_description_returns_exactly_what_on_fired_will_publish_without_draining_audited_2026_09_02()
 {
    world(async {
        let t = trigger();
        push(&t, "build finished", Some("ci"));
        push(&t, "deploy done", Some("ci"));

        let seen = preview(&t);
        assert!(preview(&t).contains("2 event(s)"));
        assert_eq!(description(&t), "Process incoming events");

        t.on_fired(date_now()).unwrap();
        assert_eq!(description(&t), seen);
        assert!(seen.contains("build finished"));
        assert!(seen.contains("2 event(s)"));
    });
}

#[test]
fn webhook_trigger_carries_the_heartbeat_md_cooldown_into_metadata_and_keeps_it_across_on_fired_audited_2026_09_02()
 {
    world(async {
        let t = WebhookTrigger::new("ci-hook", &"Process incoming events".into(), Some(3600.0));
        assert_eq!(t.metadata().cooldown_seconds, Some(3600.0));
        push(&t, "build finished", Some("ci"));
        t.on_fired(date_now()).unwrap();
        assert_eq!(t.metadata().cooldown_seconds, Some(3600.0));
    });
}

#[test]
fn webhook_trigger_should_fire_returns_false_when_no_events_pushed() {
    world(async {
        assert!(!fires(&trigger()));
    });
}

#[test]
fn webhook_trigger_should_fire_returns_true_after_push_event() {
    world(async {
        let t = trigger();
        push(&t, "deploy", Some("github"));
        assert!(fires(&t));
    });
}

#[test]
fn webhook_trigger_push_event_with_action_source_and_context() {
    world(async {
        let t = trigger();
        let mut context = Object::new();
        context.insert("branch", "main");
        t.push_event(
            "build".into(),
            Some("ci".into()),
            Some(Value::Object(context)),
        );
        assert!(fires(&t));
    });
}

#[test]
fn webhook_trigger_multiple_push_events_accumulate_in_buffer() {
    world(async {
        let t = trigger();
        push(&t, "deploy", None);
        push(&t, "test", None);
        push(&t, "lint", None);
        assert!(preview(&t).contains("3 event(s)"));
    });
}

#[test]
fn webhook_trigger_on_fired_drains_buffer_so_should_fire_returns_false() {
    world(async {
        let t = trigger();
        push(&t, "deploy", Some("github"));
        assert!(fires(&t));
        t.on_fired(date_now()).unwrap();
        assert!(!fires(&t));
    });
}

#[test]
fn webhook_trigger_on_fired_updates_metadata_description_with_webhook_details() {
    world(async {
        let t = trigger();
        push(&t, "deploy", Some("github"));
        push(&t, "test", Some("ci"));
        t.on_fired(date_now()).unwrap();
        assert!(description(&t).contains("Webhook received"));
        assert!(description(&t).contains("2 event(s)"));
    });
}

#[test]
fn webhook_trigger_on_fired_single_event_includes_action_and_source_in_description() {
    world(async {
        let t = trigger();
        push(&t, "deploy", Some("github"));
        t.on_fired(date_now()).unwrap();
        assert!(description(&t).contains("deploy"));
        assert!(description(&t).contains("github"));
    });
}

#[test]
fn webhook_trigger_on_fired_with_no_events_is_a_no_op() {
    world(async {
        let t = trigger();
        let before = description(&t);
        t.on_fired(date_now()).unwrap();
        assert_eq!(description(&t), before);
    });
}

#[test]
fn webhook_trigger_get_next_run_returns_null_event_driven() {
    world(async {
        assert_eq!(trigger().get_next_run().unwrap(), None);
    });
}

#[test]
fn webhook_trigger_get_state_returns_active() {
    world(async {
        assert_eq!(trigger().get_state(), TriggerState::Active);
    });
}

#[test]
fn webhook_trigger_dispose_clears_pending_events() {
    world(async {
        let t = trigger();
        push(&t, "deploy", None);
        assert!(fires(&t));
        t.dispose().unwrap().await.unwrap();
        assert!(!fires(&t));
    });
}

#[test]
fn webhook_trigger_dispose_is_idempotent() {
    world(async {
        let t = trigger();
        push(&t, "deploy", None);
        t.dispose().unwrap().await.unwrap();
        t.dispose().unwrap().await.unwrap();
        assert!(!fires(&t));
    });
}

#[test]
fn webhook_trigger_drops_events_when_buffer_reaches_max_pending_1000() {
    world(async {
        let t = trigger();
        for i in 0..1001 {
            push(&t, &format!("event-{i}"), None);
        }
        assert!(preview(&t).contains(". 1000 event(s)."));
    });
}

#[test]
fn webhook_trigger_accepts_events_again_after_drain_on_fired_when_buffer_was_full() {
    world(async {
        let t = trigger();
        for i in 0..1000 {
            push(&t, &format!("event-{i}"), None);
        }
        t.on_fired(date_now()).unwrap();
        push(&t, "new-event", None);
        assert!(preview(&t).starts_with("Webhook received: new-event. 1 event(s)."));
    });
}

#[test]
fn webhook_trigger_on_fired_description_omits_source_when_source_is_undefined() {
    world(async {
        let t = trigger();
        push(&t, "deploy", None);
        t.on_fired(date_now()).unwrap();
        assert!(description(&t).contains("deploy"));
        assert!(!description(&t).contains("from "));
    });
}

#[test]
fn webhook_trigger_get_pending_events_returns_copy_of_pending_events() {
    world(async {
        let t = trigger();
        push(&t, "a", None);
        push(&t, "b", None);
        assert!(preview(&t).starts_with("Webhook received: a. 2 event(s)."));
    });
}

#[test]
fn webhook_trigger_push_event_records_source_as_undefined_when_not_provided() {
    world(async {
        let t = trigger();
        push(&t, "deploy", None);
        assert!(preview(&t).starts_with("Webhook received: deploy. 1 event(s)."));
    });
}

const fn rate(max_requests: f64, window_ms: f64) -> RateLimit {
    RateLimit {
        max_requests,
        window_ms,
    }
}

#[test]
fn webhook_rate_limiter_parse_rate_limit_parses_10_min_correctly() {
    assert_eq!(parse_rate_limit("10/min"), rate(10.0, 60_000.0));
}

#[test]
fn webhook_rate_limiter_parse_rate_limit_parses_100_hour_correctly() {
    assert_eq!(parse_rate_limit("100/hour"), rate(100.0, 3_600_000.0));
}

#[test]
fn webhook_rate_limiter_parse_rate_limit_defaults_to_10_min_for_invalid_input() {
    assert_eq!(parse_rate_limit("invalid"), rate(10.0, 60_000.0));
}

#[test]
fn webhook_rate_limiter_under_limit_requests_are_allowed() {
    world(async {
        let limiter = WebhookRateLimiter::new(3.0, 60_000.0);
        let now = date_now();
        for i in 0..3 {
            assert!(limiter.is_allowed(now + f64::from(i), "global"));
        }
    });
}

#[test]
fn webhook_rate_limiter_at_limit_request_is_denied() {
    world(async {
        let limiter = WebhookRateLimiter::new(3.0, 60_000.0);
        let now = date_now();
        for i in 0..3 {
            limiter.is_allowed(now + f64::from(i), "global");
        }
        assert!(!limiter.is_allowed(now + 3.0, "global"));
    });
}

#[test]
fn webhook_rate_limiter_window_reset_allows_new_requests_after_window_expires() {
    world(async {
        let limiter = WebhookRateLimiter::new(2.0, 1000.0);
        let now = date_now();
        limiter.is_allowed(now, "global");
        limiter.is_allowed(now + 1.0, "global");
        assert!(!limiter.is_allowed(now + 2.0, "global"));
        assert!(limiter.is_allowed(now + 1001.0, "global"));
    });
}

#[test]
fn webhook_rate_limiter_sliding_window_only_counts_recent_timestamps() {
    world(async {
        let limiter = WebhookRateLimiter::new(2.0, 1000.0);
        let now = date_now();
        limiter.is_allowed(now, "global");
        limiter.is_allowed(now + 500.0, "global");
        assert!(limiter.is_allowed(now + 1001.0, "global"));
        assert!(!limiter.is_allowed(now + 1002.0, "global"));
        assert!(limiter.is_allowed(now + 1502.0, "global"));
    });
}

#[test]
fn webhook_rate_limiter_parse_rate_limit_parses_5_sec_correctly() {
    assert_eq!(parse_rate_limit("5/sec"), rate(5.0, 1_000.0));
}

#[test]
fn webhook_rate_limiter_per_source_isolation_one_source_cannot_exhaust_another_s_limit() {
    world(async {
        let limiter = WebhookRateLimiter::new(2.0, 60_000.0);
        let now = date_now();
        limiter.is_allowed(now, "source-a");
        limiter.is_allowed(now + 1.0, "source-a");
        assert!(!limiter.is_allowed(now + 2.0, "source-a"));
        assert!(limiter.is_allowed(now + 3.0, "source-b"));
    });
}

#[test]
fn webhook_rate_limiter_cleanup_removes_stale_per_source_windows() {
    world(async {
        let limiter = WebhookRateLimiter::new(10.0, 1000.0);
        let now = date_now();
        limiter.is_allowed(now, "stale-source");
        limiter.is_allowed(now, "fresh-source");
        limiter.cleanup(now + 1001.0);
        assert!(limiter.is_allowed(now + 1001.0, "stale-source"));
        assert!(limiter.is_allowed(now + 1001.0, "fresh-source"));
    });
}

#[test]
fn webhook_rate_limiter_cleanup_does_not_remove_sources_with_recent_timestamps() {
    world(async {
        let limiter = WebhookRateLimiter::new(2.0, 1000.0);
        let now = date_now();
        limiter.is_allowed(now, "active");
        limiter.is_allowed(now, "active");
        limiter.cleanup(now + 500.0);
        assert!(!limiter.is_allowed(now + 500.0, "active"));
    });
}

#[test]
fn webhook_rate_limiter_default_source_is_global_when_not_specified() {
    // The source argument is not optional here: the original's default is `"global"`.
    world(async {
        let limiter = WebhookRateLimiter::new(1.0, 60_000.0);
        let now = date_now();
        limiter.is_allowed(now, "global");
        assert!(!limiter.is_allowed(now + 1.0, "global"));
        assert!(limiter.is_allowed(now + 2.0, "other"));
    });
}

fn status(result: WebhookAuth) -> (bool, Option<u16>) {
    (result.valid, result.status)
}

#[test]
fn webhook_auth_valid_webhook_secret_is_accepted() {
    let result = validate_webhook_auth(Some("my-secret"), None, Some("my-secret"), None);
    assert!(result.valid);
}

#[test]
fn webhook_auth_invalid_webhook_secret_is_rejected() {
    let result = validate_webhook_auth(Some("wrong"), None, Some("my-secret"), None);
    assert_eq!(status(result), (false, Some(401)));
}

#[test]
fn webhook_auth_dashboard_token_accepted_when_webhook_secret_not_configured() {
    let result = validate_webhook_auth(None, Some("Bearer dash-token"), None, Some("dash-token"));
    assert!(result.valid);
}

#[test]
fn webhook_auth_no_auth_configured_returns_403() {
    let result = validate_webhook_auth(None, None, None, None);
    assert_eq!(status(result), (false, Some(403)));
}

#[test]
fn webhook_auth_webhook_secret_takes_priority_over_dashboard_token() {
    let result = validate_webhook_auth(
        Some("my-secret"),
        Some("Bearer dash-token"),
        Some("my-secret"),
        Some("dash-token"),
    );
    assert!(result.valid);
}

#[test]
fn webhook_auth_webhook_secret_comparison_uses_timing_safe_equals() {
    let result = validate_webhook_auth(
        Some("a"),
        None,
        Some("very-long-secret-that-is-different-length"),
        None,
    );
    assert!(!result.valid);
}

#[test]
fn webhook_auth_empty_webhook_secret_header_is_rejected() {
    let result = validate_webhook_auth(Some(""), None, Some("my-secret"), None);
    assert!(!result.valid);
}

#[test]
fn webhook_auth_empty_dashboard_bearer_token_is_rejected_safely() {
    let result = validate_webhook_auth(None, Some("Bearer "), None, Some("dash-token"));
    assert_eq!(status(result), (false, Some(401)));
}

#[test]
fn webhook_auth_authorization_header_without_bearer_prefix_is_accepted_as_raw_token() {
    let result = validate_webhook_auth(None, Some("dash-token"), None, Some("dash-token"));
    assert!(result.valid);
}

#[test]
fn webhook_auth_returns_401_when_auth_is_configured_but_no_credentials_provided() {
    let result = validate_webhook_auth(None, None, Some("my-secret"), None);
    assert_eq!(result.message, Some("Authentication required"));
    assert_eq!(status(result), (false, Some(401)));
}

#[test]
fn webhook_auth_returns_401_when_dashboard_token_configured_but_no_auth_header() {
    let result = validate_webhook_auth(None, None, None, Some("dash-token"));
    assert_eq!(result.message, Some("Authentication required"));
    assert_eq!(status(result), (false, Some(401)));
}
