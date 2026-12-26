//! What the tests of a pipeline behind the learning queue share.

#![allow(dead_code, clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::core::event_bus::ToolResultEvent;
use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
use sb_learning::learning::pipeline::learning_queue::{
    EnqueueOptions, LearningQueue, ShutdownOptions, ShutdownReport, Work,
};
use sb_rt::{Task, sleep, start};

pub fn work(body: impl Future<Output = ()> + 'static) -> Work {
    Box::new(move || {
        start(async move {
            body.await;
            Ok(())
        })
    })
}

/// Queues a droppable item.
pub fn add(queue: &LearningQueue, body: impl Future<Output = ()> + 'static) {
    queue.enqueue(work(body), Default::default());
}

pub fn add_durable(queue: &LearningQueue, body: impl Future<Output = ()> + 'static) {
    let options = EnqueueOptions {
        durable: true,
        ..Default::default()
    };
    queue.enqueue(work(body), options);
}

pub fn enqueue_event(queue: &LearningQueue, pipeline: &LearningPipeline, event: ToolResultEvent) {
    let pipeline = pipeline.clone();
    add(queue, async move {
        pipeline.handle_tool_result(event).await.unwrap();
    });
}

/// The production wiring: settlement durable, the queue's answer returned and the pipeline's
/// label and fallback forwarded.
pub fn wire(pipeline: &LearningPipeline, queue: &LearningQueue) {
    let queue = queue.clone();
    pipeline.set_settlement_barrier(Rc::new(move |task, options| {
        let taken = queue.enqueue(
            Box::new(move || start(async move { task() })),
            EnqueueOptions {
                durable: true,
                label: Some(options.label),
                on_abandoned: Some(options.on_abandoned),
            },
        );
        Ok(Some(taken))
    }));
}

/// A barrier that queues the work as droppable and answers nothing.
pub fn plain_barrier(pipeline: &LearningPipeline, queue: &LearningQueue) {
    let queue = queue.clone();
    pipeline.set_settlement_barrier(Rc::new(move |task, _| {
        queue.enqueue(
            Box::new(move || start(async move { task() })),
            Default::default(),
        );
        Ok(None)
    }));
}

/// Queues a last item and waits for it.
pub async fn drain_signal(queue: &LearningQueue) {
    let done: Task<()> = Task::pending();
    let signal = done.clone();
    add(queue, async move { signal.settle(()) });
    done.await;
}

pub async fn shutdown(queue: &LearningQueue) -> ShutdownReport {
    start(queue.shutdown(Default::default())).await
}

pub async fn shutdown_within(queue: &LearningQueue, deadline_ms: f64) -> ShutdownReport {
    start(queue.shutdown(ShutdownOptions {
        deadline_ms: Some(deadline_ms),
        max_items: None,
    }))
    .await
}

/// Lets the serial queue empty, without shutting it down.
pub async fn settle_queue(queue: &LearningQueue) {
    for _ in 0..200 {
        if queue.stats().queued <= 0.0 {
            break;
        }
        sleep(0.0).await;
    }
    sleep(1.0).await;
}
