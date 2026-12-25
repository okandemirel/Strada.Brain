//! `src/common/abort-is-not-network.test.ts`.

#![allow(clippy::unwrap_used)]

mod stub;

use std::rc::Rc;

use sb_net::common::fetch_with_retry::{FetchWithRetryOptions, fetch_with_retry};
use sb_net::net::{RequestInit, Response, Thrown};
use sb_rt::{AbortController, AbortReason};
use stub::{Spy, on_real_timers, response};

const URL: &str = "https://example.invalid/x";

fn abort_error() -> Thrown {
    Thrown::named("AbortError", "This operation was aborted")
}

fn options(caller: &str) -> FetchWithRetryOptions {
    FetchWithRetryOptions {
        base_delay_ms: Some(1.0),
        network_max_retries: Some(5.0),
        caller_name: Some(caller.to_owned()),
        ..FetchWithRetryOptions::default()
    }
}

fn aborted_init() -> RequestInit {
    let controller = AbortController::new();
    controller.abort(AbortReason::Aborted);
    RequestInit {
        signal: Some(controller.signal().clone()),
        ..RequestInit::default()
    }
}

async fn call(spy: &Rc<Spy>, init: RequestInit, caller: &str) -> Result<Response, Thrown> {
    fetch_with_retry(spy.clone(), URL.to_owned(), init, options(caller)).await
}

#[test]
fn does_not_retry_when_the_caller_s_signal_passed_in_init_aborted() {
    on_real_timers(async {
        let spy = Spy::new();
        spy.always(|_| Err(abort_error()));
        let error = call(&spy, aborted_init(), "abort-init")
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("aborted"));
        assert_eq!(spy.times(), 1, "the aborted request was retried");
    });
}

#[test]
fn does_not_retry_an_abort_error_even_with_no_signal_to_inspect() {
    on_real_timers(async {
        let spy = Spy::new();
        spy.always(|_| Err(abort_error()));
        let error = call(&spy, RequestInit::default(), "abort-nameonly")
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("aborted"));
        assert_eq!(spy.times(), 1);
    });
}

#[test]
fn trusts_the_signal_even_when_the_thrown_error_does_not_mention_aborting() {
    on_real_timers(async {
        let spy = Spy::new();
        spy.always(|_| Err(Thrown::type_error("fetch failed")));
        assert!(call(&spy, aborted_init(), "abort-silent").await.is_err());
        assert_eq!(
            spy.times(),
            1,
            "retried against a signal that can never un-abort"
        );
    });
}

#[test]
fn still_retries_a_genuine_transport_failure() {
    on_real_timers(async {
        let spy = Spy::new();
        spy.once(Err(Thrown::type_error("fetch failed")))
            .once(Err(Thrown::type_error("fetch failed")))
            .once(Ok(response(200, &[], "ok")));
        let got = call(&spy, RequestInit::default(), "transport")
            .await
            .unwrap();
        assert_eq!(got.status, 200.0);
        assert_eq!(spy.times(), 3);
    });
}
