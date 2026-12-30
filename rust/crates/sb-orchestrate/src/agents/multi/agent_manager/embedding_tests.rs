//! The cases of `agents/multi/agent-manager-memory-embedding.test.ts`. They live in the crate
//! because they read the memory of a live agent. The pass is paced by the product's constants
//! (16 rows, 250 ms): the original's cases shorten them through `memoryConfig.reEmbed`, which
//! no product code sets and which is not ported, so the rows are 40 here instead of 10.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "../../../../tests/agent_manager_support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::{
    MemoryEmbeddingConfig, UnifiedMemoryQuery,
};
use sb_js::JsString;
use sb_log::logger::get_log_ring_buffer;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_rt::{Task, date_now, sleep, start, yield_now};

use super::AgentManager;
use support::{Fx, logged, memory_of, route, run};

const CONFIG_DIMS: f64 = 16.0;
const PROVIDER_DIMS: usize = 8;
const PROVIDER_ID: &str = "fake:model:8d";
const ROWS: usize = 40;

/// A deterministic "neural" vector: signed components, so never hash-shaped.
fn fake_vector(text: &JsString) -> Vec<f64> {
    let seed = text
        .units()
        .iter()
        .fold(0u64, |seed, unit| (seed * 31 + u64::from(*unit)) % 100_003) as f64;
    let v: Vec<f64> = (0..PROVIDER_DIMS)
        .map(|i| (seed * (i as f64 + 1.0) + i as f64).sin())
        .collect();
    let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    v.into_iter().map(|x| x / norm).collect()
}

fn row_text(i: usize) -> JsString {
    JsString::from(format!("agent note {i} about zebra{i} migration").as_str())
}

#[derive(Default)]
struct Provider {
    singles: RefCell<Vec<JsString>>,
    /// The texts of each batch and when it was asked.
    batches: RefCell<Vec<(Vec<JsString>, f64)>>,
    /// Settled when the first batch is asked.
    first: RefCell<Option<Task<()>>>,
    /// Holds the first batch until settled.
    gate: RefCell<Option<Task<()>>>,
}

impl Provider {
    fn new() -> Rc<Self> {
        let provider = Rc::new(Provider::default());
        *provider.first.borrow_mut() = Some(Task::pending());
        provider
    }

    fn config(self: &Rc<Self>) -> MemoryEmbeddingConfig {
        let single = self.clone();
        let batch = self.clone();
        MemoryEmbeddingConfig {
            dimensions: PROVIDER_DIMS as f64,
            embedding_provider: Some(Rc::new(move |text: JsString| {
                single.singles.borrow_mut().push(text.clone());
                Box::pin(std::future::ready(Ok(fake_vector(&text))))
            })),
            embedding_provider_batch: Some(Rc::new(move |texts: Vec<JsString>| {
                let provider = batch.clone();
                Box::pin(async move {
                    provider
                        .batches
                        .borrow_mut()
                        .push((texts.clone(), date_now()));
                    if provider.batches.borrow().len() == 1 {
                        let first = provider.first.borrow().clone();
                        if let Some(first) = first {
                            first.settle(());
                        }
                        let gate = provider.gate.borrow().clone();
                        if let Some(gate) = gate {
                            gate.await;
                        }
                    }
                    Ok(texts.iter().map(fake_vector).collect())
                })
            })),
            embedding_provider_id: Some(PROVIDER_ID.to_owned()),
        }
    }

    fn sizes(&self) -> Vec<usize> {
        self.batches.borrow().iter().map(|b| b.0.len()).collect()
    }

    fn texts(&self) -> Vec<JsString> {
        self.batches
            .borrow()
            .iter()
            .flat_map(|b| b.0.clone())
            .collect()
    }
}

fn manager(fx: &Fx, provider: Option<&Rc<Provider>>) -> Rc<AgentManager> {
    let embedding = provider.map(Provider::config);
    fx.manager_with(|o| {
        o.config.idle_timeout_ms = 0.0;
        o.memory_config.dimensions = CONFIG_DIMS;
        o.memory_config.embedding = embedding;
    })
}

async fn hello(fx: &Fx, manager: &Rc<AgentManager>) -> Option<String> {
    let mut msg = fx.msg("chat-1", "Hello");
    msg.chat_id = "chat-1".to_owned();
    route(manager, msg).await
}

/// The memory of the one live agent, and its id.
fn live_memory(manager: &Rc<AgentManager>) -> (String, AgentDbMemory) {
    let live = manager.live_agents()[0].clone();
    (live.instance().id, live.memory.clone())
}

