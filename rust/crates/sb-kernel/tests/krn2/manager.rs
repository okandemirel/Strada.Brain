//! The router over the real provider manager and health registry, whose clock is the runtime's.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::*;
use sb_contracts::agents::providers::provider_preferences::ProviderSelectionMode;
use sb_contracts::agents::providers::provider_types::ProviderCatalogHealth;
use sb_js::JsString;
use sb_js::json::Value;
use sb_kernel::agent_core::routing::provider_router::*;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::provider_manager::*;
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_sqlite::Db;

use super::json::*;
use super::routing::run_step;

/// The default seat; nobody calls it.
struct Unused;

#[async_trait::async_trait(?Send)]
impl IAIProvider for Unused {
    fn name(&self) -> String {
        "chain(default)".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        panic!("unused")
    }
}

struct Listed {
    models: Vec<(String, Vec<String>)>,
    start: f64,
}

impl Listed {
    fn of(&self, provider: &str) -> Option<&Vec<String>> {
        let found = self.models.iter().find(|(name, _)| name == provider);
        found.map(|(_, models)| models)
    }
}

impl ModelCatalogLookup for Listed {
    fn get_provider_models(&self, provider: &str) -> Vec<String> {
        self.of(provider).cloned().unwrap_or_default()
    }

    fn is_stale(&self, provider: &str) -> Option<bool> {
        Some(self.of(provider).is_none())
    }

    fn get_fetched_at(&self, provider: &str) -> Option<f64> {
        self.of(provider).map(|_| self.start - 5.0)
    }

    fn get_catalog_health(&self, provider: &str) -> Option<ProviderCatalogHealth> {
        self.of(provider).map(|_| ProviderCatalogHealth {
            refresh_interval_ms: 3_600_000.0,
            stale: false,
            snapshot_age_ms: Some(900_000.0),
        })
    }
}

fn plain(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn names(v: &Value, key: &str) -> Vec<String> {
    list(v, key).iter().map(plain).collect()
}

fn pairs(v: &Value, key: &str) -> Vec<(String, Value)> {
    let pair = |row: &Value| {
        let row = row.as_array().unwrap();
        (plain(&row[0]), row[1].clone())
    };
    list(v, key).iter().map(pair).collect()
}

pub fn manager(input: &Value) -> Value {
    sb_kernel::host::test_hooks::set_now(None);
    sb_rt::use_virtual_time();
    let start = num(input, "start");
    sb_rt::pass_virtual_time((start - sb_rt::date_now()) as u64);

    let place = sb_replay::TempDir::new().unwrap();
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let credential = |name| {
        let credential = ProviderCredential {
            api_key: Some("invented".to_owned()),
            ..ProviderCredential::default()
        };
        (name, credential)
    };
    let manager = ProviderManager::new(
        ProviderManagerOptions {
            default_provider: Rc::new(Unused),
            credentials: names(input, "keyed").into_iter().map(credential).collect(),
            model_overrides: Some(
                pairs(input, "overrides")
                    .into_iter()
                    .map(|(name, model)| (name, plain(&model)))
                    .collect(),
            ),
            preferences_db_path: Some(place.path().to_owned()),
            default_provider_order: names(input, "order"),
            ollama_base_url: None,
            base_url_overrides: None,
            provider_response_timeout_ms: None,
            chain_is_exhaustive: flag(input, "strict"),
        },
        ProviderManagerDeps {
            db: Db::spawn().unwrap(),
            providers: ProviderDeps {
                env: Default::default(),
                ..ProviderDeps::default()
            },
            health: health.clone(),
        },
    )
    .unwrap();
    manager.set_ollama_verified(flag(input, "ollama"));
    manager.set_model_catalog(Some(Rc::new(Listed {
        models: pairs(input, "listed")
            .into_iter()
            .map(|(name, models)| (name, models.as_array().unwrap().iter().map(plain).collect()))
            .collect(),
        start,
    })));

    let router = ProviderRouter::new(
        manager.clone(),
        RoutingPreset::parse(&text(input, "preset")).unwrap(),
        ProviderRouterOptions {
            provider_health: Some(Rc::new(health.clone())),
            ..ProviderRouterOptions::default()
        },
    );
    let step = |op: &Value| {
        sb_rt::pass_virtual_time(num(op, "after") as u64);
        let name = text(op, "name");
        match text(op, "op").as_str() {
            "prefer" => {
                let mode = flag(op, "pin").then_some(ProviderSelectionMode::StradaHardPin);
                let model = opt_text(op, "model");
                manager
                    .set_preference(&text(op, "chat"), &name, model.as_deref(), mode)
                    .unwrap();
            }
            "fails" => health.record_failure(&name, "503 down"),
            "quota" => health.record_quota_exhausted(&name, "429 used up"),
            _ => return run_step(&router, op),
        }
        Value::Null
    };
    let steps = list(input, "ops").iter().map(step).collect();
    manager.shutdown();
    Value::Array(steps)
}
