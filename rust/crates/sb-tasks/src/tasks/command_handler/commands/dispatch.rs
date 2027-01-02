//! The handler, its wiring, the one access check and the dispatch.

use std::cell::RefCell;
use std::rc::Rc;

use super::super::format::{cat, units};
use sb_contracts::AppError;
use sb_contracts::tasks::command_handler::{ChatCaller, ChatCommandGate};
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::CommandGate;
use sb_js::JsString;
use sb_security::security::dm_policy::DMPolicy;
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use super::super::access::{ChatInstanceAuthority, type_error};
use super::super::ports::{
    CampaignStatusSource, ChatChannel, CommandBudget, CommandPersonas, CommandProfiles,
    CommandProviders, CommandTasks, DeliveryMeasurer, GuardianStatusSource, ProviderRouterRef,
    RecentArtifacts, ResumeOrchestrator, VaultLookup,
};
use crate::js::awaited;
use crate::tasks::heartbeat_loop_ref::HeartbeatLoopRef;
use sb_goals::tasks::checkpoint_replay::CheckpointStore;

#[derive(Default)]
pub struct CommandHandlerOptions {
    pub autonomous_default_enabled: Option<bool>,
    pub autonomous_default_hours: Option<f64>,
    /// Who may control the instance and its unowned tasks from chat.
    pub instance_authority: Option<Rc<dyn ChatInstanceAuthority>>,
}

/// The constructor's arguments, and the source's `chatWorkStore()`.
pub struct CommandHandlerDeps {
    pub task_manager: Rc<dyn CommandTasks>,
    pub channel: Rc<dyn ChatChannel>,
    pub provider_manager: Option<Rc<dyn CommandProviders>>,
    pub dm_policy: Option<Rc<DMPolicy>>,
    pub user_profile_store: Option<Rc<dyn CommandProfiles>>,
    pub soul_loader: Option<Rc<dyn CommandPersonas>>,
    pub runtime_artifact_manager: Option<Rc<dyn RecentArtifacts>>,
    pub project_scope_fingerprint: Option<JsString>,
    pub heartbeat_loop: Option<Rc<dyn HeartbeatLoopRef>>,
    pub chat_work: ChatWork,
    pub options: CommandHandlerOptions,
}

/// What is wired after construction.
#[derive(Default)]
pub(in super::super) struct Wired {
    pub(in super::super) heartbeat_loop: Option<Rc<dyn HeartbeatLoopRef>>,
    pub(in super::super) provider_router: Option<Rc<dyn ProviderRouterRef>>,
    pub(in super::super) budget: Option<Rc<dyn CommandBudget>>,
    pub(in super::super) checkpoint_store: Option<Rc<dyn CheckpointStore>>,
    pub(in super::super) orchestrator: Option<Rc<dyn ResumeOrchestrator>>,
    pub(in super::super) vault_registry: Option<Rc<dyn VaultLookup>>,
    pub(in super::super) project_path: Option<String>,
    pub(in super::super) campaign: Option<Rc<dyn CampaignStatusSource>>,
    pub(in super::super) guardian: Option<Rc<dyn GuardianStatusSource>>,
    /// How often `set_campaign_manager` and `set_real_tree_guardian` were called.
    #[cfg(any(test, feature = "test-hooks"))]
    pub(in super::super) wirings: (u32, u32),
    pub(in super::super) measurer: Option<DeliveryMeasurer>,
}

pub struct CommandHandler {
    pub(in super::super) task_manager: Rc<dyn CommandTasks>,
    pub(in super::super) channel: Rc<dyn ChatChannel>,
    pub(in super::super) provider_manager: Option<Rc<dyn CommandProviders>>,
    pub(in super::super) dm_policy: Option<Rc<DMPolicy>>,
    pub(in super::super) user_profile_store: Option<Rc<dyn CommandProfiles>>,
    pub(in super::super) soul_loader: Option<Rc<dyn CommandPersonas>>,
    pub(in super::super) runtime_artifacts: Option<Rc<dyn RecentArtifacts>>,
    pub(in super::super) project_scope_fingerprint: Option<JsString>,
    pub(in super::super) chat_work: ChatWork,
    pub(in super::super) autonomous_default_enabled: bool,
    pub(in super::super) autonomous_default_hours: f64,
    pub(in super::super) instance_authority: Option<Rc<dyn ChatInstanceAuthority>>,
    wired: RefCell<Wired>,
}

