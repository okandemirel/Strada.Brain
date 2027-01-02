//! What the handler calls on each collaborator, and the real types behind it.

use std::rc::Rc;

use sb_acceptance::campaign::campaign_status::CampaignStatusSnapshot;
use sb_agent::agents::orchestrator::{Orchestrator, Resubmission};
use sb_budget::budget::budget_config_store::BudgetConfigUpdate;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTrace, PhaseOutcome, PhaseScore, RoutingDecision, RoutingPreset,
};
use sb_contracts::agents::providers::provider_preferences::ProviderSelectionMode;
use sb_contracts::agents::providers::provider_types::{
    ProviderActiveInfo, ProviderDescriptor, ProviderExecutionCandidate,
};
use sb_contracts::channels::channel_core_interface::IChannelSender;
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::daemon::real_tree_guardian::RealTreeGuardianSnapshot;
use sb_contracts::learning::types::RuntimeArtifact;
use sb_contracts::tasks::command_handler::ChatCommandGate;
use sb_contracts::tasks::types::{Task, TaskCancelReason};
use sb_contracts::vault::vault_interface::IVault;
use sb_goals::tasks::checkpoint_replay::{ReplayStart, ReplayTasks};
use sb_js::JsString;
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_learning::learning::runtime_artifact_manager::{
    RecentArtifactsOptions, RuntimeArtifactManager,
};
use sb_memory::memory::unified::user_profile_store::{AutonomousModeStore, UserProfileStore};
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_providers::agents::providers::selection::routing_info::SeatModels;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::Task as RtTask;
use sb_verify::agents::autonomy::built_as_specified::BuiltAsSpecifiedReport;

use crate::Error;
use crate::tasks::task_manager::{SubmitOptions, TaskManager};

/// A channel as the handler uses it: it sends, and may be able to ask.
pub trait ChatChannel: IChannelSender + Channel {}

impl<T: IChannelSender + Channel> ChatChannel for T {}

/// The slice of `TaskManager`.
pub trait CommandTasks: ReplayTasks {
    fn task_status(&self, task_id: &str) -> Result<Option<Task>, AppError>;
    fn list_tasks(&self, chat_id: &str, limit: Option<f64>) -> Result<Vec<Task>, AppError>;
    fn submit(
        &self,
        chat_id: &str,
        channel_type: &str,
        prompt: &JsString,
        user_id: &str,
    ) -> Result<Task, AppError>;
    fn cancel(&self, task_id: &str, reason: TaskCancelReason) -> Result<bool, AppError>;
    fn pause_task(&self, task_id: &str) -> Result<bool, AppError>;
    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError>;
}

impl CommandTasks for TaskManager {
    fn task_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.get_status(task_id).map_err(Error::into_app)
    }

    fn list_tasks(&self, chat_id: &str, limit: Option<f64>) -> Result<Vec<Task>, AppError> {
        TaskManager::list_tasks(self, chat_id, limit).map_err(Error::into_app)
    }

    fn submit(
        &self,
        chat_id: &str,
        channel_type: &str,
        prompt: &JsString,
        user_id: &str,
    ) -> Result<Task, AppError> {
        let options = SubmitOptions {
            user_id: Some(user_id.to_owned()),
            ..SubmitOptions::default()
        };
        TaskManager::submit(self, chat_id, channel_type, prompt, options).map_err(Error::into_app)
    }

    fn cancel(&self, task_id: &str, reason: TaskCancelReason) -> Result<bool, AppError> {
        TaskManager::cancel(self, task_id, Some(reason)).map_err(Error::into_app)
    }

    fn pause_task(&self, task_id: &str) -> Result<bool, AppError> {
        TaskManager::pause_task(self, task_id).map_err(Error::into_app)
    }

    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        TaskManager::resume_task(self, task_id).map_err(Error::into_app)
    }
}

