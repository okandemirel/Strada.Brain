//! `src/common/fetch-with-retry.test.ts`.

#![allow(clippy::unwrap_used, clippy::panic)]

mod stub;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_net::common::fetch_with_retry::{
    BackoffInfo, FetchWithRetryOptions, configure_provider_concurrency, fetch_with_retry,
};
use sb_net::net::{RequestInit, Response, Thrown};
use sb_rt::{AbortController, AbortReason, AbortSignal, date_now, set_timeout, sleep, start};
use stub::{Spy, Stream, on_fake_timers, on_real_timers, response, streaming};

const API: &str = "https://example.com/api";

fn options(caller: &str) -> FetchWithRetryOptions {
    FetchWithRetryOptions {
        caller_name: Some(caller.to_owned()),
        ..FetchWithRetryOptions::default()
    }
}

/// `{ maxRetries, baseDelayMs, callerName }`.
fn retrying(caller: &str, max_retries: f64, base_delay_ms: f64) -> FetchWithRetryOptions {
    FetchWithRetryOptions {
        max_retries: Some(max_retries),
        base_delay_ms: Some(base_delay_ms),
        ..options(caller)
    }
}

fn quota_options(caller: &str) -> FetchWithRetryOptions {
    FetchWithRetryOptions {
        max_delay_ms: Some(60_000.0),
        ..retrying(caller, 3.0, 500.0)
    }
}

fn method(name: &str) -> RequestInit {
    RequestInit {
        method: Some(name.to_owned()),
        ..RequestInit::default()
    }
}

fn with_signal(name: &str, signal: &AbortSignal) -> RequestInit {
    RequestInit {
        signal: Some(signal.clone()),
        ..method(name)
    }
}

async fn get(spy: &Rc<Spy>, opts: FetchWithRetryOptions) -> Result<Response, Thrown> {
    fetch_with_retry(spy.clone(), API.to_owned(), method("GET"), opts).await
}

fn ok() -> Result<Response, Thrown> {
    Ok(response(200, &[], "ok"))
}

fn limited(body: &str, retry_after: &str) -> Result<Response, Thrown> {
    Ok(response(429, &[("retry-after", retry_after)], body))
}

/// `onBackoff: (info) => calls.push(info)`.
fn recording(opts: &mut FetchWithRetryOptions) -> Rc<RefCell<Vec<BackoffInfo>>> {
    let calls: Rc<RefCell<Vec<BackoffInfo>>> = Rc::default();
    let pushed = calls.clone();
    opts.on_backoff = Some(Rc::new(move |info| pushed.borrow_mut().push(info)));
    calls
}

fn quota(result: Result<Response, Thrown>) -> sb_net::net::QuotaExhaustedError {
    match result {
        Err(Thrown::Quota(error)) => *error,
        other => panic!("not a quota stop: {:?}", other.map(|r| r.status)),
    }
}

// ── AbortSignal handling ───────────────────────────────────────────────────

#[test]
fn propagates_abort_immediately_when_signal_is_already_aborted() {
    on_fake_timers(async {
        let spy = Spy::new();
        let controller = AbortController::new();
        controller.abort(AbortReason::Other("Timeout".into()));
        spy.always(|_| Err(Thrown::error("The operation was aborted")));
        let opts = FetchWithRetryOptions {
            signal: Some(controller.signal().clone()),
            ..retrying("TestCaller", 3.0, 100.0)
        };
        let error = get(&spy, opts).await.err().unwrap();
        assert!(error.to_string().contains("The operation was aborted"));
        assert_eq!(spy.times(), 1);
    });
}

#[test]
fn retries_network_errors_without_passing_expired_signal_to_sleep() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.once(Err(Thrown::error("ECONNRESET")))
            .once(Err(Thrown::error("ECONNRESET")))
            .once(ok());
        let got = get(&spy, retrying("TestCaller", 3.0, 100.0)).await.unwrap();
        assert!(got.ok());
        assert_eq!(spy.times(), 3);
    });
}

#[test]
fn retries_network_errors_even_when_signal_was_provided_but_not_yet_aborted() {
    on_fake_timers(async {
        let spy = Spy::new();
        let controller = AbortController::new();
        spy.once(Err(Thrown::error("ECONNRESET"))).once(ok());
        let opts = FetchWithRetryOptions {
            signal: Some(controller.signal().clone()),
            ..retrying("TestCaller", 3.0, 100.0)
        };
        assert!(get(&spy, opts).await.unwrap().ok());
        assert_eq!(spy.times(), 2);
    });
}