/// The rows of a memory as `(content, provenance, length of the vector)`.
async fn rows(memory: &AgentDbMemory) -> Vec<(JsString, String, usize)> {
    let mut all = Vec::new();
    for tier in [
        sb_contracts::memory::unified::unified_memory_interface::MemoryTier::Working,
        sb_contracts::memory::unified::unified_memory_interface::MemoryTier::Ephemeral,
        sb_contracts::memory::unified::unified_memory_interface::MemoryTier::Persistent,
    ] {
        for entry in memory.get_by_tier(tier, None).await {
            let entry = entry.borrow();
            all.push((
                entry.base.content.clone(),
                entry
                    .state
                    .embedding_provenance
                    .as_ref()
                    .map_or_else(String::new, |p| p.as_str().to_owned()),
                entry.base.embedding.as_ref().map_or(0, Vec::len),
            ));
        }
    }
    all
}

async fn store(fx: &Fx, at: usize, text: &JsString) {
    memory_of(fx, at)
        .store_conversation("", text, None)
        .await
        .unwrap()
        .unwrap();
}

async fn found(memory: &AgentDbMemory, query: &str, vector: Vec<f64>, limit: f64) -> Vec<JsString> {
    let mut options = UnifiedMemoryQuery {
        embedding: (!vector.is_empty()).then_some(vector),
        ..UnifiedMemoryQuery::default()
    };
    options.base.limit = Some(limit);
    memory
        .retrieve_semantic(&JsString::from(query), options)
        .await
        .unwrap()
        .iter()
        .map(|hit| hit.entry.borrow().base.content.clone())
        .collect()
}

/// The pass's log lines about one agent.
fn pass_lines(agent: &str) -> Vec<String> {
    get_log_ring_buffer()
        .into_iter()
        .filter(|line| {
            line.message
                .to_string_lossy()
                .contains("Agent memory re-embed")
                && line.meta.as_ref().is_some_and(|meta| {
                    meta.get("agentId").and_then(|v| v.as_str()) == Some(&JsString::from(agent))
                })
        })
        .map(|line| line.message.to_string_lossy())
        .collect()
}

/// The previous release: the agent memory has no embedder and stores hash rows.
async fn seed_hash_rows(fx: &Fx) {
    let manager = manager(fx, None);
    hello(fx, &manager).await;
    let at = fx.seen.built.borrow().len() - 1;
    for i in 0..ROWS {
        store(fx, at, &row_text(i)).await;
    }
    start(manager.clone().shutdown()).await.unwrap();
}

#[test]
fn opens_an_agent_memory_with_the_root_memorys_embedder_provider_vectors_at_its_size_and_provenance()
 {
    logged();
    run(async |fx| {
        let provider = Provider::new();
        let manager = manager(&fx, Some(&provider));
        hello(&fx, &manager).await;
        let (id, memory) = live_memory(&manager);
        let text = JsString::from("the agent remembers the lighthouse");
        store(&fx, 0, &text).await;
        let stored = rows(&memory).await;
        let stored = stored.iter().find(|row| row.0 == text).unwrap();
        assert!(provider.singles.borrow().contains(&text));
        assert_eq!(stored.1, PROVIDER_ID);
        assert_eq!(stored.2, PROVIDER_DIMS);
        // A brand-new memory has nothing to re-embed: no pass, no log line.
        manager.when_memory_re_embed_idle().await;
        assert!(provider.batches.borrow().is_empty());
        assert!(pass_lines(&id).is_empty());
    });
}

#[test]
fn re_embeds_old_hash_rows_in_bounded_paced_batches_without_blocking_agent_start_they_become_vector_searchable()
 {
    logged();
    run(async |fx| {
        seed_hash_rows(&fx).await;
        let provider = Provider::new();
        let gate = Task::pending();
        *provider.gate.borrow_mut() = Some(gate.clone());
        let manager = manager(&fx, Some(&provider));

        // Agent start returns while the first batch is still held open.
        assert_eq!(hello(&fx, &manager).await, None);
        let (id, memory) = live_memory(&manager);
        let first = provider.first.borrow().clone().unwrap();
        first.await;
        assert_eq!(memory.count_entries_awaiting_re_embed(), ROWS as f64);

        // Not re-embedded yet: out of the vector index, found by text search.
        let target = row_text(7);
        let by_vector = found(&memory, "", fake_vector(&target), ROWS as f64).await;
        assert!(!by_vector.contains(&target));
        let by_text = found(&memory, "zebra7", Vec::new(), 3.0).await;
        assert!(by_text.contains(&target));

        gate.settle(());
        manager.when_memory_re_embed_idle().await;

        // Bounded: never more than a batch per provider call, every row once.
        assert_eq!(provider.sizes(), [16, 16, 8]);
        let mut texts = provider.texts();
        texts.sort_by(|a, b| a.units().cmp(b.units()));
        texts.dedup();
        assert_eq!(texts.len(), ROWS);
        // Paced: each batch waits the pause after the one before it.
        let at: Vec<f64> = provider.batches.borrow().iter().map(|b| b.1).collect();
        assert!(at.windows(2).all(|w| w[1] - w[0] >= 250.0), "{at:?}");

        for row in rows(&memory).await {
            assert_eq!((row.1.as_str(), row.2), (PROVIDER_ID, PROVIDER_DIMS));
        }
        assert_eq!(memory.count_entries_awaiting_re_embed(), 0.0);
        // The vector path only (empty query text): the row is now in the index.
        let by_vector = found(&memory, "", fake_vector(&target), 1.0).await;
        assert_eq!(by_vector, [target]);

        assert_eq!(
            pass_lines(&id),
            [
                "[AgentManager] Agent memory re-embed started: 40 rows to re-embed",
                "[AgentManager] Agent memory re-embed finished: 40/40 rows re-embedded",
            ]
        );
    });
}

