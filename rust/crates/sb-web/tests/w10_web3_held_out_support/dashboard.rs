//! What the dashboard is registered with.

use std::collections::HashMap;

use sb_contracts::agents::providers::provider_types::ProviderDescriptor;
use sb_contracts::channels::channel_core_interface::*;
use sb_contracts::channels::channel_interface::*;
use sb_contracts::memory::manager::{DecayStats, DecayTierStats, IndexHealth, MemoryHealth};
use sb_contracts::skills::types::{SkillEntry, SkillManifest, SkillStatus, SkillTier};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_memory::memory::unified::StoreError;
use sb_memory::memory::unified::user_profile_store::*;
use sb_nodehost::core::strada_mcp_tool_loader::StradaMcpRuntimeStatus;
use sb_web::dashboard::server_types::*;

use super::*;
use crate::w10_web3_server_support::fakes::task;
use crate::w10_web3_server_support::memory::Condition;

type Answer<T> = Result<T, AppError>;
type Later<T> = LocalFuture<'static, Answer<T>>;

/// One table under the names the traits ask for.
#[derive(Clone)]
pub struct Told(pub Rc<Table>);

impl Condition for Told {
    fn health(&self) -> Answer<MemoryHealth> {
        let health = self.0.ask("memory.getHealth", Vec::new())?;
        Ok(MemoryHealth {
            healthy: flag(&health, "healthy"),
            issues: texts(&health, "issues")
                .into_iter()
                .map(Into::into)
                .collect(),
            storage_usage_percent: number(&health, "storageUsagePercent").unwrap(),
            index_health: IndexHealth::parse(&text(&health, "indexHealth").unwrap()).unwrap(),
        })
    }
    fn decay(&self) -> Option<Answer<DecayStats>> {
        let decay = match self.0.ask_if("memory.getDecayStats", Vec::new())? {
            Ok(decay) => decay,
            Err(error) => return Some(Err(error)),
        };
        let tiers = get(&decay, "tiers").and_then(Value::as_object).unwrap();
        let tiers = tiers.iter().map(|(name, tier)| {
            let of = |member| number(tier, member).unwrap();
            let stats = DecayTierStats {
                entries: of("entries"),
                avg_score: of("avgScore"),
                at_floor: of("atFloor"),
                lambda: of("lambda"),
            };
            (name.to_string_lossy(), stats)
        });
        Some(Ok(DecayStats {
            enabled: flag(&decay, "enabled"),
            tiers: tiers.collect(),
            exempt_domains: texts(&decay, "exemptDomains"),
            total_exempt: number(&decay, "totalExempt").unwrap(),
        }))
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for Told {
    fn name(&self) -> String {
        self.0.channel.clone()
    }
    async fn connect(&self) -> Answer<()> {
        Ok(())
    }
    async fn disconnect(&self) -> Answer<()> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        let healthy = self.0.ask("channel.isHealthy", Vec::new());
        healthy.unwrap() == Value::Bool(true)
    }
}

impl IChannelReceiver for Told {
    fn on_message(&self, _: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Told {
    async fn send_text(&self, _: &str, _: &JsString) -> Answer<()> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Answer<()> {
        Ok(())
    }
}

impl Channel for Told {}
impl IChannelAdapter for Told {}

impl DashboardAgentManager for Told {
    fn get_all_agents(&self) -> Answer<Vec<Value>> {
        self.0.ask("agents.getAllAgents", Vec::new()).map(items)
    }
    fn get_active_count(&self) -> Answer<f64> {
        let count = self.0.ask("agents.getActiveCount", Vec::new())?;
        Ok(count.as_number().unwrap())
    }
}

impl DashboardAgentBudgetTracker for Told {
    fn get_global_usage(&self, cap: Option<f64>) -> Answer<Value> {
        self.0.ask("usages.getGlobalUsage", vec![or_null(cap)])
    }
    fn get_all_agent_usages(&self) -> Answer<Vec<(String, f64)>> {
        let usages = self.0.ask("usages.getAllAgentUsages", Vec::new())?;
        let pairs = items(usages).into_iter().map(|pair| {
            let pair = pair.as_array().unwrap().to_vec();
            let id = pair[0].as_str().unwrap().to_string_lossy();
            (id, pair[1].as_number().unwrap())
        });
        Ok(pairs.collect())
    }
}

impl DashboardDelegationLog for Told {
    fn get_history(&self, limit: Option<f64>) -> Answer<Vec<Value>> {
        let limit = vec![or_null(limit)];
        self.0.ask("delegationLog.getHistory", limit).map(items)
    }
    fn get_stats(&self) -> Answer<Vec<Value>> {
        self.0.ask("delegationLog.getStats", Vec::new()).map(items)
    }
}

impl DashboardDelegationManager for Told {
    fn get_active_delegations(&self, parent: Option<&str>) -> Answer<Vec<Value>> {
        let parent = vec![or_null(parent)];
        let active = self.0.ask("delegations.getActiveDelegations", parent);
        active.map(items)
    }
}

impl DashboardConsolidationEngine for Told {
    fn get_stats(&self) -> Answer<Value> {
        self.0.ask("consolidation.getStats", Vec::new())
    }
}

impl DashboardDeploymentExecutor for Told {
    fn get_history(&self, limit: Option<f64>) -> Answer<Vec<Value>> {
        let limit = vec![or_null(limit)];
        self.0.ask("deployment.getHistory", limit).map(items)
    }
    fn get_stats(&self) -> Answer<Value> {
        self.0.ask("deployment.getStats", Vec::new())
    }
}

impl DashboardSkillManager for Told {
    fn get_entries(&self) -> Answer<Vec<SkillEntry>> {
        let entries = self.0.ask("skills.getEntries", Vec::new())?;
        let entries = items(entries).into_iter().map(|entry| {
            let manifest = get(&entry, "manifest").unwrap();
            SkillEntry {
                manifest: SkillManifest {
                    name: text(manifest, "name").unwrap(),
                    version: text(manifest, "version").unwrap(),
                    description: js(manifest, "description").unwrap(),
                    author: js(manifest, "author"),
                    homepage: text(manifest, "homepage"),
                    triggers: get(manifest, "triggers").map(|_| {
                        let triggers = texts(manifest, "triggers");
                        triggers.into_iter().map(Into::into).collect()
                    }),
                    ..SkillManifest::default()
                },
                status: SkillStatus::parse(&text(&entry, "status").unwrap()).unwrap(),
                tier: SkillTier::parse(&text(&entry, "tier").unwrap()).unwrap(),
                path: text(&entry, "path").unwrap(),
                gate_reason: js(&entry, "gateReason"),
                inject_withheld: None,
                body: js(&entry, "body"),
            }
        });
        Ok(entries.collect())
    }
}

fn runtime_status(status: &Value) -> StradaMcpRuntimeStatus {
    let of = |name| number(status, name).unwrap();
    let refused = get(status, "refusedCopy").unwrap();
    StradaMcpRuntimeStatus {
        installed: flag(status, "installed"),
        source_path: text(status, "sourcePath"),
        version: get(status, "version").unwrap().clone(),
        tool_count: of("toolCount") as usize,
        resource_count: of("resourceCount") as usize,
        prompt_count: of("promptCount") as usize,
        bridge_configured: flag(status, "bridgeConfigured"),
        bridge_connected: flag(status, "bridgeConnected"),
        bridge_state: text(status, "bridgeState").unwrap(),
        available_tool_count: of("availableToolCount") as usize,
        unavailable_tool_count: of("unavailableToolCount") as usize,
        active_editor_port: number(status, "activeEditorPort"),
        active_editor_instance_id: text(status, "activeEditorInstanceId"),
        active_editor_project_name: text(status, "activeEditorProjectName"),
        editor_selection_source: text(status, "editorSelectionSource"),
        editor_discovery_count: of("editorDiscoveryCount"),
        bridge_unavailable_reason: js(status, "bridgeUnavailableReason"),
        last_error: js(status, "lastError"),
        bridge_protocol_version: text(status, "bridgeProtocolVersion"),
        bridge_capability_method_count: of("bridgeCapabilityMethodCount") as usize,
        install_source: None,
        refused_copy: Some((
            text(refused, "path").unwrap(),
            text(refused, "reason").unwrap(),
        )),
    }
}

impl DashboardToolRegistry for Told {
    fn get_all_tools(&self) -> Answer<Vec<Value>> {
        self.0.ask("tools.getAllTools", Vec::new()).map(items)
    }
    fn get_strada_mcp_runtime_status(&self) -> Option<Answer<Option<StradaMcpRuntimeStatus>>> {
        let status = self
            .0
            .ask_if("tools.getStradaMcpRuntimeStatus", Vec::new())?;
        Some(status.map(|v| some(v).as_ref().map(runtime_status)))
    }
    fn try_strada_mcp_reconnect(&self, asked: Option<bool>) -> Option<Later<bool>> {
        let name = "tools.tryStradaMcpReconnect";
        let asked = vec![asked.map_or(Value::Null, Value::Bool)];
        let connected = |v: &Value| *v == Value::Bool(true);
        self.0
            .has(name)
            .then(|| self.0.later(name, asked, connected))
    }
}

impl DashboardOrchestratorSessions for Told {
    fn get_sessions(&self) -> Answer<Vec<(String, f64, f64)>> {
        let sessions = self.0.ask("sessions.getSessions", Vec::new())?;
        let sessions = items(sessions).into_iter().map(|row| {
            let row = row.as_array().unwrap().to_vec();
            let of = |at: usize| row[at].as_number().unwrap();
            (row[0].as_str().unwrap().to_string_lossy(), of(1), of(2))
        });
        Ok(sessions.collect())
    }
}

impl DashboardTaskManager for Told {
    fn list_all_active_tasks(&self) -> Answer<Vec<Task>> {
        let tasks = self.0.ask("tasks.listAllActiveTasks", Vec::new())?;
        let tasks = items(tasks).into_iter().map(|t| {
            let of = |name| text(&t, name).unwrap();
            let mut out = task(&of("id"), &of("chatId"), &of("channelType"), &of("title"));
            out.status = TaskStatus::parse(&of("status")).unwrap();
            out.created_at = number(&t, "createdAt").unwrap();
            out.updated_at = number(&t, "updatedAt").unwrap();
            out
        });
        Ok(tasks.collect())
    }
    fn count_active_foreground_tasks(&self, _: Option<&[String]>) -> Answer<f64> {
        let count = self.0.ask("tasks.countActiveForegroundTasks", Vec::new())?;
        Ok(count.as_number().unwrap())
    }
}

impl DashboardSoulLoader for Told {
    fn get_content(&self) -> Answer<String> {
        let content = self.0.ask("souls.getContent", Vec::new())?;
        Ok(content.as_str().unwrap().to_string_lossy())
    }
    fn get_active_profile(&self) -> Answer<String> {
        let active = self.0.ask("souls.getActiveProfile", Vec::new())?;
        Ok(active.as_str().unwrap().to_string_lossy())
    }
    fn get_profiles(&self) -> Answer<Vec<String>> {
        let profiles = items(self.0.ask("souls.getProfiles", Vec::new())?);
        let profiles = profiles
            .iter()
            .map(|p| p.as_str().unwrap().to_string_lossy());
        Ok(profiles.collect())
    }
    fn get_channel_overrides(&self) -> Answer<Vec<(String, String)>> {
        let overrides = self.0.ask("souls.getChannelOverrides", Vec::new())?;
        let overrides = overrides.as_object().unwrap().iter();
        let pair = |(k, v): (&JsString, &Value)| {
            let v = v.as_str().unwrap().to_string_lossy();
            (k.to_string_lossy(), v)
        };
        Ok(overrides.map(pair).collect())
    }
    fn switch_profile(&self, _: String) -> Later<bool> {
        unreachable!("no route switches the instance's profile")
    }
    fn save_profile(&self, name: String, content: String) -> Later<bool> {
        let args = vec![name.into(), content.into()];
        let saved = |v: &Value| *v == Value::Bool(true);
        self.0.later("souls.saveProfile", args, saved)
    }
    fn delete_profile(&self, name: String) -> Later<bool> {
        let deleted = |v: &Value| *v == Value::Bool(true);
        self.0
            .later("souls.deleteProfile", vec![name.into()], deleted)
    }
}

/// A store's error with the message the table gives.
fn stored(error: AppError) -> StoreError {
    StoreError::Random(error.message)
}

impl AutonomousModeStore for Told {
    fn get_profile(&self, chat_id: &str) -> Option<Result<Option<UserProfile>, StoreError>> {
        let profile = self.0.ask_if("users.getProfile", vec![chat_id.into()])?;
        let read = |profile: Value| UserProfile {
            chat_id: chat_id.to_owned(),
            display_name: None,
            language: String::new(),
            timezone: None,
            active_persona: text(&profile, "activePersona").unwrap_or_default(),
            preferences: get(&profile, "preferences").unwrap().clone(),
            context_summary: None,
            last_topics: Value::Null,
            first_seen_at: 0.0,
            last_seen_at: 0.0,
        };
        Some(profile.map(|v| some(v).map(read)).map_err(stored))
    }
    fn set_autonomous_mode(&self, chat: &str, enabled: bool, until: Option<f64>) -> SetFuture {
        let args = vec![chat.into(), Value::Bool(enabled), or_null(until)];
        let set = self.0.ask("users.setAutonomousMode", args);
        future(set.map(|_| ()).map_err(stored))
    }
    fn is_autonomous_mode(&self, chat_id: &str) -> StateFuture {
        let state = self.0.ask("users.isAutonomousMode", vec![chat_id.into()]);
        let read = |v: Value| AutonomousState {
            enabled: flag(&v, "enabled"),
            expires_at: number(&v, "expiresAt"),
            remaining_ms: number(&v, "remainingMs"),
        };
        future(state.map(read).map_err(stored))
    }
}

impl DashboardUserProfileStore for Told {
    fn set_active_persona(&self, chat_id: &JsString, persona: &str) -> Option<Answer<()>> {
        let args = vec![chat_id.clone().into(), persona.into()];
        let set = self.0.ask_if("users.setActivePersona", args)?;
        Some(set.map(|_| ()))
    }
}

impl DashboardEmbeddingStatusProvider for Told {
    fn get_status(&self) -> Answer<Value> {
        self.0.ask("embedding.getStatus", Vec::new())
    }
}

impl Told {
    fn router(&self, name: &str, n: f64, key: Option<&str>) -> Option<Answer<Vec<Value>>> {
        let asked = self.0.ask_if(name, vec![n.into(), or_null(key)])?;
        Some(asked.map(items))
    }
}

impl DashboardProviderRouter for Told {
    fn get_recent_decisions(&self, n: f64, key: Option<&str>) -> Answer<Vec<Value>> {
        self.router("router.getRecentDecisions", n, key).unwrap()
    }
    fn get_recent_execution_traces(&self, n: f64, k: Option<&str>) -> Option<Answer<Vec<Value>>> {
        self.router("router.getRecentExecutionTraces", n, k)
    }
    fn get_recent_phase_outcomes(&self, n: f64, k: Option<&str>) -> Option<Answer<Vec<Value>>> {
        self.router("router.getRecentPhaseOutcomes", n, k)
    }
    fn get_phase_scoreboard(&self, n: f64, k: Option<&str>) -> Option<Answer<Vec<Value>>> {
        self.router("router.getPhaseScoreboard", n, k)
    }
    fn has_dynamic_scores(&self) -> bool {
        self.0.has("router.getDynamicModelRankings")
            && self.0.has("router.getDynamicProfileSnapshots")
    }
    fn get_dynamic_model_rankings(
        &self,
        workload: &str,
        live: Option<&HashMap<String, Vec<String>>>,
    ) -> Option<Answer<Vec<Value>>> {
        // The map's own order is not kept, so the names are noted sorted.
        let live = live.map(|live| {
            let mut names: Vec<&String> = live.keys().collect();
            names.sort();
            let mut out = Object::new();
            for name in names {
                let models = live[name].iter().map(|m| Value::from(m.as_str()));
                out.insert(name.as_str(), Value::Array(models.collect()));
            }
            Value::Object(out)
        });
        let args = vec![workload.into(), live.unwrap_or(Value::Null)];
        let ranked = self.0.ask_if("router.getDynamicModelRankings", args)?;
        Some(ranked.map(items))
    }
    fn get_dynamic_profile_snapshots(&self) -> Option<Answer<Vec<Value>>> {
        let name = "router.getDynamicProfileSnapshots";
        Some(self.0.ask_if(name, Vec::new())?.map(items))
    }
    fn get_preset(&self) -> Answer<String> {
        let preset = self.0.ask("router.getPreset", Vec::new())?;
        Ok(preset.as_str().unwrap().to_string_lossy())
    }
    fn set_preset(&self, preset: &str) -> Answer<()> {
        let set = self.0.ask("router.setPreset", vec![preset.into()]);
        set.map(|_| ())
    }
}

impl DashboardProviderManager for Told {
    fn list_available(&self) -> Answer<Vec<Value>> {
        self.0.ask("providers.listAvailable", Vec::new()).map(items)
    }
    fn list_execution_candidates(&self, key: Option<&str>) -> Option<Answer<Vec<Value>>> {
        let name = "providers.listExecutionCandidates";
        Some(self.0.ask_if(name, vec![or_null(key)])?.map(items))
    }
    fn list_available_with_models(&self) -> Option<Later<Vec<Value>>> {
        let name = "providers.listAvailableWithModels";
        let list = |v: &Value| items(v.clone());
        self.0
            .has(name)
            .then(|| self.0.later(name, Vec::new(), list))
    }
    fn describe_available(&self) -> Option<Answer<Vec<ProviderDescriptor>>> {
        None
    }
    fn refresh_catalog(&self) -> Option<Later<Value>> {
        let name = "providers.refreshCatalog";
        self.0
            .has(name)
            .then(|| self.0.later(name, Vec::new(), Value::clone))
    }
    fn get_model_catalog_freshness(&self, name: &str) -> Option<Answer<Option<Value>>> {
        let method = "providers.getModelCatalogFreshness";
        Some(self.0.ask_if(method, vec![name.into()])?.map(some))
    }
    fn get_active_info(&self, chat_id: &str) -> Answer<Option<Value>> {
        let active = self.0.ask("providers.getActiveInfo", vec![chat_id.into()]);
        active.map(some)
    }
    fn set_preference(
        &self,
        chat_id: Value,
        provider: JsString,
        model: Value,
        mode: Option<String>,
    ) -> Later<()> {
        let model = match model {
            Value::Undefined => Value::Null,
            model => model,
        };
        let args = vec![chat_id, provider.into(), model, or_null(mode)];
        self.0.later("providers.setPreference", args, |_| ())
    }
}
