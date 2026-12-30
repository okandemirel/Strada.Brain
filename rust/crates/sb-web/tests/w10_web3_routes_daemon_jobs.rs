//! `src/dashboard/daemon-jobs.test.ts`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::cell::Cell;
use std::rc::Rc;

use sb_js::json::Value;
use sb_web::dashboard::daemon_jobs::{
    DaemonJobOptions, DaemonJobRegistry, DaemonJobStart, DaemonJobView, JobRun,
};
use tokio::sync::oneshot;

fn run(body: impl std::future::Future<Output = ()> + 'static) {
    sb_rt::run(body).unwrap();
}

async fn settle() {
    for _ in 0..3 {
        sb_rt::set_immediate().await;
    }
}

fn done(value: Value) -> JobRun {
    Box::pin(std::future::ready(Ok(value)))
}

fn failing(message: &str) -> JobRun {
    Box::pin(std::future::ready(Err(message.to_owned())))
}

/// Work that settles when the sender does.
fn deferred() -> (oneshot::Sender<Value>, JobRun) {
    let (send, receive) = oneshot::channel();
    let work = Box::pin(async move { receive.await.map_err(|e| e.to_string()) });
    (send, work)
}

fn started(start: DaemonJobStart) -> DaemonJobView {
    match start {
        DaemonJobStart::Started(job) => job,
        DaemonJobStart::Busy(job) => panic!("should start, {} is running", job.id),
    }
}

fn clocked(clock: &Rc<Cell<f64>>, retain_ms: Option<f64>) -> DaemonJobRegistry {
    let clock = clock.clone();
    DaemonJobRegistry::new(DaemonJobOptions {
        retain_ms,
        now: Some(Rc::new(move || clock.get())),
        ..DaemonJobOptions::default()
    })
}

#[test]
fn starts_at_once_and_reports_running_then_done() {
    run(async {
        let clock = Rc::new(Cell::new(1_000.0));
        let jobs = clocked(&clock, None);
        let (finish, work) = deferred();
        let calls = Rc::new(Cell::new(0));
        let counted = calls.clone();
        let job = started(jobs.start("memory:consolidate", move || {
            counted.set(counted.get() + 1);
            work
        }));
        assert_eq!(calls.get(), 1);
        assert_eq!(
            job,
            DaemonJobView {
                id: job.id.clone(),
                kind: "memory:consolidate",
                state: "running",
                started_at: 1_000.0,
                finished_at: None,
                result: Value::Undefined,
                error: None,
            }
        );
        assert_eq!(job.id.len(), 36);
        assert!(
            job.id
                .bytes()
                .all(|b| b == b'-' || matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        );
        assert_eq!(jobs.get(&job.id), Some(job.clone()));

        clock.set(4_000.0);
        let result = sb_js::json::parse(r#"{"processed":3}"#).unwrap();
        finish.send(result.clone()).unwrap();
        settle().await;
        assert_eq!(
            jobs.get(&job.id),
            Some(DaemonJobView {
                state: "done",
                finished_at: Some(4_000.0),
                result,
                ..job
            })
        );
    });
}

#[test]
fn keeps_a_failures_message() {
    run(async {
        let jobs = DaemonJobRegistry::default();
        // Rejecting later, and failing before anything is awaited: the two the original has.
        let rejected = started(jobs.start("memory:consolidate", || {
            Box::pin(async {
                sb_rt::set_immediate().await;
                Err("LLM provider unavailable".to_owned())
            })
        }));
        let thrown =
            started(jobs.start("deploy:check", || failing("test command is not configured")));
        settle().await;
        let rejected = jobs.get(&rejected.id).unwrap();
        assert_eq!(rejected.state, "failed");
        assert_eq!(rejected.error.as_deref(), Some("LLM provider unavailable"));
        assert!(
            rejected
                .to_value()
                .as_object()
                .unwrap()
                .get("result")
                .is_none()
        );
        let thrown = jobs.get(&thrown.id).unwrap();
        assert_eq!(thrown.state, "failed");
        assert_eq!(
            thrown.error.as_deref(),
            Some("test command is not configured")
        );
    });
}

#[test]
fn runs_one_job_per_kind() {
    run(async {
        let jobs = DaemonJobRegistry::default();
        let (finish, work) = deferred();
        let first = started(jobs.start("memory:consolidate", move || work));
        let second_ran = Rc::new(Cell::new(false));
        let ran = second_ran.clone();
        let second = jobs.start("memory:consolidate", move || {
            ran.set(true);
            done(Value::Undefined)
        });
        assert_eq!(second, DaemonJobStart::Busy(first));
        assert!(!second_ran.get());
        started(jobs.start("deploy:check", || done("ok".into())));

        finish.send("done".into()).unwrap();
        settle().await;
        started(jobs.start("memory:consolidate", || done("again".into())));
    });
}

#[test]
fn forgets_a_finished_job_after_its_retention_but_never_a_running_one() {
    run(async {
        let clock = Rc::new(Cell::new(0.0));
        let jobs = clocked(&clock, Some(60.0 * 60_000.0));
        let quick = started(jobs.start("deploy:check", || done("ok".into())));
        let slow = started(jobs.start("memory:consolidate", || Box::pin(std::future::pending())));
        settle().await;

        clock.set(60.0 * 60_000.0 - 1.0);
        assert_eq!(jobs.get(&quick.id).unwrap().state, "done");
        clock.set(60.0 * 60_000.0);
        assert_eq!(jobs.get(&quick.id), None);
        clock.set(10.0 * 60.0 * 60_000.0);
        assert_eq!(jobs.get(&slow.id).unwrap().state, "running");
    });
}

#[test]
fn is_bounded_the_oldest_finished_jobs_make_room() {
    run(async {
        let jobs = DaemonJobRegistry::new(DaemonJobOptions {
            max_jobs: Some(3.0),
            ..DaemonJobOptions::default()
        });
        let mut ids = Vec::new();
        for i in 0..5 {
            let job = started(jobs.start("deploy:check", move || done(f64::from(i).into())));
            ids.push(job.id);
            settle().await;
        }
        let results: Vec<Option<Value>> = ids
            .iter()
            .map(|id| jobs.get(id).map(|job| job.result))
            .collect();
        let kept = |n: f64| Some(Value::Number(n));
        assert_eq!(results, [None, None, kept(2.0), kept(3.0), kept(4.0)]);
    });
}

#[test]
fn answers_nothing_for_an_id_it_never_issued() {
    run(async {
        let jobs = DaemonJobRegistry::default();
        assert_eq!(jobs.get("0f8fad5b-d9cb-469f-a165-70867728950e"), None);
    });
}
