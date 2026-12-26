//! Where `LearningQueue` goes on after an item, against other pending work: the orders of
//! `fixtures/sb-learning/F1-DIFF/record-queue.ts`, recorded from the original. A test binary of
//! its own, because it makes the process's logger.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{self, Value};
use sb_learning::learning::pipeline::learning_queue::{
    EnqueueOptions, LearningQueue, ShutdownOptions, Work,
};
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_rt::{set_immediate, sleep, start, yield_now};

/// What happened, with the queue's debug lines where they were written.
#[derive(Clone, Default)]
struct Log {
    lines: Rc<RefCell<Vec<String>>>,
    seen: Rc<Cell<usize>>,
}

impl Log {
    fn catch_up(&self) {
        let ring = get_log_ring_buffer();
        for entry in ring.iter().skip(self.seen.replace(ring.len())) {
            let error = entry
                .meta
                .as_ref()
                .and_then(|meta| meta.get("error"))
                .and_then(Value::as_str)
                .map(|error| error.to_string_lossy());
            if let Some(error) = error {
                self.lines.borrow_mut().push(format!("debug {error}"));
            }
        }
    }

    fn push(&self, line: String) {
        self.catch_up();
        self.lines.borrow_mut().push(line);
    }
}

fn item(log: &Log, i: usize, awaits: u32, fails: bool) -> Work {
    let log = log.clone();
    Box::new(move || {
        start(async move {
            log.push(format!("start {i}"));
            for _ in 0..awaits {
                yield_now().await;
            }
            log.push(format!("end {i}"));
            if fails {
                Err(AppError::new(format!("boom {i}")))
            } else {
                Ok(())
            }
        })
    })
}

#[test]
fn a_failed_item_costs_the_turns_it_costs_the_original() {
    let file = std::env::temp_dir().join(format!("sb-learning-f1-{}.log", std::process::id()));
    create_logger("debug", file.to_str().unwrap()).unwrap();
    let cases = json::parse(include_str!(
        "../../../fixtures/sb-learning/F1-DIFF/queue.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let scenario = case.get("scenario").unwrap().clone();
        let wanted: Vec<String> = case
            .get("log")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap().to_string_lossy())
            .collect();
        let log = Log::default();
        log.seen.set(get_log_ring_buffer().len());
        let seen = log.clone();
        sb_rt::run(async move {
            let queue = LearningQueue::default();
            let log = seen;
            let after = log.clone();
            start(async move {
                set_immediate().await;
                after.push("immediate".to_owned());
            });
            let flag = |spec: &Value, key| spec.get(key) == Some(&Value::Bool(true));
            let items = scenario.get("items").and_then(Value::as_array).unwrap();
            for (i, spec) in items.iter().enumerate() {
                let awaits = spec.get("awaits").and_then(Value::as_number).unwrap() as u32;
                let options = EnqueueOptions {
                    durable: flag(spec, "durable"),
                    ..Default::default()
                };
                queue.enqueue(item(&log, i, awaits, flag(spec, "fails")), options);
            }
            let turns = scenario.get("turns").and_then(Value::as_number).unwrap() as u32;
            let after = log.clone();
            let other = start(async move {
                for n in 1..=turns {
                    yield_now().await;
                    after.push(format!("turn {n}"));
                }
            });
            let report = flag(&scenario, "shutdown").then(|| {
                let pass = start(queue.shutdown(ShutdownOptions::default()));
                let after = log.clone();
                start(async move {
                    pass.await;
                    after.push("shut down".to_owned());
                })
            });
            other.await;
            if let Some(report) = report {
                report.await;
            }
            sleep(20.0).await;
            log.catch_up();
        })
        .unwrap();
        assert_eq!(log.lines.take(), wanted, "{:?}", case.get("scenario"));
    }
    let _ = std::fs::remove_file(file);
}