pub(in super::super) fn lossy(words: &[JsString]) -> Vec<String> {
    words.iter().map(JsString::to_string_lossy).collect()
}

/// `args[at]` where the source tests it for truth: absent and `""` are one.
pub(super) fn said(words: &[JsString], at: usize) -> Option<&JsString> {
    words.get(at).filter(|w| !w.is_empty())
}

/// `words.slice(from).join(" ")`.
pub(in super::super) fn joined(words: &[JsString], from: usize) -> JsString {
    let rest = words.get(from..).unwrap_or_default();
    let space = [u16::from(b' ')];
    JsString::from_units(
        rest.iter()
            .map(JsString::units)
            .collect::<Vec<_>>()
            .join(&space[..]),
    )
}

/// `args[at]?.toLowerCase()`.
pub(super) fn lower(args: &[String], at: usize) -> Option<String> {
    args.get(at).map(|a| sb_js::to_lower_case(a))
}

impl CommandHandler {
    pub fn new(deps: CommandHandlerDeps) -> Rc<Self> {
        let options = deps.options;
        Rc::new(CommandHandler {
            task_manager: deps.task_manager,
            channel: deps.channel,
            provider_manager: deps.provider_manager,
            dm_policy: deps.dm_policy,
            user_profile_store: deps.user_profile_store,
            soul_loader: deps.soul_loader,
            runtime_artifacts: deps.runtime_artifact_manager,
            project_scope_fingerprint: deps.project_scope_fingerprint,
            chat_work: deps.chat_work,
            autonomous_default_enabled: options.autonomous_default_enabled.unwrap_or(false),
            autonomous_default_hours: options.autonomous_default_hours.unwrap_or(24.0),
            instance_authority: options.instance_authority,
            wired: RefCell::new(Wired {
                heartbeat_loop: deps.heartbeat_loop,
                ..Wired::default()
            }),
        })
    }

    pub(in super::super) fn wired<T>(&self, read: impl FnOnce(&Wired) -> T) -> T {
        read(&self.wired.borrow())
    }