#[test]
fn does_not_retry_429_5xx_sleep_with_signal_parameter() {
    on_fake_timers(async {
        let spy = Spy::new();
        let controller = AbortController::new();
        spy.once(limited("rate limited", "1")).once(ok());
        let opts = FetchWithRetryOptions {
            signal: Some(controller.signal().clone()),
            ..retrying("TestCaller", 3.0, 100.0)
        };
        assert!(get(&spy, opts).await.unwrap().ok());
        assert_eq!(spy.times(), 2);
    });
}

#[test]
fn fires_on_backoff_with_status_429_and_the_retry_after_delay_before_retrying() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.once(limited("rate limited", "2")).once(ok());
        let mut opts = retrying("TestCaller", 3.0, 100.0);
        let calls = recording(&mut opts);
        assert!(get(&spy, opts).await.unwrap().ok());
        let calls = calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!((calls[0].status, calls[0].delay_ms), (429.0, 2000.0));
    });
}

#[test]
fn throws_an_honest_rate_limited_http_429_error_when_429_retries_are_exhausted() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.always(|_| limited("too many requests", "1"));
        let error = get(&spy, retrying("OpenCode (Zen/Go)", 1.0, 100.0))
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("rate-limited (HTTP 429)"));
    });
}

// ── An outage is not a refusal ─────────────────────────────────────────────

#[test]
fn outlasts_a_network_outage_longer_than_the_status_retry_budget() {
    on_fake_timers(async {
        let spy = Spy::new();
        for _ in 0..6 {
            spy.once(Err(Thrown::error("fetch failed")));
        }
        spy.once(ok());
        let got = get(&spy, retrying("TestCaller", 3.0, 100.0)).await.unwrap();
        assert!(got.ok());
        assert_eq!(spy.times(), 7);
    });
}

#[test]
fn still_gives_up_once_the_network_budget_is_genuinely_spent() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.always(|_| Err(Thrown::error("fetch failed")));
        let opts = FetchWithRetryOptions {
            network_max_retries: Some(2.0),
            ..retrying("TestCaller", 3.0, 100.0)
        };
        let error = get(&spy, opts).await.err().unwrap();
        assert!(error.to_string().contains("fetch failed"));
        assert_eq!(spy.times(), 3);
    });
}

#[test]
fn caps_a_single_backoff_so_patience_never_becomes_a_hang() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.always(|_| Err(Thrown::error("fetch failed")));
        let opts = FetchWithRetryOptions {
            network_max_retries: Some(2.0),
            network_max_delay_ms: Some(1_000.0),
            ..retrying("T", 3.0, 10_000.0)
        };
        let started = date_now();
        let error = get(&spy, opts).await.err().unwrap();
        assert!(error.to_string().contains("fetch failed"));
        // Uncapped, the first backoff alone would be 10s.
        assert!(date_now() - started <= 3_000.0);
        assert_eq!(spy.times(), 3);
    });
}

#[test]
fn propagates_an_abort_during_a_network_backoff_instead_of_waiting_it_out() {
    on_fake_timers(async {
        let spy = Spy::new();
        let controller = AbortController::new();
        let signal = controller.signal().clone();
        spy.always(move |_| {
            Err(Thrown::error(if signal.aborted() {
                "The operation was aborted"
            } else {
                "fetch failed"
            }))
        });
        let opts = FetchWithRetryOptions {
            signal: Some(controller.signal().clone()),
            ..retrying("TestCaller", 3.0, 100.0)
        };
        let call = start(fetch_with_retry(
            spy.clone(),
            API.to_owned(),
            method("GET"),
            opts,
        ));
        controller.abort(AbortReason::Other("The operation was aborted".into()));
        let error = call.await.err().unwrap();
        assert!(error.to_string().contains("aborted"), "{error}");
    });
}

// ── The per-provider limiter ───────────────────────────────────────────────

#[test]
fn never_exceeds_the_cap_of_in_flight_calls_to_the_same_provider() {
    on_real_timers(async {
        configure_provider_concurrency(2.0);
        let spy = Spy::new();
        let (in_flight, most) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let pending: Rc<RefCell<Vec<Rc<Stream>>>> = Rc::default();
        {
            let (in_flight, most, pending) = (in_flight.clone(), most.clone(), pending.clone());
            spy.always(move |_| {
                in_flight.set(in_flight.get() + 1);
                most.set(most.get().max(in_flight.get()));
                let body = Stream::open();
                pending.borrow_mut().push(body.clone());
                Ok(streaming(body))
            });
        }
        let calls: Vec<_> = (0..6)
            .map(|_| {
                let call = start(fetch_with_retry(
                    spy.clone(),
                    API.to_owned(),
                    method("GET"),
                    options("ProviderA"),
                ));
                start(async move { call.await.unwrap().text().await.unwrap() })
            })
            .collect();
        for _ in 0..40 {
            sleep(1.0).await;
            assert!(most.get() <= 2);
            let started = std::mem::take(&mut *pending.borrow_mut());
            for body in started {
                in_flight.set(in_flight.get() - 1);
                body.release(b"ok");
            }
        }
        for call in calls {
            assert_eq!(call.await, "ok");
        }
        assert_eq!(most.get(), 2);
        assert_eq!(spy.times(), 6);
    });
}

