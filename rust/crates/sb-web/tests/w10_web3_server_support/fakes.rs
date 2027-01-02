//! Stand-ins for what is registered with the server.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::daemon::daemon_types::{ITrigger, TriggerMetadata, TriggerState, TriggerType};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json;
use sb_web::dashboard::server_types::{
    DashboardOrchestratorSessions, DashboardProviderManager, DashboardTaskManager,
};

/// The text of a JSON value as the product reads it.
pub fn js(value: &serde_json::Value) -> json::Value {
    json::parse(&value.to_string()).unwrap()
}

pub fn js_list(value: &serde_json::Value) -> Vec<json::Value> {
    value.as_array().unwrap().iter().map(js).collect()
}

fn ready<T: 'static>(value: T) -> LocalFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

#[derive(Default)]
pub struct Sessions(pub Vec<(String, f64, f64)>);

impl DashboardOrchestratorSessions for Sessions {
    fn get_sessions(&self) -> Result<Vec<(String, f64, f64)>, AppError> {
        Ok(self.0.clone())
    }
}

pub fn task(id: &str, chat: &str, channel: &str, title: &str) -> Task {
    Task {
        estimated_cost_usd: None,
        id: id.to_owned(),
        chat_id: chat.to_owned(),
        channel_type: channel.to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: title.into(),
        status: TaskStatus::Executing,
        prompt: title.into(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: 1.0,
        updated_at: 2.0,
        cancel_reason: None,
        completed_at: None,
        parent_id: None,
        origin: None,
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
    }
}

#[derive(Default)]
pub struct Tasks {
    pub tasks: Vec<Task>,
    pub foreground: f64,
}

impl DashboardTaskManager for Tasks {
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        Ok(self.tasks.clone())
    }
    fn count_active_foreground_tasks(&self, _: Option<&[String]>) -> Result<f64, AppError> {
        Ok(self.foreground)
    }
}

/// Chat, provider, model and selection mode.
pub type Preference = (String, String, Option<String>, Option<String>);

/// A provider manager: a member left unset is a method the object does not have.
#[derive(Default)]
pub struct Providers {
    pub available: serde_json::Value,
    pub with_models: Option<serde_json::Value>,
    pub candidates: Option<serde_json::Value>,
    pub active: Option<serde_json::Value>,
    pub freshness: Option<fn(&str) -> serde_json::Value>,
    pub catalog: Option<serde_json::Value>,
    pub refreshed: Cell<u32>,
    pub active_asked: RefCell<Vec<String>>,
    pub preferences: RefCell<Vec<Preference>>,
}

impl DashboardProviderManager for Providers {
    fn list_available(&self) -> Result<Vec<json::Value>, AppError> {
        Ok(match &self.available {
            serde_json::Value::Null => Vec::new(),
            list => js_list(list),
        })
    }
    fn list_execution_candidates(
        &self,
        _: Option<&str>,
    ) -> Option<Result<Vec<json::Value>, AppError>> {
        self.candidates.as_ref().map(|list| Ok(js_list(list)))
    }
    fn list_available_with_models(
        &self,
    ) -> Option<LocalFuture<'static, Result<Vec<json::Value>, AppError>>> {
        self.with_models
            .as_ref()
            .map(|list| ready(Ok(js_list(list))))
    }
    fn refresh_catalog(&self) -> Option<LocalFuture<'static, Result<json::Value, AppError>>> {
        let catalog = js(self.catalog.as_ref()?);
        self.refreshed.set(self.refreshed.get() + 1);
        Some(ready(Ok(catalog)))
    }
    fn get_model_catalog_freshness(
        &self,
        name: &str,
    ) -> Option<Result<Option<json::Value>, AppError>> {
        self.freshness.map(|f| Ok(Some(js(&f(name)))))
    }
    fn get_active_info(&self, chat_id: &str) -> Result<Option<json::Value>, AppError> {
        self.active_asked.borrow_mut().push(chat_id.to_owned());
        Ok(self.active.as_ref().map(js))
    }
    fn set_preference(
        &self,
        chat_id: sb_js::json::Value,
        provider: sb_js::JsString,
        model: sb_js::json::Value,
        selection_mode: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.preferences.borrow_mut().push((
            chat_id.as_str().expect("a chat id").to_string_lossy(),
            provider.to_string_lossy(),
            model.as_str().map(sb_js::JsString::to_string_lossy),
            selection_mode,
        ));
        ready(Ok(()))
    }
}

pub struct Trigger {
    pub name: &'static str,
    pub r#type: TriggerType,
    pub next_run: Option<f64>,
}

impl ITrigger for Trigger {
    fn metadata(&self) -> TriggerMetadata {
        TriggerMetadata {
            name: self.name.to_owned(),
            description: format!("{} trigger", self.name).into(),
            r#type: self.r#type,
            cooldown_seconds: None,
        }
    }
    fn should_fire(&self, _: f64) -> Result<bool, AppError> {
        Ok(false)
    }
    fn on_fired(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(self.next_run)
    }
    fn get_state(&self) -> TriggerState {
        TriggerState::Active
    }
}

pub fn registry(
    triggers: Vec<Trigger>,
) -> Rc<sb_daemon::daemon::trigger_registry::TriggerRegistry> {
    let registry = sb_daemon::daemon::trigger_registry::TriggerRegistry::new();
    for trigger in triggers {
        registry.register(Rc::new(trigger)).unwrap();
    }
    Rc::new(registry)
}