    /// The router `/routing` works on.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn provider_router_for_tests(&self) -> Option<Rc<dyn ProviderRouterRef>> {
        self.wired.borrow().provider_router.clone()
    }

    /// The campaign layer `/campaign` works on.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn campaign_source_for_tests(&self) -> Option<Rc<dyn CampaignStatusSource>> {
        self.wired.borrow().campaign.clone()
    }

    /// How often the campaign layer and the guardian were wired in.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn wirings_for_tests(&self) -> (u32, u32) {
        self.wired.borrow().wirings
    }

    /// The heartbeat loop `/daemon` and `/autonomous` work on.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn heartbeat_loop_for_tests(&self) -> Option<Rc<dyn HeartbeatLoopRef>> {
        self.wired.borrow().heartbeat_loop.clone()
    }

    pub fn set_heartbeat_loop(&self, heartbeat_loop: Rc<dyn HeartbeatLoopRef>) {
        self.wired.borrow_mut().heartbeat_loop = Some(heartbeat_loop);
    }

    pub fn set_provider_router(&self, router: Rc<dyn ProviderRouterRef>) {
        self.wired.borrow_mut().provider_router = Some(router);
    }

    pub fn set_unified_budget_manager(&self, manager: Rc<dyn CommandBudget>) {
        self.wired.borrow_mut().budget = Some(manager);
    }

    pub fn set_task_checkpoint_store(&self, store: Rc<dyn CheckpointStore>) {
        self.wired.borrow_mut().checkpoint_store = Some(store);
    }

    /// Lets `/retry` and `/continue` re-enter the loop instead of showing the checkpoint.
    pub fn set_orchestrator(&self, orchestrator: Rc<dyn ResumeOrchestrator>) {
        self.wired.borrow_mut().orchestrator = Some(orchestrator);
    }

    pub fn set_vault_registry(&self, registry: Rc<dyn VaultLookup>) {
        self.wired.borrow_mut().vault_registry = Some(registry);
    }

    /// The working directory of `/run`, and the project `/measure` measures.
    pub fn set_project_path(&self, project_path: &str) {
        self.wired.borrow_mut().project_path = Some(project_path.to_owned());
    }

    /// Wires the campaign layer so `/campaign` can read and revive it.
    pub fn set_campaign_manager(self: &Rc<Self>, source: Option<Rc<dyn CampaignStatusSource>>) {
        #[cfg(any(test, feature = "test-hooks"))]
        {
            self.wired.borrow_mut().wirings.0 += 1;
        }
        self.wired.borrow_mut().campaign = source.clone();
        if let Some(source) = source {
            source.set_command_gate(self.command_gate_of());
        }
    }

    /// The `commandGate` property: the rule `handle` applies before dispatch, for a layer that
    /// turns a sentence into the same power.
    pub fn command_gate_of(self: &Rc<Self>) -> ChatCommandGate {
        let handler = self.clone();
        Rc::new(move |caller, command, args| {
            let handler = handler.clone();
            let args: Vec<JsString> = args.iter().map(|a| a.as_str().into()).collect();
            Box::pin(async move { handler.refused_for_caller(&caller, command, &args).await })
        })
    }

    pub fn set_real_tree_guardian(&self, source: Option<Rc<dyn GuardianStatusSource>>) {
        #[cfg(any(test, feature = "test-hooks"))]
        {
            self.wired.borrow_mut().wirings.1 += 1;
        }
        self.wired.borrow_mut().guardian = source;
    }

    /// The measurement `/measure` runs (the built-as-specified assessment by default).
    pub fn set_delivery_measurer(&self, measurer: Option<DeliveryMeasurer>) {
        self.wired.borrow_mut().measurer = measurer;
    }

    pub(in super::super) async fn say(&self, chat_id: &str, text: &str) -> Result<(), AppError> {
        self.say_js(chat_id, &text.into()).await
    }

    pub(in super::super) async fn say_js(
        &self,
        chat_id: &str,
        text: &JsString,
    ) -> Result<(), AppError> {
        awaited(self.channel.send_text(chat_id, text)).await
    }

    /// `before`, a word of the command as it was typed, `after`.
    pub(in super::super) async fn say_about(
        &self,
        chat_id: &str,
        before: &str,
        word: &JsString,
        after: &str,
    ) -> Result<(), AppError> {
        let text = cat(&[&units(before), word.units(), &units(after)]);
        self.say_js(chat_id, &text).await
    }

    pub(in super::super) async fn markdown(
        &self,
        chat_id: &str,
        text: &str,
    ) -> Result<(), AppError> {
        self.markdown_js(chat_id, &text.into()).await
    }

    pub(in super::super) async fn markdown_js(
        &self,
        chat_id: &str,
        text: &JsString,
    ) -> Result<(), AppError> {
        awaited(self.channel.send_markdown(chat_id, text, None)).await
    }

    /// `callerOf`: an empty channel type is left out, an empty user id is kept.
    pub(in super::super) fn caller_of(
        chat_id: &str,
        user_id: Option<&str>,
        channel_type: Option<&str>,
    ) -> ChatCaller {
        ChatCaller {
            chat_id: chat_id.to_owned(),
            user_id: user_id.map(str::to_owned),
            channel_type: channel_type.filter(|c| !c.is_empty()).map(str::to_owned),
        }
    }

    async fn dispatch(
        &self,
        caller: &ChatCaller,
        command: TaskCommand,
        words: &[JsString],
    ) -> Result<(), AppError> {
        let chat_id = caller.chat_id.as_str();
        let user_id = caller.user_id.as_deref();
        // What is only compared or looked up by name reads the words as text.
        let args = &lossy(words);
        match command {
            TaskCommand::Status => awaited(self.handle_status(caller, said(words, 0))).await,
            TaskCommand::Cancel => awaited(self.handle_cancel(caller, said(words, 0))).await,
            TaskCommand::Tasks => awaited(self.handle_tasks(chat_id)).await,
            TaskCommand::Detail => awaited(self.handle_detail(caller, said(words, 0))).await,
            TaskCommand::Help => awaited(self.handle_help(chat_id)).await,
            TaskCommand::Pause => awaited(self.handle_pause(caller, said(words, 0))).await,
            TaskCommand::Resume => awaited(self.handle_resume(caller, said(words, 0))).await,
            TaskCommand::Model => awaited(self.handle_model(chat_id, words, user_id)).await,
            TaskCommand::Goal => awaited(self.handle_goal(caller, words)).await,
            TaskCommand::Autonomous => {
                awaited(self.handle_autonomous(chat_id, args, user_id)).await
            }
            TaskCommand::Persona => awaited(self.handle_persona(chat_id, words, user_id)).await,
            TaskCommand::Daemon => awaited(self.handle_daemon(caller, args)).await,
            TaskCommand::Agent => awaited(self.handle_agent(chat_id, args)).await,
            TaskCommand::Routing => awaited(self.handle_routing(chat_id, args, user_id)).await,
            TaskCommand::Token => awaited(self.handle_token(chat_id, words)).await,
            TaskCommand::Retry => awaited(self.handle_retry(chat_id, user_id)).await,
            TaskCommand::Continue => awaited(self.handle_continue(chat_id, user_id)).await,
            TaskCommand::Vault => awaited(self.handle_vault(chat_id, words)).await,
            TaskCommand::Campaign => awaited(self.handle_campaign(caller, words)).await,
            TaskCommand::Measure => awaited(self.handle_measure(chat_id)).await,
            TaskCommand::Guardian => awaited(self.handle_guardian(chat_id)).await,
            TaskCommand::Run => awaited(self.handle_run(chat_id, words, user_id)).await,
        }
    }

    async fn handle_command(
        &self,
        chat_id: &str,
        command: TaskCommand,
        args: &[JsString],
        user_id: Option<&str>,
        channel_type: Option<&str>,
    ) -> Result<(), AppError> {
        let caller = Self::caller_of(chat_id, user_id, channel_type);
        if awaited(self.refused_for_caller(&caller, command, args)).await? {
            return Ok(());
        }
        self.dispatch(&caller, command, args).await
    }
}