#[test]
fn releases_a_permit_when_the_call_throws_no_leak() {
    on_real_timers(async {
        configure_provider_concurrency(1.0);
        let spy = Spy::new();
        let aborted = AbortController::new();
        aborted.abort(AbortReason::Other("boom".into()));
        spy.once(Err(Thrown::error("boom")));
        let opts = FetchWithRetryOptions {
            signal: Some(aborted.signal().clone()),
            ..options("ProviderThrow")
        };
        let error = get(&spy, opts).await.err().unwrap();
        assert!(error.to_string().contains("boom"));
        spy.once(ok());
        // With a leaked permit this would hang.
        assert!(get(&spy, options("ProviderThrow")).await.unwrap().ok());
    });
}

#[test]
fn runs_different_providers_concurrently_they_do_not_block_each_other() {
    on_real_timers(async {
        configure_provider_concurrency(1.0);
        let spy = Spy::new();
        let bodies: Rc<RefCell<Vec<Rc<Stream>>>> = Rc::default();
        {
            let bodies = bodies.clone();
            spy.always(move |_| {
                let body = Stream::open();
                bodies.borrow_mut().push(body.clone());
                Ok(streaming(body))
            });
        }
        let calls: Vec<_> = [
            ("https://a.example.com", "ProviderA"),
            ("https://b.example.com", "ProviderB"),
        ]
        .into_iter()
        .map(|(url, name)| {
            let call = start(fetch_with_retry(
                spy.clone(),
                url.to_owned(),
                method("GET"),
                options(name),
            ));
            start(async move { call.await.unwrap().text().await.unwrap() })
        })
        .collect();
        sleep(1.0).await;
        assert_eq!(
            *spy.calls.borrow(),
            ["https://a.example.com", "https://b.example.com"]
        );
        for body in bodies.borrow().iter() {
            body.release(b"ok");
        }
        for call in calls {
            assert_eq!(call.await, "ok");
        }
    });
}

// ── 429 diagnostics ────────────────────────────────────────────────────────

#[test]
fn surfaces_rate_limit_headers_truncated_body_via_on_backoff_never_auth_headers() {
    on_fake_timers(async {
        let spy = Spy::new();
        let long_body = "rate limit exceeded: ".repeat(60);
        let secret = format!("sk-{}", "secret-token-should-never-leak");
        let bearer = format!("Bearer {secret}");
        spy.once(Ok(response(
            429,
            &[
                ("retry-after", "1"),
                ("x-ratelimit-limit-requests", "60"),
                ("x-ratelimit-remaining-requests", "0"),
                ("x-ratelimit-limit-tokens", "100000"),
                ("x-ratelimit-remaining-tokens", "42"),
                ("x-concurrency-limit", "3"),
                ("authorization", &bearer),
                ("x-api-key", "sk-another-secret"),
            ],
            &long_body,
        )))
        .once(ok());
        let mut opts = retrying("OpenCode (Zen/Go)", 3.0, 100.0);
        let calls = recording(&mut opts);
        assert!(get(&spy, opts).await.unwrap().ok());
        let calls = calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].status, 429.0);
        let limit = calls[0].rate_limit.as_ref().unwrap();
        let header = |name: &str| {
            let found = limit.headers.iter().find(|(n, _)| n == name);
            found.map(|(_, v)| v.as_str())
        };
        assert_eq!(header("retry-after"), Some("1"));
        assert_eq!(header("x-ratelimit-limit-requests"), Some("60"));
        assert_eq!(header("x-ratelimit-remaining-requests"), Some("0"));
        assert_eq!(header("x-ratelimit-remaining-tokens"), Some("42"));
        assert_eq!(header("x-concurrency-limit"), Some("3"));
        assert_eq!(header("authorization"), None);
        assert_eq!(header("x-api-key"), None);
        let shown = format!("{limit:?}{}", limit.body.to_string_lossy());
        assert!(!shown.contains(&secret));
        assert!(!shown.contains("sk-another-secret"));
        assert!(limit.body.units().len() <= 500);
        assert!(limit.body.to_string_lossy().contains("rate limit exceeded"));
    });
}

