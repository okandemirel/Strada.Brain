//! `src/tasks/keepalive-cooldown-repoll.test.ts`: a long provider cooldown is re-measured.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::cell::Cell;
use std::rc::Rc;

use executor_fakes::{Fake, advance, bare, virtual_run, with};
use sb_js::jsre::RegExp;
use sb_tasks::tasks::background_executor::BackgroundExecutor;

fn harness(cooling_ms: f64) -> (BackgroundExecutor, Rc<Fake>, Rc<Cell<f64>>) {
    let cooling = Rc::new(Cell::new(cooling_ms));
    let fake = Fake::new(Vec::new());
    fake.handle(|h| h.find_lineage_root_id = Some(Rc::new(|_, _| None)));
    let executor = bare(fake.clone());
    let value = cooling.clone();
    executor.stub_methods(|m| {
        m.all_providers_cooling_down_ms = Some(Rc::new(move || value.get()));
        m.lineage_root_task_id = Some(Rc::new(|_| "task_root".to_owned()));
        m.is_lineage_cancelled = Some(false);
        m.no_lineage_tip = true;
    });
    (executor, fake, cooling)
}

fn schedule(executor: &BackgroundExecutor) {
    let row = with("task_1", |t| t.prompt = "Mission: build it".into());
    executor
        .schedule_mission_keep_alive_for_tests(&row, "All providers are in cooldown", None, false)
        .unwrap();
}

fn says(text: &str, pattern: &str) -> bool {
    RegExp::from_str(pattern, "")
        .unwrap()
        .test(&text.encode_utf16().collect::<Vec<_>>())
}

#[test]
fn waits_15_minutes_not_8_hours_and_retries_as_soon_as_the_chain_is_back() {
    virtual_run(async {
        let (executor, fake, cooling) = harness(8.0 * 60.0 * 60_000.0);
        schedule(&executor);
        assert!(says(&fake.texts("block")[0], r"Auto-retry 1\/10 in ~900s"));
        cooling.set(0.0); // the key was rotated two minutes later
        advance(14.0 * 60_000.0).await;
        assert_eq!(fake.count("retry_task"), 0);
        advance(2.0 * 60_000.0).await;
        assert_eq!(fake.ids("retry_task"), ["task_1"]);
    });
}

#[test]
fn a_re_poll_that_still_finds_the_chain_cooling_parks_again_without_spending_an_attempt() {
    virtual_run(async {
        let (executor, fake, _cooling) = harness(8.0 * 60.0 * 60_000.0);
        schedule(&executor);
        let spent = || executor.mission_retries_for_tests("mission:task_root");
        assert_eq!(spent(), Some(1.0));
        advance(16.0 * 60_000.0).await;
        assert_eq!(fake.count("retry_task"), 0);
        assert_eq!(spent(), Some(1.0)); // still attempt 1, not 2
        assert_eq!(fake.count("block"), 2);
        assert!(says(&fake.texts("block")[1], r"Auto-retry 1\/10 in ~900s"));
        advance(3.0 * 16.0 * 60_000.0).await;
        assert_eq!(spent(), Some(1.0));
        assert_eq!(fake.count("retry_task"), 0);
    });
}

#[test]
fn a_short_cooldown_is_waited_out_exactly_as_before() {
    virtual_run(async {
        let (executor, fake, _cooling) = harness(5.0 * 60_000.0);
        schedule(&executor);
        assert!(says(&fake.texts("block")[0], "in ~300s"));
        advance(5.0 * 60_000.0 + 1000.0).await;
        assert_eq!(fake.ids("retry_task"), ["task_1"]);
    });
}
