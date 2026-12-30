//! The background re-embed of agent memories, and the memory count.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::multi::agent_types::AgentInstance;
use sb_log::logger::{Meta, get_logger, get_logger_safe};
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_memory::memory::unified::agentdb_vector::{RE_EMBED_BATCH_SIZE, ReEmbedOptions};
use sb_rt::{Task, start, yield_now};

use super::lifecycle::{AgentManager, LiveAgent};

/// A quarter of the bootstrap pass's batch: the agent answers turns on the same provider.
pub(super) const AGENT_MEMORY_RE_EMBED_BATCH_SIZE: f64 = (RE_EMBED_BATCH_SIZE / 4) as f64;
pub(super) const AGENT_MEMORY_RE_EMBED_PAUSE_MS: f64 = 250.0;

/// One agent memory's pass.
async fn re_embed(agent_id: String, memory: AgentDbMemory) -> Result<(), AppError> {
    let batch_size = AGENT_MEMORY_RE_EMBED_BATCH_SIZE;
    let pause_ms = AGENT_MEMORY_RE_EMBED_PAUSE_MS;
    // Counted when the pass starts: an agent evicted while queued counts 0.
    let pending = memory.count_entries_awaiting_re_embed();
    if pending == 0.0 {
        return Ok(());
    }
    let mut meta = Meta::new();
    meta.insert("agentId", agent_id.as_str());
    meta.insert("pending", pending);
    meta.insert("batchSize", batch_size);
    meta.insert("pauseMs", pause_ms);
    let _ = get_logger_safe().info(
        format!(
            "[AgentManager] Agent memory re-embed started: {} rows to re-embed",
            sb_js::number::number_to_string(pending)
        ),
        Some(meta),
    );
    let pass = memory.clone();
    let result = start(async move {
        pass.re_embed_hash_entries(ReEmbedOptions {
            batch_size: Some(batch_size),
            pause_ms: Some(pause_ms),
            should_stop: None,
            quiet: true,
        })
        .await
    })
    .await?;
    let mut meta = Meta::new();
    meta.insert("agentId", agent_id.as_str());
    meta.insert("migrated", result.migrated);
    meta.insert("pending", pending);
    meta.insert("left", (pending - result.migrated).max(0.0));
    let _ = get_logger_safe().info(
        format!(
            "[AgentManager] Agent memory re-embed {}: {}/{} rows re-embedded",
            if result.stopped {
                "stopped"
            } else {
                "finished"
            },
            sb_js::number::number_to_string(result.migrated),
            sb_js::number::number_to_string(pending)
        ),
        Some(meta),
    );
    Ok(())
}

impl AgentManager {
    /// Settles once every queued re-embed pass has ended.
    pub fn when_memory_re_embed_idle(&self) -> Task<()> {
        self.memory_re_embed_queue.borrow().clone()
    }

    /// Queues the pass over the rows an agent memory wrote before it had the embedder. Never
    /// awaited by agent start or a turn.
    pub(super) fn queue_memory_re_embed(&self, agent_id: String, memory: AgentDbMemory) {
        let previous = self.memory_re_embed_queue.borrow().clone();
        let next = start(async move {
            previous.await;
            // `.then(async ..)` adopts the pass a tick after it began, `.catch(..)` follows a
            // tick after its end.
            let pass = start(re_embed(agent_id.clone(), memory));
            yield_now().await;
            let outcome = pass.await;
            yield_now().await;
            if let Err(error) = outcome {
                let mut meta = Meta::new();
                meta.insert("agentId", agent_id.as_str());
                meta.insert("error", error.message);
                let _ = get_logger_safe().warn(
                    "[AgentManager] Agent memory re-embed failed; its rows stay on text search",
                    Some(meta),
                );
            }
        });
        *self.memory_re_embed_queue.borrow_mut() = next;
    }

    pub(super) fn sync_memory_count(&self, live: &Rc<LiveAgent>) -> Result<(), AppError> {
        // Evicted meanwhile: its memory is closed.
        let key = live.instance.borrow().key.clone();
        if !self
            .agents
            .borrow()
            .get(&key)
            .is_some_and(|held| Rc::ptr_eq(held, live))
        {
            return Ok(());
        }

        let total_entries = match live.memory.get_stats() {
            Ok(stats) => stats.base.total_entries,
            Err(error) => {
                if let Ok(logger) = get_logger() {
                    let mut meta = Meta::new();
                    meta.insert("agentId", live.instance.borrow().id.as_str());
                    meta.insert("error", error.message);
                    let _ =
                        logger.debug("Skipping memory-count sync for inactive agent", Some(meta));
                }
                return Ok(());
            }
        };

        self.enforce_memory_cap(live, total_entries);

        let instance = live.instance();
        if instance.memory_entry_count == total_entries {
            return Ok(());
        }
        self.opts
            .registry
            .update_memory_count(&instance.id, total_entries)?;
        *live.instance.borrow_mut() = AgentInstance {
            memory_entry_count: total_entries,
            ..instance
        };
        Ok(())
    }
}