/// The slice of `ProviderManager`; `SeatModels` is what `/routing info` reads from it.
pub trait CommandProviders: SeatModels {
    fn active_info(&self, identity_key: &str) -> Result<ProviderActiveInfo, AppError>;
    fn list_execution_candidates(
        &self,
        identity_key: &str,
    ) -> Result<Vec<ProviderExecutionCandidate>, AppError>;
    fn worker_providers(&self) -> Result<Vec<ProviderExecutionCandidate>, AppError>;
    /// `describeAvailable?.()`.
    fn describe_available(&self) -> Result<Option<Vec<ProviderDescriptor>>, AppError>;
    /// `getProviderCapabilities?.()`.
    fn provider_capabilities(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<
        Option<sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities>,
        AppError,
    >;
    fn clear_preference(&self, identity_key: &str) -> Result<(), AppError>;
    fn set_preference(
        &self,
        identity_key: &str,
        provider_name: &str,
        model: Option<&str>,
        mode: ProviderSelectionMode,
    ) -> Result<(), AppError>;
    fn is_available(&self, provider_name: &str) -> Result<bool, AppError>;
}

impl CommandProviders for ProviderManager {
    fn active_info(&self, identity_key: &str) -> Result<ProviderActiveInfo, AppError> {
        ProviderManager::get_active_info(self, identity_key)
    }

    fn list_execution_candidates(
        &self,
        identity_key: &str,
    ) -> Result<Vec<ProviderExecutionCandidate>, AppError> {
        ProviderManager::list_execution_candidates(self, Some(identity_key))
    }

    fn worker_providers(&self) -> Result<Vec<ProviderExecutionCandidate>, AppError> {
        Ok(ProviderManager::list_available(self))
    }

    fn describe_available(&self) -> Result<Option<Vec<ProviderDescriptor>>, AppError> {
        Ok(Some(ProviderManager::describe_available(self)))
    }

    fn provider_capabilities(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<
        Option<sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities>,
        AppError,
    > {
        Ok(ProviderManager::get_provider_capabilities(
            self, name, model,
        ))
    }

    fn clear_preference(&self, identity_key: &str) -> Result<(), AppError> {
        ProviderManager::clear_preference(self, identity_key)
    }

    fn set_preference(
        &self,
        identity_key: &str,
        provider_name: &str,
        model: Option<&str>,
        mode: ProviderSelectionMode,
    ) -> Result<(), AppError> {
        ProviderManager::set_preference(self, identity_key, provider_name, model, Some(mode))
    }

    fn is_available(&self, provider_name: &str) -> Result<bool, AppError> {
        Ok(ProviderManager::is_available(self, provider_name))
    }
}

/// The slice of `UnifiedBudgetManager`.
pub trait CommandBudget {
    fn set_interactive_token_budget(&self, tokens: f64) -> Result<(), AppError>;
}

impl CommandBudget for UnifiedBudgetManager {
    fn set_interactive_token_budget(&self, tokens: f64) -> Result<(), AppError> {
        let update = BudgetConfigUpdate {
            interactive_token_budget: Some(tokens),
            ..BudgetConfigUpdate::default()
        };
        self.update_config(&update)
            .map_err(|error| AppError::new(error.to_string()))
    }
}

/// The slice of `UserProfileStore`: the autonomous mode of `/autonomous`, and the persona.
pub trait CommandProfiles: AutonomousModeStore {
    fn set_active_persona(&self, identity_key: &str, persona: &str) -> Result<(), AppError>;
}

impl CommandProfiles for UserProfileStore {
    fn set_active_persona(&self, identity_key: &str, persona: &str) -> Result<(), AppError> {
        UserProfileStore::set_active_persona(self, identity_key, persona)
            .map_err(|error| AppError::new(error.to_string()))
    }
}

/// The slice of `SoulLoader`.
pub trait CommandPersonas {
    fn active_profile(&self) -> Result<String, AppError>;
    fn profiles(&self) -> Result<Vec<String>, AppError>;
    fn is_custom_profile(&self, name: &str) -> Result<bool, AppError>;
    fn delete_profile(
        self: Rc<Self>,
        name: String,
    ) -> sb_contracts::LocalFuture<'static, Result<bool, AppError>>;
}

impl CommandPersonas for SoulLoader {
    fn active_profile(&self) -> Result<String, AppError> {
        Ok(self.get_active_profile())
    }

    fn profiles(&self) -> Result<Vec<String>, AppError> {
        Ok(self.get_profiles())
    }

    fn is_custom_profile(&self, name: &str) -> Result<bool, AppError> {
        Ok(SoulLoader::is_custom_profile(self, name))
    }

