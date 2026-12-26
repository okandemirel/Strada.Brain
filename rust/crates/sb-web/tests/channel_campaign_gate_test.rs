//! `src/channels/web/channel.campaign-gate.test.ts`.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::web::{Setup, get, until};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_rt::{Task, sleep, start};

fn status(measure: bool) -> Value {
    let mut out = Object::new();
    out.insert(
        "measurement",
        if measure {
            let mut walked = Object::new();
            walked.insert("walked", true);
            Value::Object(walked)
        } else {
            Value::Null
        },
    );
    Value::Object(out)
}

#[test]
fn runs_one_measurement_for_a_burst_of_concurrent_measure_1_requests() {
    sb_rt::run(async {
        let (channel, _dir) = Setup::default().build();
        let gate: Task<()> = Task::pending();
        let calls: Rc<RefCell<Vec<bool>>> = Rc::default();
        let (held, seen) = (gate.clone(), calls.clone());
        channel.set_build_status_provider(Some(Rc::new(move |measure| {
            seen.borrow_mut().push(measure);
            let held = held.clone();
            let answer: LocalFuture<'static, Result<Value, AppError>> = Box::pin(async move {
                if measure {
                    held.await;
                }
                Ok(status(measure))
            });
            answer
        })));
        let listener = channel.test_listener();
        let port = listener.port();

        let burst: Vec<_> = (0..5)
            .map(|_| start(async move { get(port, "/api/campaign?measure=1", &[]).await.status }))
            .collect();
        until("the measurement", || !calls.borrow().is_empty()).await;
        // All five are read while the first measurement is held.
        sleep(200.0).await;
        gate.settle(());
        for request in burst {
            assert_eq!(request.await, 200);
        }
        assert_eq!(calls.borrow().iter().filter(|m| **m).count(), 1);

        // A request right after reuses the fresh result instead of walking again.
        get(port, "/api/campaign?measure=1", &[]).await;
        assert_eq!(calls.borrow().iter().filter(|m| **m).count(), 1);
    })
    .unwrap();
}

#[test]
fn refuses_a_request_from_a_foreign_origin_before_touching_the_provider() {
    sb_rt::run(async {
        let (channel, _dir) = Setup::default().build();
        let calls: Rc<RefCell<Vec<bool>>> = Rc::default();
        let seen = calls.clone();
        channel.set_build_status_provider(Some(Rc::new(move |measure| {
            seen.borrow_mut().push(measure);
            let answer: LocalFuture<'static, Result<Value, AppError>> =
                Box::pin(async { Ok(Value::Object(Object::new())) });
            answer
        })));
        let listener = channel.test_listener();

        let refused = get(
            listener.port(),
            "/api/campaign?measure=1",
            &[("origin", "https://evil.example")],
        )
        .await;
        assert_eq!(refused.status, 403);
        assert!(calls.borrow().is_empty());

        let own = get(
            listener.port(),
            "/api/campaign",
            &[("origin", "http://localhost:3000")],
        )
        .await;
        assert_eq!(own.status, 200);
    })
    .unwrap();
}