#[test]
fn does_not_attach_rate_limit_diagnostics_for_a_non_429_retryable_status_503() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.once(Ok(response(503, &[], "server error"))).once(ok());
        let mut opts = retrying("TestCaller", 3.0, 100.0);
        let calls = recording(&mut opts);
        assert!(get(&spy, opts).await.unwrap().ok());
        let calls = calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].status, 503.0);
        assert!(calls[0].rate_limit.is_none());
    });
}

// ── The hard quota stop ────────────────────────────────────────────────────

const WEEKLY: &str = r#"{"error":{"type":"GoUsageLimitError","message":"Weekly usage limit reached. Resets in 3 days."}}"#;

#[test]
fn throws_a_non_retryable_quota_exhausted_error_without_exhausting_retries() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.always(|_| limited(WEEKLY, "279094"));
        quota(get(&spy, quota_options("OpenCode (Zen/Go)")).await);
        assert_eq!(spy.times(), 1);
    });
}

#[test]
fn surfaces_a_distinct_usage_quota_exhausted_resets_in_xd_reason_enriched_from_the_body() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.always(|_| limited(WEEKLY, "279094"));
        let error = quota(get(&spy, quota_options("OpenCode (Zen/Go)")).await);
        assert!(!error.retryable());
        assert_eq!(error.provider, "OpenCode (Zen/Go)");
        assert_eq!(error.retry_after_ms, 279_094_000.0);
        let said = error.message.to_string_lossy();
        assert!(said.contains("usage quota exhausted (resets in ~3d)"));
        assert!(said.contains("Weekly usage limit reached"));
        assert!(!said.contains("rate-limited") && !said.contains("unresponsive"));
    });
}

#[test]
fn a_429_with_a_short_retry_after_still_retries_exactly_as_before_regression_guard_for_1d425fa() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.once(limited("slow down", "1")).once(ok());
        assert!(get(&spy, quota_options("TestCaller")).await.unwrap().ok());
        assert_eq!(spy.times(), 2);
    });
}

#[test]
fn a_429_with_no_retry_after_is_treated_as_transient_never_a_hard_stop() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.once(Ok(response(429, &[], "too many requests")))
            .once(ok());
        let opts = FetchWithRetryOptions {
            max_delay_ms: Some(60_000.0),
            ..retrying("TestCaller", 3.0, 100.0)
        };
        assert!(get(&spy, opts).await.unwrap().ok());
        assert_eq!(spy.times(), 2);
    });
}

fn resets_in(seconds: u32, retry_after: &str) -> Result<Response, Thrown> {
    let body = format!(r#"{{"type":"usage_limit_reached","resets_in_seconds":{seconds}}}"#);
    limited(&body, retry_after)
}

#[test]
fn hard_stops_on_the_body_reset_when_the_header_alone_would_fit_the_retry_budget() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.always(|_| resets_in(580_320, "60"));
        let error = quota(get(&spy, quota_options("OpenAI")).await);
        assert_eq!(error.retry_after_ms, 580_320_000.0);
        let said = error.message.to_string_lossy();
        assert!(said.contains("usage quota exhausted (resets in ~7d)"));
        assert_eq!(spy.times(), 1);
    });
}

#[test]
fn keeps_the_header_when_it_is_the_longer_of_the_two() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.always(|_| resets_in(5_640, "279094"));
        let error = quota(get(&spy, quota_options("OpenAI")).await);
        assert_eq!(error.retry_after_ms, 279_094_000.0);
        assert_eq!(spy.times(), 1);
    });
}

#[test]
fn still_retries_when_both_header_and_body_resets_fit_inside_the_budget() {
    on_fake_timers(async {
        let spy = Spy::new();
        spy.once(resets_in(30, "1")).once(ok());
        assert!(get(&spy, quota_options("OpenAI")).await.unwrap().ok());
        assert_eq!(spy.times(), 2);
    });
}

// ── Abandoned streams and queued calls ─────────────────────────────────────

const STREAM: &str = "https://example.com/stream";

fn endless() -> Result<Response, Thrown> {
    Ok(streaming(Stream::endless(b"data: {}\n\n")))
}

async fn post(spy: &Rc<Spy>, caller: &str) -> Result<Response, Thrown> {
    let opts = options(caller);
    fetch_with_retry(spy.clone(), STREAM.to_owned(), method("POST"), opts).await
}

