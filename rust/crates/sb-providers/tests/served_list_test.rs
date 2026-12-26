//! `src/agents/providers/selection/served-list.test.ts`. A server on this machine stands where
//! the originals stub `fetch`.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::rc::Rc;

use common::wire::{Server, json_reply};

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_js::json;
use sb_providers::agents::providers::chatgpt_subscription_models::read_codex_cache_models;
use sb_providers::agents::providers::gemini;
use sb_providers::agents::providers::openai::OpenAiProvider;
use sb_providers::agents::providers::provider_model_catalog::{
    CatalogPersist, Load, LoadedModel, LoadedProvider, LoadedProviders, ProviderModelCatalog,
    ProviderModelCatalogOptions, RefreshOptions,
};
use sb_providers::agents::providers::provider_model_catalog_store::create_provider_model_catalog_store;
use sb_providers::agents::providers::selection::served_list::*;
use sb_replay::TempDir;
use sb_rt::run;

struct Seat(Result<Vec<&'static str>, &'static str>);

fn served(id: &str) -> ServedModel {
    ServedModel {
        id: id.to_owned(),
        r#type: None,
        created_at: None,
        context_window: None,
        max_output: None,
        status: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Seat {
    fn name(&self) -> String {
        "seat".to_owned()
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
        unreachable!("a list is all that is asked")
    }
    fn list_served_models(
        &self,
    ) -> Option<sb_contracts::LocalFuture<'_, Result<Vec<ServedModel>, AppError>>> {
        Some(Box::pin(async move {
            match &self.0 {
                Ok(ids) => Ok(ids.iter().map(|id| served(id)).collect()),
                Err(message) => Err(AppError::new(*message)),
            }
        }))
    }
}

fn load(
    seats: &[(&'static str, Result<Vec<&'static str>, &'static str>)],
    due: &'static [&'static str],
) -> Vec<(String, Vec<String>)> {
    let names: Vec<String> = seats.iter().map(|(name, _)| (*name).to_owned()).collect();
    let lists: Vec<_> = seats.to_vec();
    let provider_for: ProviderFor = Rc::new(move |seat| {
        let (_, list) = lists.iter().find(|(name, _)| *name == seat).unwrap();
        Ok(Some(Rc::new(Seat(list.clone())) as Rc<dyn IAIProvider>))
    });
    let loaded: LoadedProviders = run(async move {
        load_served_lists(&names, provider_for, |seat| due.contains(&seat)).await
    })
    .unwrap();
    loaded
        .into_iter()
        .map(|provider| {
            let ids = provider
                .models
                .into_iter()
                .map(|model| match model {
                    LoadedModel::Served(model) => model.id,
                    other => panic!("not from a list: {other:?}"),
                })
                .collect();
            (provider.name, ids)
        })
        .collect()
}

#[test]
fn leaves_out_a_seat_whose_list_fails_or_is_empty_and_answers_a_good_list_as_it_is() {
    let loaded = load(
        &[
            ("alpha", Err("503")),
            ("beta", Ok(vec!["b-2"])),
            ("gamma", Ok(vec![])),
        ],
        &["alpha", "beta", "gamma"],
    );
    assert_eq!(loaded, [("beta".to_owned(), vec!["b-2".to_owned()])]);
}

#[test]
fn loads_only_the_seats_that_are_due() {
    let seats = [("alpha", Ok(vec!["a"])), ("beta", Ok(vec!["b"]))];
    assert!(load(&seats, &[]).is_empty());
    assert_eq!(
        load(&seats, &["beta"]),
        [("beta".to_owned(), vec!["b".to_owned()])]
    );
}

#[test]
fn a_body_with_no_list_or_entries_with_no_id_is_a_failure() {
    for body in [r#"{"object":"error"}"#, r#"{"data":[{"name":"x"}]}"#] {
        assert!(
            parse_model_list(&json::parse(body).unwrap()).is_err(),
            "{body}"
        );
    }
}

#[test]
fn reads_a_bare_array_too() {
    let models = parse_model_list(&json::parse(r#"[{"id":"m"}]"#).unwrap()).unwrap();
    assert_eq!(models, [served("m")]);
}

#[test]
fn a_subscription_models_cache_that_is_missing_broken_or_names_no_model_throws() {
    for (label, content) in [
        ("missing", None),
        ("broken", Some("{ not json")),
        ("naming no model", Some(r#"{"models":[]}"#)),
    ] {
        let home = TempDir::new().unwrap();
        if let Some(content) = content {
            fs::write(home.join("models_cache.json"), content).unwrap();
        }
        let auth = home.join("auth.json");
        assert!(read_codex_cache_models(Some(&auth)).is_err(), "{label}");
    }
}

#[test]
fn a_good_subscription_cache_is_the_accounts_list() {
    let home = TempDir::new().unwrap();
    fs::write(
        home.join("models_cache.json"),
        r#"{"models":[{"slug":"codex-a"}]}"#,
    )
    .unwrap();
    let models = read_codex_cache_models(Some(&home.join("auth.json"))).unwrap();
    assert_eq!(models, [JsString::from("codex-a")]);
}

#[test]
fn reads_a_claude_row_and_treats_zeros_and_the_epoch_as_not_stated() {
    let row = |text: &str| claude_served_model(&json::parse(text).unwrap()).unwrap();
    let new = row(
        r#"{"id":"claude-new","created_at":"2026-01-01T00:00:00Z","max_tokens":64,"max_input_tokens":200,"lifecycle":"active"}"#,
    );
    let old = row(
        r#"{"id":"claude-old","created_at":"1970-01-01T00:00:00Z","max_tokens":0,"max_input_tokens":null,"lifecycle":"deprecated"}"#,
    );
    assert_eq!(
        new,
        ServedModel {
            created_at: Some(1_767_225_600_000.0),
            context_window: Some(200.0),
            max_output: Some(64.0),
            ..served("claude-new")
        }
    );
    assert_eq!(
        old,
        ServedModel {
            status: Some("deprecated".to_owned()),
            ..served("claude-old")
        }
    );
}

// ─── the served catalog over its store ───────────────────────────────────────

/// `createProviderModelCatalogStore(path)`, and `catalogOver(lists, () => now, path)`'s load.
fn catalog_at(path: String, now: f64, load: Load) -> Rc<ProviderModelCatalog> {
    ProviderModelCatalog::new(ProviderModelCatalogOptions {
        load,
        now: Rc::new(move || now),
        ttl_ms: 6.0 * 3_600_000.0,
        persist: Some(Rc::new(create_provider_model_catalog_store(Some(&path)))),
        set_interval: None,
    })
}

fn no_load() -> Load {
    Rc::new(|_| sb_rt::start(async { Ok(Vec::new()) }))
}

#[test]
fn discards_an_unmarked_snapshot_which_mixed_in_names_no_account_listed() {
    let dir = TempDir::new().unwrap();
    let path = dir.join("unioned").to_owned();
    common::wire::run(|| async move {
        let store = create_provider_model_catalog_store(Some(&path));
        let snapshot =
            json::parse(r#"{"providers":{"alpha":{"models":[{"id":"feed-only"}],"fetchedAt":1}}}"#)
                .unwrap();
        store.save(snapshot).await.unwrap();
        let catalog = catalog_at(path, 2.0, no_load());
        catalog.clone().init().await.unwrap();
        assert!(catalog.get_provider_models("alpha").is_empty());
    });
}

#[test]
fn keeps_what_a_list_said_about_a_model_across_a_restart() {
    let dir = TempDir::new().unwrap();
    let path = dir.join("served").to_owned();
    common::wire::run(|| async move {
        let entry = ServedModel {
            r#type: Some("image".to_owned()),
            created_at: Some(5_000.0),
            context_window: Some(10.0),
            max_output: Some(4.0),
            status: Some("deprecated".to_owned()),
            ..served("a")
        };
        let listed = entry.clone();
        let load: Load = Rc::new(move |_| {
            let listed = listed.clone();
            sb_rt::start(async move {
                Ok(vec![LoadedProvider {
                    name: "alpha".to_owned(),
                    models: vec![LoadedModel::Served(listed)],
                    label: None,
                    default_model: None,
                }])
            })
        });
        catalog_at(path.clone(), 1.0, load)
            .refresh(RefreshOptions {
                only_due: false,
                seat: None,
            })
            .await;
        let catalog = catalog_at(path, 2.0, no_load());
        catalog.clone().init().await.unwrap();
        assert_eq!(catalog.get_provider_models("alpha"), [entry]);
    });
}

// ─── the adapters ────────────────────────────────────────────────────────────

#[test]
fn answers_with_exactly_what_the_account_lists() {
    common::wire::run(|| async {
        let server = Server::new(vec![json_reply(
            200,
            r#"{"data":[{"id":"z","created":7,"context_length":100},{"id":"a","type":"speech"}]}"#,
        )]);
        let openai = OpenAiProvider::new(
            ["test-", "key"].concat().as_str(),
            "configured-model",
            &server.origin(),
            "OpenAI",
            server.deps(),
        )
        .unwrap();
        let models = openai.list_served_models().unwrap().await.unwrap();
        assert_eq!(
            models,
            [
                ServedModel {
                    created_at: Some(7_000.0),
                    context_window: Some(100.0),
                    ..served("z")
                },
                ServedModel {
                    r#type: Some("speech".to_owned()),
                    ..served("a")
                },
            ]
        );
    });
}

#[test]
fn gives_gemini_ids_without_the_models_prefix() {
    common::wire::run(|| async {
        let server = Server::new(vec![json_reply(
            200,
            r#"{"data":[{"id":"models/gemini-x"}]}"#,
        )]);
        let provider = gemini::new(
            "test-key",
            "gemini-3-flash-preview",
            &server.origin(),
            server.deps(),
        )
        .unwrap();
        let models = provider.list_served_models().unwrap().await.unwrap();
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["gemini-x"]);
    });
}
