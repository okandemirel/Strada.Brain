//! `src/tasks/lineage-budget-key.test.ts`: the retry budget is keyed on the lineage root.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::rc::Rc;

use executor_fakes::{Fake, bare, task, virtual_run, with};
use sb_contracts::tasks::types::Task;
use sb_tasks::tasks::background_executor::BackgroundExecutor;

fn chain(prefix: &str, links: usize) -> Vec<Task> {
    (0..=links)
        .map(|i| {
            with(&format!("{prefix}{i}"), |t| {
                t.parent_id = (i > 0).then(|| format!("{prefix}{}", i - 1));
            })
        })
        .collect()
}

fn harness(links: usize, with_storage_walk: bool) -> (BackgroundExecutor, Task) {
    let fake = Fake::new(chain("task_", links));
    if with_storage_walk {
        fake.handle(|h| h.find_lineage_root_id = Some(Rc::new(|_, _| Some("task_0".to_owned()))));
    }
    let tip = fake.row(&format!("task_{links}")).unwrap();
    (bare(fake), tip)
}

fn key(executor: &BackgroundExecutor, task: &Task) -> String {
    executor.lineage_root_task_id_for_tests(task).unwrap()
}

#[test]
fn names_the_real_root_however_long_the_chain_is() {
    virtual_run(async {
        let (executor, tip) = harness(60, true);
        assert_eq!(key(&executor, &tip), "task_0");
    });
}

#[test]
fn and_without_the_storage_walk_it_still_does_not_stop_at_fifty() {
    virtual_run(async {
        let (executor, tip) = harness(60, false);
        assert_eq!(key(&executor, &tip), "task_0");
    });
}

#[test]
fn and_it_asks_the_storage_which_sees_links_the_in_memory_walk_cannot() {
    virtual_run(async {
        // Every ancestor beyond the first link is unreadable from here.
        let fake = Fake::new(Vec::new());
        fake.handle(|h| h.find_lineage_root_id = Some(Rc::new(|_, _| Some("task_0".to_owned()))));
        let executor = bare(fake);
        let row = with("task_60", |t| t.parent_id = Some("task_59".to_owned()));
        assert_eq!(key(&executor, &row), "task_0");
    });
}

#[test]
fn a_short_chain_is_unchanged() {
    virtual_run(async {
        let (executor, tip) = harness(3, false);
        assert_eq!(key(&executor, &tip), "task_0");
    });
}

#[test]
fn a_cycle_in_the_chain_does_not_hang_the_walk_codex_2026_09_11_o_22() {
    virtual_run(async {
        let mut a = task("a");
        a.parent_id = Some("b".to_owned());
        let mut b = task("b");
        b.parent_id = Some("a".to_owned());
        let executor = bare(Fake::new(vec![a.clone(), b]));
        let root = key(&executor, &a);
        assert!(["a", "b"].contains(&root.as_str()), "{root}");
    });
}

#[test]
fn a_chain_longer_than_any_cap_still_names_one_root_codex_2026_09_11_o_22() {
    virtual_run(async {
        let fake = Fake::new(chain("t", 300));
        let executor = bare(fake.clone());
        let at = |id: &str| key(&executor, &fake.row(id).unwrap());
        assert_eq!(at("t299"), "t0");
        assert_eq!(at("t300"), "t0");
    });
}
