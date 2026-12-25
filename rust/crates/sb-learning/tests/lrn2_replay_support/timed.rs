//! Both queues, on virtual time: the calls of `check.ts`, which made them on real timers.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;
use sb_js::json::Value;
use sb_learning::learning::pipeline::embedding_queue::EmbeddingQueue;
use sb_learning::learning::pipeline::learning_queue::{
    EnqueueOptions, LearningQueue, LearningQueueOptions, ShutdownOptions, ShutdownReport,
};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_learning::test_hooks;
use sb_replay::TempDir;
use sb_rt::{Task, sleep, start, use_virtual_time};
use sb_sqlite::Db;

use super::{arg, js, text, texts};
use crate::records::{Shape, instinct, number};

type Seen = Rc<RefCell<Vec<Value>>>;

fn list(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn flag(item: &Value, key: &str) -> bool {
    item.get(key).and_then(Value::as_bool) == Some(true)
}

#[derive(Clone)]
struct Adder {
    queue: LearningQueue,
    seen: Seen,
    at: Rc<Cell<usize>>,
}

impl Adder {
    fn note(&self, name: &str, i: usize) {
        let entry = list(vec![name.into(), (i as f64).into()]);
        self.seen.borrow_mut().push(entry);
    }

    fn stats(&self) -> Value {
        super::pure::stats_value(&self.queue)
    }

    fn add(&self, item: &Value) {
        let i = self.at.get();
        self.at.set(i + 1);
        if i + 1 > 600 {
            return;
        }
        let (this, doing) = (self.clone(), item.clone());
        let work = Box::new(move || {
            start(async move {
                this.note("start", i);
                if matches!(doing.get("ms"), Some(Value::Null)) {
                    Task::<()>::pending().await;
                }
                let ms = number(&doing, "ms").unwrap_or(0.0);
                if ms > 0.0 {
                    sleep(ms).await;
                }
                let then = doing.get("then").and_then(Value::as_array);
                for child in then.unwrap_or_default() {
                    this.add(child);
                }
                if flag(&doing, "again") {
                    this.add(&doing);
                }
                this.note("end", i);
                if flag(&doing, "fails") {
                    return Err(AppError::new(format!("work {i} failed")));
                }
                Ok(())
            })
        });
        let fallback = text(item.get("fallback").unwrap());
        let this = self.clone();
        let throws = fallback == "throws";
        let on_abandoned = (fallback != "none").then(|| {
            Box::new(move || {
                this.note("abandoned", i);
                if throws {
                    return Err(AppError::new("no"));
                }
                Ok(())
            }) as _
        });
        let taken = self.queue.enqueue(
            work,
            EnqueueOptions {
                durable: flag(item, "durable"),
                label: Some(format!("w{i}")),
                on_abandoned,
            },
        );
        self.seen.borrow_mut().push(list(vec![
            "enqueued".into(),
            (i as f64).into(),
            taken.into(),
        ]));
    }
}

fn report(r: &ShutdownReport) -> Value {
    Shape::new()
        .put("durableAbandoned", r.durable_abandoned)
        .put("abandoned", texts(&r.abandoned))
        .put("abandonedWithoutFallback", r.abandoned_without_fallback)
        .done()
}

pub fn learning_queue(input: &Value) -> Value {
    let input: Vec<Value> = (0..5).map(|i| arg(input, i)).collect();
    test_hooks::set_now(None);
    sb_rt::run(async move {
        use_virtual_time();
        let [options, items, before, shutdown, twice] = input.try_into().unwrap();
        let adder = Adder {
            queue: LearningQueue::new(LearningQueueOptions {
                max_queue_size: number(&options, "maxQueueSize"),
                max_durable_queue_size: number(&options, "maxDurableQueueSize"),
            }),
            seen: Rc::default(),
            at: Rc::default(),
        };
        for item in items.as_array().unwrap() {
            adder.add(item);
        }
        let before = before.as_number().unwrap();
        if before > 0.0 {
            sleep(before).await;
        }
        let entry = list(vec!["stats".into(), adder.stats()]);
        adder.seen.borrow_mut().push(entry);
        let options = ShutdownOptions {
            deadline_ms: number(&shutdown, "deadlineMs"),
            max_items: number(&shutdown, "maxItems"),
        };
        let calls = if twice.as_bool() == Some(true) { 2 } else { 1 };
        let calls: Vec<_> = (0..calls)
            .map(|_| start(adder.queue.shutdown(options)))
            .collect();
        let mut reports = Vec::new();
        for call in calls {
            reports.push(report(&call.await));
        }
        let entry = list(vec!["reports".into(), list(reports), adder.stats()]);
        adder.seen.borrow_mut().push(entry);
        for durable in [true, false] {
            adder.add(
                &Shape::new()
                    .put("durable", durable)
                    .put("fallback", "ok")
                    .put("ms", 0.0)
                    .done(),
            );
        }
        sleep(500.0).await;
        let stats = adder.stats();
        let last = start(adder.queue.shutdown(ShutdownOptions::default())).await;
        let entry = list(vec!["stats".into(), stats, report(&last)]);
        adder.seen.borrow_mut().push(entry);
        list(adder.seen.borrow().clone())
    })
    .unwrap()
}

struct Provider {
    seen: Seen,
    answers: RefCell<VecDeque<Value>>,
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Provider {
    fn name(&self) -> String {
        "invented".to_owned()
    }

    fn dimensions(&self) -> f64 {
        2.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let answer = self.answers.borrow_mut().pop_front().unwrap();
        self.seen.borrow_mut().push(list(vec![
            "embed".into(),
            (texts.len() as f64).into(),
            Value::String(texts[0].clone()),
            Value::String(texts[texts.len() - 1].clone()),
        ]));
        let ms = number(&answer, "ms").unwrap();
        if ms > 0.0 {
            sleep(ms).await;
        }
        if flag(&answer, "fails") {
            return Err(AppError::new("provider down"));
        }
        let numbers = |v: &Value| -> Vec<f64> {
            let items = v.as_array().unwrap().iter();
            items.map(|n| n.as_number().unwrap()).collect()
        };
        let embeddings = match answer.get("vectors") {
            Some(vectors) => vectors.as_array().unwrap().iter().map(numbers).collect(),
            None => (0..texts.len())
                .map(|i| vec![i as f64, texts.len() as f64])
                .collect(),
        };
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: 0.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

pub fn embedding_queue(input: &Value) -> Value {
    let (steps, answers) = (arg(input, 0), arg(input, 1));
    test_hooks::set_now(None);
    let root = TempDir::new().unwrap();
    sb_rt::run(async move {
        use_virtual_time();
        let storage = LearningStorage::with_strada_home(
            Db::spawn().unwrap(),
            root.join("learning.db"),
            root.join("home"),
        );
        storage.initialize().unwrap();
        for id in ["a", "b", "c"] {
            let rule = Shape::new()
                .put("id", id)
                .put("type", "correction")
                .put("status", "active")
                .put("confidence", 0.5)
                .done();
            storage.create_instinct(&instinct(&rule), None).unwrap();
        }
        let seen: Seen = Rc::default();
        let provider = Rc::new(Provider {
            seen: seen.clone(),
            answers: RefCell::new(answers.as_array().unwrap().iter().cloned().collect()),
        });
        let queue = EmbeddingQueue::new(provider, storage.clone());
        let mut open = true;
        for step in steps.as_array().unwrap() {
            let op = text(&arg(step, 0));
            let count = arg(step, 1).as_number().unwrap_or(0.0);
            match op.as_str() {
                "add" => {
                    let id = js(&arg(step, 1)).to_string_lossy();
                    queue.enqueue(&id, format!("text {id}").into());
                }
                "fill" => {
                    for i in 0..count as usize {
                        queue.enqueue(&format!("n{i}"), format!("text {i}").into());
                    }
                }
                "wait" => sleep(count).await,
                "flush" => start(queue.flush()).await,
                "shutdown" => queue.shutdown(),
                "close" => {
                    storage.close().unwrap();
                    open = false;
                }
                other => panic!("no step {other}"),
            }
            let held = if open {
                let of = |id: &str| storage.get_instinct(id).unwrap().unwrap().embedding;
                let held = ["a", "b", "c"].map(|id| {
                    of(id).map_or(Value::Null, |v| {
                        list(v.into_iter().map(Value::Number).collect())
                    })
                });
                list(held.to_vec())
            } else {
                Value::Null
            };
            seen.borrow_mut().push(list(vec![op.as_str().into(), held]));
        }
        let _ = storage.close();
        let seen = seen.borrow().clone();
        list(seen)
    })
    .unwrap()
}