#[test]
fn a_restart_resumes_with_the_rows_left_and_never_redoes_finished_ones() {
    logged();
    run(async |fx| {
        seed_hash_rows(&fx).await;

        // Boot 1 with the embedder: shut down right after the first batch.
        let boot1 = Provider::new();
        let manager1 = manager(&fx, Some(&boot1));
        hello(&fx, &manager1).await;
        let (id, _) = live_memory(&manager1);
        let first = boot1.first.borrow().clone().unwrap();
        first.await;
        // The batch lands, and the pass pauses.
        sleep(1.0).await;
        start(manager1.clone().shutdown()).await.unwrap();
        assert_eq!(boot1.sizes(), [16]);
        assert!(
            pass_lines(&id).contains(
                &"[AgentManager] Agent memory re-embed stopped: 16/40 rows re-embedded".to_owned()
            ),
            "{:?}",
            pass_lines(&id)
        );
        let done = boot1.texts();

        // Boot 2: only the rows left go to the provider.
        let boot2 = Provider::new();
        let manager2 = manager(&fx, Some(&boot2));
        hello(&fx, &manager2).await;
        manager2.when_memory_re_embed_idle().await;
        let sent = boot2.texts();
        assert_eq!(sent.len(), ROWS - 16);
        assert!(sent.iter().all(|text| !done.contains(text)));
        assert_eq!(
            live_memory(&manager2).1.count_entries_awaiting_re_embed(),
            0.0
        );
        start(manager2.clone().shutdown()).await.unwrap();

        // Boot 3: nothing left, so no provider call and no pass.
        let before = pass_lines(&id).len();
        let boot3 = Provider::new();
        let manager3 = manager(&fx, Some(&boot3));
        hello(&fx, &manager3).await;
        manager3.when_memory_re_embed_idle().await;
        assert!(boot3.batches.borrow().is_empty());
        assert!(boot3.singles.borrow().is_empty());
        assert_eq!(pass_lines(&id).len(), before);
    });
}

#[test]
fn without_a_provider_an_agent_memory_keeps_hash_fallback_vectors_at_the_configured_size_unchanged()
{
    logged();
    run(async |fx| {
        let manager = manager(&fx, None);
        hello(&fx, &manager).await;
        let (id, memory) = live_memory(&manager);
        let text = JsString::from("no embedder configured here");
        store(&fx, 0, &text).await;
        let stored = rows(&memory).await;
        let stored = stored.iter().find(|row| row.0 == text).unwrap();
        assert_eq!(stored.1, "histogram");
        assert_eq!(stored.2, CONFIG_DIMS as usize);
        assert_eq!(memory.count_entries_awaiting_re_embed(), 0.0);
        manager.when_memory_re_embed_idle().await;
        assert!(pass_lines(&id).is_empty());
    });
}

/// Not a case of the original's file. `then(async ..).catch(..)`: a pass with nothing to do
/// holds the queue five ticks, and the next one starts in the fifth.
#[test]
fn an_empty_pass_holds_the_queue_as_long_as_the_original_does() {
    run(async |fx| {
        let provider = Provider::new();
        let manager = manager(&fx, Some(&provider));
        hello(&fx, &manager).await;
        let (id, memory) = live_memory(&manager);
        for (passes, expected) in [(1, 5), (2, 9)] {
            manager.when_memory_re_embed_idle().await;
            for _ in 0..passes {
                manager.queue_memory_re_embed(id.clone(), memory.clone());
            }
            let idle = manager.when_memory_re_embed_idle();
            let over = start(async move { idle.await });
            let mut ticks = 0;
            while !over.is_settled() && ticks < 100 {
                yield_now().await;
                ticks += 1;
            }
            assert_eq!(ticks, expected, "{passes} passes");
        }
    });
}
