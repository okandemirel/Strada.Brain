//! `src/learning/pipeline/abandoned-settlement.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;
mod lrn3_queue_support;

use std::future::Future;
use std::rc::Rc;

use lrn3_hooks_support::*;
use lrn3_queue_support::*;
use sb_contracts::core::event_bus::{LearningEvent, typed_event_bus};
use sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG;
use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
use sb_learning::learning::pipeline::learning_queue::{LearningQueue, LearningQueueOptions};
use sb_learning::learning::storage::learning_storage::{CreditSource, LearningStorage};
use sb_rt::{Bus, BusListener, Handled, Task};

const SESSION: &str = "session-abandoned";
const RUN: &str = "run-abandoned";
const RULE: &str = "cs0006-build-dependency";

struct Wired {
    storage: LearningStorage,
    bus: Bus<LearningEvent>,
    queue: LearningQueue,
    pipeline: LearningPipeline,
}

/// Wired as the daemon wires it: the pipeline is built first, so its own listeners are
/// registered first, then the queueing subscriber, then the settlement barrier.
fn wired<F, Fut>(case: F)
where
    F: FnOnce(Rc<Wired>) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    with_world(|w| async move {
        store(
            &w.storage,
            &instinct(&format!(
                r#""id":"{RULE}","name":"{RULE}","triggerPattern":"error CS0006",
                "action":"Build the dependency project first",
                "stats":{{"timesSuggested":6,"timesApplied":6,"timesFailed":0,"successRate":1,"averageExecutionMs":0}},
                "bayesianAlpha":4,"bayesianBeta":1"#
            )),
        );
        let bus = typed_event_bus::<LearningEvent>();
        let pipeline = pipeline_with(
            &w.storage,
            DEFAULT_LEARNING_CONFIG.clone(),
            Some(bus.clone()),
        );
        let queue = LearningQueue::new(LearningQueueOptions {
            max_queue_size: Some(2.0),
            max_durable_queue_size: None,
        });
        let (queued, handled) = (queue.clone(), pipeline.clone());
        let listener: BusListener<LearningEvent> = Rc::new(move |event| {
            if let LearningEvent::ToolResult(event) = event {
                enqueue_event(&queued, &handled, event.clone());
            }
            Handled::Done(Ok(()))
        });
        bus.on("tool:result", &listener);
        wire(&pipeline, &queue);

        let wired = Rc::new(Wired {
            storage: w.storage.clone(),
            bus,
            queue,
            pipeline,
        });
        case(wired.clone()).await;
        wired.pipeline.stop();
        shutdown(&wired.queue).await;
    });
}

fn emit_build(w: &Wired) {
    let mut made = event(SESSION, Some(RUN), "dotnet_build", &[RULE]);
    made.input = input("file_path", "/fixture/App.csproj").into();
    made.output = "Build succeeded".into();
    w.bus.emit(&LearningEvent::ToolResult(made));
}

/// Blocks the processor until the given task is settled.
fn block(queue: &LearningQueue) -> Task<()> {
    let gate: Task<()> = Task::pending();
    let wait = gate.clone();
    add(queue, async move { wait.await });
    gate
}

mod a_run_whose_tool_event_the_queue_could_not_carry {
    use super::*;

    #[test]
    fn still_settles_the_credit_the_event_reported_when_shutdowns_budget_runs_out() {
        wired(|w| async move {
            let blocker = block(&w.queue);
            emit_build(&w);
            settle(&w.pipeline, SESSION, true, Some(1.0), Some(RUN));

            let report = shutdown_within(&w.queue, 1.0).await;
            assert_eq!(report.durable_abandoned, 1.0);
            assert_eq!(report.abandoned_without_fallback, 0.0);
            blocker.settle(());

            let rows = credits(&w.storage, RULE);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].source, CreditSource::Terminal);
            assert!(rows[0].success);
            assert_eq!(rows[0].task_run_id.as_deref(), Some(RUN));
        });
    }

    #[test]
    fn still_settles_it_when_the_event_is_evicted_to_make_room() {
        wired(|w| async move {
            let blocker = block(&w.queue);
            emit_build(&w);
            // Two more past the bound of two: the oldest droppable item, the event, goes.
            add(&w.queue, async {});
            add(&w.queue, async {});

            settle(&w.pipeline, SESSION, true, Some(1.0), Some(RUN));
            blocker.settle(());
            settle_queue(&w.queue).await;

            let rows = credits(&w.storage, RULE);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].source, CreditSource::Terminal);
        });
    }

    #[test]
    fn does_not_double_credit_when_the_event_is_carried_after_all() {
        wired(|w| async move {
            emit_build(&w);
            settle_queue(&w.queue).await;
            settle(&w.pipeline, SESSION, true, Some(1.0), Some(RUN));
            settle_queue(&w.queue).await;
            assert_eq!(credits(&w.storage, RULE).len(), 1);
        });
    }
}