#[async_trait::async_trait(?Send)]
impl CommandGate for CommandHandler {
    async fn command_gate(
        &self,
        caller: ChatCaller,
        command: TaskCommand,
        args: Vec<JsString>,
    ) -> Result<bool, AppError> {
        self.refused_for_caller(&caller, command, &args).await
    }

    async fn handle(
        &self,
        chat_id: String,
        command: TaskCommand,
        args: Vec<JsString>,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<(), AppError> {
        self.handle_command(
            &chat_id,
            command,
            &args,
            user_id.as_deref(),
            channel_type.as_deref(),
        )
        .await
    }

    async fn try_handle_implicit_recovery(
        &self,
        chat_id: String,
        text: JsString,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> Result<bool, AppError> {
        self.implicit_recovery(chat_id, text, user_id, channel_type)
            .await
    }

    /// The privilege table answers for a name of `Object.prototype` with something that has no
    /// rule, and reading the rule's kind throws.
    async fn handle_object_member(
        &self,
        _chat_id: String,
        _member: &'static str,
        _args: Vec<JsString>,
        _user_id: Option<String>,
        _channel_type: Option<String>,
    ) -> Result<(), AppError> {
        Err(type_error(
            "Cannot read properties of undefined (reading 'kind')",
        ))
    }
}