    fn delete_profile(
        self: Rc<Self>,
        name: String,
    ) -> sb_contracts::LocalFuture<'static, Result<bool, AppError>> {
        Box::pin(async move {
            SoulLoader::delete_profile(self, name)
                .await
                .map_err(|error| AppError::new(error.to_string()))
        })
    }
}

/// `Pick<RuntimeArtifactManager, "getRecentArtifactsForIdentity">`.
pub trait RecentArtifacts {
    fn recent_artifacts_for_identity(
        &self,
        identity_key: &str,
        options: &RecentArtifactsOptions,
    ) -> Result<Vec<RuntimeArtifact>, AppError>;
}

impl RecentArtifacts for RuntimeArtifactManager {
    fn recent_artifacts_for_identity(
        &self,
        identity_key: &str,
        options: &RecentArtifactsOptions,
    ) -> Result<Vec<RuntimeArtifact>, AppError> {
        self.get_recent_artifacts_for_identity(identity_key, options)
            .map_err(|error| AppError::new(error.to_string()))
    }
}

/// The slice of `ProviderRouter`; `None` is a method the router does not have.
pub trait ProviderRouterRef {
    fn preset(&self) -> Result<String, AppError>;
    fn set_preset(&self, preset: RoutingPreset) -> Result<(), AppError>;
    fn recent_decisions(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Vec<RoutingDecision>, AppError>;
    fn recent_execution_traces(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<ExecutionTrace>>, AppError> {
        let _ = (n, identity_key);
        Ok(None)
    }
    fn recent_phase_outcomes(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<PhaseOutcome>>, AppError> {
        let _ = (n, identity_key);
        Ok(None)
    }
    fn phase_scoreboard(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<PhaseScore>>, AppError> {
        let _ = (n, identity_key);
        Ok(None)
    }
}

impl ProviderRouterRef for ProviderRouter {
    fn preset(&self) -> Result<String, AppError> {
        Ok(self.get_preset().to_owned())
    }

    fn set_preset(&self, preset: RoutingPreset) -> Result<(), AppError> {
        ProviderRouter::set_preset(self, preset);
        Ok(())
    }

    fn recent_decisions(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Vec<RoutingDecision>, AppError> {
        Ok(self.get_recent_decisions(n, Some(identity_key)))
    }

    fn recent_execution_traces(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<ExecutionTrace>>, AppError> {
        Ok(Some(
            self.get_recent_execution_traces(n, Some(identity_key)),
        ))
    }

    fn recent_phase_outcomes(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<PhaseOutcome>>, AppError> {
        Ok(Some(self.get_recent_phase_outcomes(n, Some(identity_key))))
    }

    fn phase_scoreboard(
        &self,
        n: f64,
        identity_key: &str,
    ) -> Result<Option<Vec<PhaseScore>>, AppError> {
        Ok(Some(self.get_phase_scoreboard(n, Some(identity_key))))
    }
}

/// What `resubmitBlockedTask` answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resubmitted {
    pub submitted: bool,
    pub reason: Option<String>,
}

/// The checkpoint resume entry points of the orchestrator.
pub trait ResumeOrchestrator {
    fn continue_from_checkpoint(
        self: Rc<Self>,
        chat_id: String,
        task_id: String,
        user_id: Option<String>,
    ) -> sb_contracts::LocalFuture<'static, Result<ReplayStart, AppError>>;

    fn resubmit_blocked_task(
        self: Rc<Self>,
        task_id: String,
        user_id: Option<String>,
    ) -> sb_contracts::LocalFuture<'static, Result<Resubmitted, AppError>>;
}

impl ResumeOrchestrator for Orchestrator {
    fn continue_from_checkpoint(
        self: Rc<Self>,
        chat_id: String,
        task_id: String,
        user_id: Option<String>,
    ) -> sb_contracts::LocalFuture<'static, Result<ReplayStart, AppError>> {
        let run = Orchestrator::continue_from_checkpoint(self, chat_id, Some(task_id), user_id);
        Box::pin(async move { Ok(run.await) })
    }

    fn resubmit_blocked_task(
        self: Rc<Self>,
        task_id: String,
        user_id: Option<String>,
    ) -> sb_contracts::LocalFuture<'static, Result<Resubmitted, AppError>> {
        let outcome = Orchestrator::resubmit_blocked_task(&self, &task_id, user_id.as_deref());
        let (submitted, reason) = match outcome {
            Resubmission::Submitted => (true, None),
            Resubmission::NotFound { reason } | Resubmission::Error { reason } => {
                (false, Some(reason))
            }
        };
        Box::pin(async move { Ok(Resubmitted { submitted, reason }) })
    }
}

/// The slice of `VaultRegistry`.
pub trait VaultLookup {
    fn get(&self, id: &str) -> Result<Option<Rc<dyn IVault>>, AppError>;
    fn list(&self) -> Result<Vec<Rc<dyn IVault>>, AppError>;
    fn create_and_register(
        self: Rc<Self>,
        root_path: String,
    ) -> sb_contracts::LocalFuture<'static, Result<Rc<dyn IVault>, AppError>>;
    fn track_init(&self, vault: &Rc<dyn IVault>, init: RtTask<Result<(), AppError>>);
}

impl VaultLookup for VaultRegistry {
    fn get(&self, id: &str) -> Result<Option<Rc<dyn IVault>>, AppError> {
        Ok(VaultRegistry::get(self, id))
    }

    fn list(&self) -> Result<Vec<Rc<dyn IVault>>, AppError> {
        sb_contracts::traits::VaultDirectory::list(self)
    }

    fn create_and_register(
        self: Rc<Self>,
        root_path: String,
    ) -> sb_contracts::LocalFuture<'static, Result<Rc<dyn IVault>, AppError>> {
        Box::pin(async move { VaultRegistry::create_and_register(&self, &root_path).await })
    }

    fn track_init(&self, vault: &Rc<dyn IVault>, init: RtTask<Result<(), AppError>>) {
        VaultRegistry::track_init(self, vault, init);
    }
}

/// The slice of `CampaignManager` the channels' status commands need. A `None` is a method the
/// source does not have.
pub trait CampaignStatusSource {
    /// The layer behind this source, so a test can tell which one was wired.
    #[cfg(any(test, feature = "test-hooks"))]
    fn layer_for_tests(&self) -> *const () {
        std::ptr::null()
    }
    fn describe_status(&self, chat_id: &str) -> Result<Option<CampaignStatusSnapshot>, AppError>;
    /// Revives this chat's newest stopped campaign; the caller must own it.
    fn revive_by_command(
        &self,
        chat_id: String,
        user_id: String,
    ) -> sb_contracts::LocalFuture<'static, Result<bool, AppError>>;
    /// Stops this chat's active campaign; the caller must own it.
    fn cancel_by_command(
        &self,
        chat_id: &str,
        user_id: &str,
    ) -> Option<sb_contracts::LocalFuture<'static, Result<bool, AppError>>> {
        let _ = (chat_id, user_id);
        None
    }
    /// Lets the campaign layer's sentences ask the rule its commands answer to.
    fn set_command_gate(&self, gate: ChatCommandGate) {
        let _ = gate;
    }
    /// `/campaign rows [milestone]`; `Some(Ok(None))` when there is no campaign.
    fn describe_rows(
        &self,
        chat_id: &str,
        milestone_id: Option<&JsString>,
    ) -> Option<Result<Option<JsString>, AppError>> {
        let _ = (chat_id, milestone_id);
        None
    }
    /// Whether the source has `waiveByCommand`.
    fn can_waive(&self) -> bool {
        false
    }
    /// Waives GDD rows; the caller must own the campaign. Tells the chat itself.
    fn waive_by_command(
        &self,
        chat_id: String,
        user_id: String,
        target: sb_js::JsString,
        reason: sb_js::JsString,
    ) -> sb_contracts::LocalFuture<'static, Result<bool, AppError>> {
        let _ = (chat_id, user_id, target, reason);
        Box::pin(std::future::ready(Ok(false)))
    }
    /// `/campaign rejudge [id]`; `Some(Ok(None))` when there is no campaign.
    fn rejudge_by_command(
        &self,
        chat_id: &str,
        campaign_id: Option<&JsString>,
    ) -> Option<Result<Option<JsString>, AppError>> {
        let _ = (chat_id, campaign_id);
        None
    }
}

/// The slice of `RealTreeGuardian` the channels' status commands need.
pub trait GuardianStatusSource {
    fn snapshot(&self) -> Result<RealTreeGuardianSnapshot, AppError>;
}

/// The delivery-gate measurement of `/measure`.
pub type DeliveryMeasurer = Rc<dyn Fn(&str) -> Result<BuiltAsSpecifiedReport, AppError>>;