/// The original waits for the collector; here the last owner's drop is that moment.
#[test]
fn gives_the_permit_back_once_the_abandoned_body_is_collected() {
    on_real_timers(async {
        configure_provider_concurrency(1.0);
        let spy = Spy::new();
        spy.always(|_| endless());
        {
            let response = post(&spy, "ProviderLeak").await.unwrap();
            let body = response.body.clone().unwrap();
            body.read().await.unwrap();
        }
        let second = post(&spy, "ProviderLeak").await.unwrap();
        second.body.unwrap().cancel().await.unwrap();
    });
}

#[test]
fn lets_a_queued_call_leave_the_queue_when_its_signal_aborts() {
    on_real_timers(async {
        configure_provider_concurrency(1.0);
        let spy = Spy::new();
        spy.always(|_| endless());
        let holder = post(&spy, "ProviderQueue").await.unwrap();

        let controller = AbortController::new();
        let queued = start(fetch_with_retry(
            spy.clone(),
            STREAM.to_owned(),
            with_signal("POST", controller.signal()),
            options("ProviderQueue"),
        ));
        sleep(10.0).await;
        assert!(!queued.is_settled());
        controller.abort(AbortReason::Aborted);
        sleep(10.0).await;
        let error = queued.peek().expect("still queued").err().unwrap();
        assert_eq!(error.name(), "AbortError");
        assert_eq!(spy.times(), 1);

        // No phantom claim is left behind.
        holder.body.unwrap().cancel().await.unwrap();
        let next = post(&spy, "ProviderQueue").await.unwrap();
        assert!(next.ok());
        next.body.unwrap().cancel().await.unwrap();
    });
}

#[test]
fn rejects_promptly_on_abort_during_a_status_backoff_and_frees_the_permit() {
    on_real_timers(async {
        configure_provider_concurrency(1.0);
        let spy = Spy::new();
        spy.once(Ok(response(503, &[("retry-after", "30")], "busy")));
        let controller = AbortController::new();
        let started = date_now();
        let opts = FetchWithRetryOptions {
            signal: Some(controller.signal().clone()),
            ..options("ProviderBackoff")
        };
        let aborting = controller.clone();
        set_timeout(100.0, move || {
            aborting.abort(AbortReason::Aborted);
        });
        let error = get(&spy, opts).await.err().unwrap();
        assert_eq!(error.name(), "AbortError");
        assert!(date_now() - started < 1_000.0);
        assert_eq!(spy.times(), 1);

        spy.once(ok());
        assert!(get(&spy, options("ProviderBackoff")).await.unwrap().ok());
    });
}

#[test]
fn rejects_promptly_on_abort_during_a_network_backoff() {
    on_real_timers(async {
        configure_provider_concurrency(1.0);
        let spy = Spy::new();
        spy.always(|_| Err(Thrown::type_error("fetch failed")));
        let controller = AbortController::new();
        let started = date_now();
        let opts = FetchWithRetryOptions {
            base_delay_ms: Some(10_000.0),
            ..options("ProviderNetBackoff")
        };
        let aborting = controller.clone();
        set_timeout(100.0, move || {
            aborting.abort(AbortReason::Aborted);
        });
        let init = with_signal("GET", controller.signal());
        let error = fetch_with_retry(spy.clone(), API.to_owned(), init, opts)
            .await
            .err()
            .unwrap();
        assert_eq!(error.name(), "AbortError");
        assert!(date_now() - started < 1_000.0);
    });
}

#[test]
fn keeps_a_call_issued_right_after_a_release_behind_the_waiter_already_queued() {
    on_real_timers(async {
        configure_provider_concurrency(1.0);
        let spy = Spy::new();
        spy.always(|_| Ok(streaming(Stream::open())));
        let call = |path: &str| {
            fetch_with_retry(
                spy.clone(),
                format!("https://example.com/{path}"),
                method("GET"),
                options("ProviderHandoff"),
            )
        };
        let a = call("a").await.unwrap();
        let b = start(call("b"));
        sleep(10.0).await;
        assert_eq!(spy.times(), 1);

        // A lets go and C arrives in the same tick.
        drop(a.body.as_ref().unwrap().cancel());
        let c = start(call("c"));
        sleep(10.0).await;
        assert_eq!(spy.times(), 2, "C took the slot that was being handed to B");
        assert_eq!(spy.calls.borrow()[1], "https://example.com/b");

        b.await.unwrap().body.unwrap().cancel().await.unwrap();
        c.await.unwrap().body.unwrap().cancel().await.unwrap();
        assert_eq!(spy.times(), 3);
    });
}
