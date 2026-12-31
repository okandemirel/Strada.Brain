//! Resolving, creating and reloading an agent, and building its memory and orchestrator.

use std::rc::Rc;

use sb_agent::agents::orchestrator::OrchestratorOptions;
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_contracts::AppError;
use sb_contracts::agents::multi::agent_types::{
    AgentInstance, AgentLifecycleEvent, AgentStatus, create_agent_id, resolve_agent_key,
};
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::memory::unified::unified_memory_interface::default_memory_config;
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_memory::memory::unified::agentdb_adapter::AgentDbAdapter;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_rt::{date_now, start, yield_now};
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

use super::lifecycle::{AgentManager, LiveAgent};
use super::types::{AgentManagerError, AgentOrchestrator};
use crate::agents::multi::agent_budget_tracker::CostOptions;

/// `/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i`.
fn is_uuid(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

impl AgentManager {
    /// The cap a new agent is created with: the unified default when set, else the config's.
    fn resolve_default_agent_cap_usd(&self) -> Result<f64, AppError> {
        let manager = self.unified_budget_manager.borrow().clone();
        if let Some(manager) = manager {
            let config = manager
                .get_config()
                .map_err(|e| AppError::new(e.to_string()))?;
            let unified = config.sub_limits.agent_default_usd;
            if unified.is_finite() && unified > 0.0 {
                return Ok(unified);
            }
        }
        Ok(self.opts.config.default_budget_usd)
    }

    /// The live default agent cap, which the root's delegations run under too.
    pub fn get_default_agent_cap_usd(&self) -> Result<f64, AppError> {
        self.resolve_default_agent_cap_usd()
    }

    /// The live agent of a message: in memory, else persisted from an earlier run, else new.
    /// One creation per key at a time.
    pub(super) async fn resolve_agent(
        self: Rc<Self>,
        msg: IncomingMessage,
    ) -> Result<Rc<LiveAgent>, AppError> {
        let stable = msg
            .conversation_id
            .as_deref()
            .map(sb_js::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(&msg.chat_id);
        let key = resolve_agent_key(&msg.channel_type, stable);

        let existing = self.agents.borrow().get(&key).cloned();
        if let Some(existing) = existing {
            return self.sync_live_agent_chat_id(existing, &msg.chat_id);
        }

        let in_flight = self.creating.borrow().get(&key).cloned();
        if let Some(in_flight) = in_flight {
            // `return inflight` from an async function: adopted a tick later.
            yield_now().await;
            return in_flight.await;
        }

        let pending = if let Some(persisted) = self.opts.registry.get_by_key(&key)? {
            let load = start(self.clone().load_agent(persisted));
            let this = self.clone();
            let chat_id = msg.chat_id.clone();
            start(async move {
                let live = load.await?;
                // An agent evicted before comes back active.
                let instance = live.instance();
                if instance.status == AgentStatus::Evicted {
                    this.opts
                        .registry
                        .update_status(&instance.id, AgentStatus::Active)?;
                    *live.instance.borrow_mut() = AgentInstance {
                        status: AgentStatus::Active,
                        ..instance
                    };
                }
                this.sync_live_agent_chat_id(live, &chat_id)
            })
        } else {
            start(self.clone().create_agent(
                key.clone(),
                msg.channel_type.clone(),
                msg.chat_id.clone(),
            ))
        };
        self.creating
            .borrow_mut()
            .replace(key.clone(), pending.clone());
        let result = pending.await;
        self.creating.borrow_mut().remove(&key);
        result
    }

    async fn create_agent(
        self: Rc<Self>,
        key: String,
        channel_type: ChannelType,
        chat_id: String,
    ) -> Result<Rc<LiveAgent>, AppError> {
        // At capacity: evict the oldest idle agent.
        if self.agents.borrow().len() as f64 >= self.opts.config.max_concurrent {
            self.evict_oldest_idle();
        }

        let id = create_agent_id().map_err(|e| AppError::new(e.to_string()))?;
        let now = date_now();

        let (memory, orchestrator) = start(self.clone().build_agent_resources(id.clone())).await?;

        let instance = AgentInstance {
            id,
            key: key.clone(),
            channel_type,
            chat_id,
            status: AgentStatus::Active,
            created_at: now,
            last_activity: now,
            budget_cap_usd: self.resolve_default_agent_cap_usd()?,
            memory_entry_count: 0.0,
        };
        self.opts.registry.upsert(&instance)?;

        let live = Rc::new(LiveAgent {
            instance: instance.clone().into(),
            orchestrator,
            memory,
        });
        self.agents.borrow_mut().replace(key, live.clone());
        self.sync_memory_count(&live)?;

        self.opts.event_bus.emit(&LearningEvent::AgentCreated(
            self.build_lifecycle_event(&instance),
        ));
        Ok(live)
    }

    /// Reloads a persisted agent: a new orchestrator over its memory.
    pub(super) async fn load_agent(
        self: Rc<Self>,
        persisted: AgentInstance,
    ) -> Result<Rc<LiveAgent>, AppError> {
        let (memory, orchestrator) =
            start(self.clone().build_agent_resources(persisted.id.clone())).await?;

        let key = persisted.key.clone();
        let live = Rc::new(LiveAgent {
            instance: persisted.into(),
            orchestrator,
            memory,
        });
        self.agents.borrow_mut().replace(key, live.clone());
        self.sync_memory_count(&live)?;
        Ok(live)
    }

    /// An agent's memory and orchestrator.
    async fn build_agent_resources(
        self: Rc<Self>,
        agent_id: String,
    ) -> Result<(AgentDbMemory, Rc<dyn AgentOrchestrator>), AppError> {
        // The id goes into a path.
        if !is_uuid(&agent_id) {
            return Err(AgentManagerError::InvalidAgentId(agent_id).into());
        }

        let directory = sb_js::path::join(&[
            self.opts.memory_config.db_base_path.as_str(),
            "agents",
            agent_id.as_str(),
        ]);
        // It may exist already.
        let _ = std::fs::create_dir_all(&directory);

        // `{ dbPath, dimensions, ...embedding }`, over the store's defaults.
        let embedding = self.opts.memory_config.embedding.clone();
        let mut config = default_memory_config();
        config.db_path = directory;
        config.dimensions = self.opts.memory_config.dimensions;
        if let Some(embedding) = &embedding {
            config.dimensions = embedding.dimensions;
            config.embedding_provider = embedding.embedding_provider.clone();
            config.embedding_provider_batch = embedding.embedding_provider_batch.clone();
            config.embedding_provider_id = embedding.embedding_provider_id.clone();
        }
        let memory = AgentDbMemory::new(config, self.opts.memory_db.clone());
        let opened = memory.clone();
        // It answers its failure in the result, which is not read.
        let _ = start(async move { opened.initialize().await }).await;

        let adapter = AgentDbAdapter::new(memory.clone());
        let profile_store = self
            .opts
            .user_profile_store
            .clone()
            .or_else(|| adapter.get_user_profile_store());

        let orchestrator = (self.opts.create_orchestrator)(self.orchestrator_options(
            &agent_id,
            Rc::new(adapter),
            profile_store,
        ))?;

        // A getter: bootstrap builds the generator in a later step.
        let generator = self
            .opts
            .framework_prompt_generator
            .as_ref()
            .and_then(|get| get());
        if let Some(generator) = generator {
            orchestrator.set_framework_prompt_generator(generator)?;
        }
        let bus = self.workspace_bus.borrow().clone();
        if let Some(bus) = bus {
            orchestrator.set_workspace_bus(bus);
        }
        let lifecycle = self.monitor_lifecycle.borrow().clone();
        if let Some(lifecycle) = lifecycle {
            orchestrator.set_monitor_lifecycle(lifecycle);
        }
        if let Some(storage) = &self.opts.goal_storage {
            orchestrator.set_goal_storage(storage.clone());
        }
        let budget = self.unified_budget_manager.borrow().clone();
        if let Some(budget) = budget {
            orchestrator.set_unified_budget_manager(budget);
        }
        if let Some(store) = &self.opts.task_checkpoint_store {
            orchestrator.set_task_checkpoint_store(store.clone());
        }
        let handler = self.command_handler.borrow().clone();
        if let Some(handler) = handler {
            orchestrator.set_command_gate(Some(handler));
        }

        let factory = self.delegation_tool_factory.borrow().clone();
        if let Some(factory) = factory {
            for tool in factory(&agent_id, 0.0)? {
                orchestrator.add_tool(tool)?;
            }
        }

        if embedding.is_some_and(|e| e.embedding_provider.is_some()) {
            self.queue_memory_re_embed(agent_id, memory.clone());
        }

        Ok((memory, orchestrator))
    }

    /// The argument of the per-agent `new Orchestrator({..})`.
    fn orchestrator_options(
        self: &Rc<Self>,
        agent_id: &str,
        memory_manager: Rc<dyn IMemoryManager>,
        profile_store: Option<Rc<sb_memory::memory::unified::user_profile_store::UserProfileStore>>,
    ) -> OrchestratorOptions {
        let opts = &self.opts;
        let mut o = OrchestratorOptions::new(
            opts.provider_manager.clone(),
            opts.tool_registry.get_all_tools(),
            opts.channel.clone(),
            opts.project_path.clone(),
            opts.provider_health.clone(),
        );
        opts.shared_orchestrator_deps.apply(&mut o);
        // The live map, as the root gets it.
        o.live_tool_metadata = Some(opts.tool_registry.get_metadata_map());
        o.read_only = opts.read_only;
        o.require_confirmation = opts.require_confirmation;
        o.memory_manager = Some(memory_manager);
        o.rag_pipeline = opts.rag_pipeline.clone();
        o.default_language = opts.default_language.clone();
        o.stream_initial_timeout_ms = opts.stream_initial_timeout_ms;
        o.stream_stall_timeout_ms = opts.stream_stall_timeout_ms;
        o.streaming_enabled = opts.streaming_enabled;
        o.strada_deps = Some(opts.strada_deps.clone());
        o.strada_config = opts.strada_config.clone();
        o.goal_decomposer = opts.goal_decomposer.clone();
        o.get_identity_state = opts.get_identity_state.clone();
        o.re_retrieval_config = opts.re_retrieval_config.clone();
        o.embedding_provider = opts.embedding_provider.clone();
        o.user_profile_store = profile_store;
        o.authorized_paths_store = opts.authorized_paths_store.clone();
        o.soul_loader = opts.soul_loader.clone();
        o.dm_policy = opts.dm_policy.clone();
        o.supervisor_brain = opts.supervisor_brain.clone();
        o.vault_registry = opts.vault_registry.clone();
        o.vault_write_hook_budget_ms = opts.vault_write_hook_budget_ms;
        o.provider_router = opts.provider_router.clone();
        o.env = Some(Rc::new(opts.env.clone()));
        let this = self.clone();
        let agent_id = agent_id.to_owned();
        o.on_usage = Some(Rc::new(move |usage: TaskUsageEvent| {
            this.record_usage(&agent_id, usage)
        }));
        o
    }

    /// Books one usage event of an agent, once.
    fn record_usage(&self, agent_id: &str, usage: TaskUsageEvent) -> Result<(), AppError> {
        let provider = usage.provider;
        let cost_usd = estimate_cost_with_cache(
            &CacheableTokenUsage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_creation_input_tokens: usage.cache_creation_input_tokens,
                cache_read_input_tokens: usage.cache_read_input_tokens,
                model: usage.model.clone(),
            },
            &provider,
        );
        if cost_usd <= 0.0 {
            return Ok(());
        }
        let model = usage.model.unwrap_or(provider);
        // One row per cost: both ledgers write the same table.
        let unified = self.unified_budget_manager.borrow().clone();
        if let Some(unified) = unified {
            return unified
                .record_cost(
                    cost_usd,
                    BudgetSource::Agent,
                    &CostMetadata {
                        model: Some(model),
                        tokens_in: Some(usage.input_tokens),
                        tokens_out: Some(usage.output_tokens),
                        agent_id: Some(agent_id.to_owned()),
                        ..CostMetadata::default()
                    },
                )
                .map_err(|e| AppError::new(e.to_string()));
        }
        self.opts.budget_tracker.record_cost(
            &agent_id.to_owned(),
            cost_usd,
            Some(&CostOptions {
                model: Some(model),
                tokens_in: Some(usage.input_tokens),
                tokens_out: Some(usage.output_tokens),
                trigger_name: None,
                reservation_id: None,
            }),
        )
    }

    pub(super) fn build_lifecycle_event(&self, instance: &AgentInstance) -> AgentLifecycleEvent {
        AgentLifecycleEvent {
            agent_id: instance.id.clone(),
            key: instance.key.clone(),
            channel_type: instance.channel_type.clone(),
            chat_id: instance.chat_id.clone(),
            timestamp: date_now(),
        }
    }
}
