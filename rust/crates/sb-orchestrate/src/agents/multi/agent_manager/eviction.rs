//! Idle eviction, eviction to make room, and the memory cap.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::multi::agent_types::AgentStatus;
use sb_contracts::core::event_bus::LearningEvent;
use sb_log::logger::{Meta, get_logger};
use sb_rt::{Thrown, date_now, detach, start};

use super::lifecycle::{AgentManager, LiveAgent};

impl AgentManager {
    /// Evicts the agents idle longer than `idleTimeoutMs`.
    pub fn evict_idle_agents(self: &Rc<Self>) {
        let now = date_now();
        let mut to_evict = Vec::new();

        let snapshot: Vec<(String, Rc<LiveAgent>)> = self
            .agents
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (key, live) in snapshot {
            let (status, last_activity) = {
                let instance = live.instance.borrow();
                (instance.status, instance.last_activity)
            };
            if (status == AgentStatus::Active || status == AgentStatus::BudgetExceeded)
                && now - last_activity > self.opts.config.idle_timeout_ms
                // Never an agent with a request in flight or an active task.
                && !self.is_agent_busy(&live)
            {
                to_evict.push(key);
            }
        }

        for key in to_evict {
            let live = self.agents.borrow().get(&key).cloned();
            match live {
                Some(live) => self.detach_eviction(key, live),
                // A listener's own sweep removed it: the original reads `orchestrator` of
                // nothing inside the eviction nobody awaits.
                None => detach("AgentManager.evictAgent", async {
                    Err(Thrown(
                        "Cannot read properties of undefined (reading 'orchestrator')".into(),
                    ))
                }),
            }
        }
    }

    /// Evicts the oldest idle agent to make room for a new one; none if all are active.
    pub(super) fn evict_oldest_idle(self: &Rc<Self>) {
        let now = date_now();
        let mut oldest_key: Option<String> = None;
        let mut oldest_activity = f64::INFINITY;

        let snapshot: Vec<(String, Rc<LiveAgent>)> = self
            .agents
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (key, live) in snapshot {
            let last_activity = live.instance.borrow().last_activity;
            if now - last_activity > self.opts.config.idle_timeout_ms
                && last_activity < oldest_activity
                && !self.is_agent_busy(&live)
            {
                oldest_activity = last_activity;
                oldest_key = Some(key);
            }
        }

        if let Some(key) = oldest_key {
            let live = self.agents.borrow().get(&key).cloned();
            if let Some(live) = live {
                self.detach_eviction(key, live);
            }
        }
    }

    /// `void this.evictAgent(..)`.
    fn detach_eviction(self: &Rc<Self>, key: String, live: Rc<LiveAgent>) {
        let this = self.clone();
        detach("AgentManager.evictAgent", async move {
            this.evict_agent(key, live)
                .await
                .map_err(|e| Thrown(e.message))
        });
    }

    /// Closes an agent: out of the map, marked evicted, then its memory closed.
    async fn evict_agent(self: Rc<Self>, key: String, live: Rc<LiveAgent>) -> Result<(), AppError> {
        live.orchestrator.cleanup_sessions()?;
        let session_writes_settled = live.orchestrator.dispose();

        // Out of the map at once: callers see it immediately.
        self.agents.borrow_mut().remove(&key);

        let instance = live.instance();
        self.opts
            .registry
            .update_status(&instance.id, AgentStatus::Evicted)?;

        self.opts.event_bus.emit(&LearningEvent::AgentEvicted(
            self.build_lifecycle_event(&instance),
        ));

        // Memory last, after the session writes into it.
        session_writes_settled.await;
        let memory = live.memory.clone();
        let _ = start(async move { memory.shutdown().await }).await;
        Ok(())
    }

    /// Warns when an agent's memory is over its configured cap; a cap of zero or less is none.
    pub(super) fn enforce_memory_cap(&self, live: &LiveAgent, total_entries: f64) {
        let cap = self.opts.config.max_memory_entries;
        if cap == 0.0 || cap.is_nan() || cap <= 0.0 || total_entries <= cap {
            return;
        }
        let instance = live.instance();
        if let Ok(logger) = get_logger() {
            let mut meta = Meta::new();
            meta.insert("agentId", instance.id.as_str());
            meta.insert("key", instance.key.as_str());
            meta.insert("totalEntries", total_entries);
            meta.insert("maxMemoryEntries", cap);
            let _ = logger.warn("Agent memory exceeds configured cap", Some(meta));
        }
    }
}
