//! `src/tests/unit/background-executor-idle.test.ts`.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::rc::Rc;

use executor_fakes::{NoOrchestrator, options, virtual_run};
use sb_tasks::tasks::background_executor::BackgroundExecutor;

#[test]
fn should_return_false_when_no_tasks_running_or_queued() {
    virtual_run(async {
        let mut opts = options(Rc::new(NoOrchestrator));
        opts.concurrency_limit = Some(2.0);
        let executor = BackgroundExecutor::new(opts);
        assert!(!executor.has_running_tasks());
    });
}
