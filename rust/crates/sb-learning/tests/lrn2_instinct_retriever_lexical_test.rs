//! `agents/instinct-retriever-lexical.test.ts`: the real retriever, matcher and storage with no
//! embedder, on the seeds.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod lrn2_b;

use lrn2_b::Store;
use sb_contracts::learning::types::ScopeFilterMode;
use sb_js::JsString;
use sb_learning::agents::instinct_retriever::*;
use sb_learning::learning::matching::pattern_matcher::*;
use sb_learning::learning::seeds::strada_core_seeds::seed_strada_conventions;

fn setup() -> (Store, PatternMatcher, InstinctRetriever) {
    let store = Store::open();
    seed_strada_conventions(&store.storage).unwrap();
    let matcher = PatternMatcher::new(store.storage.clone(), PatternMatcherOptions::default());
    let retriever = InstinctRetriever::new(
        matcher.clone(),
        InstinctRetrieverOptions {
            scope_context: Some(ScopeContext {
                project_path: "/projects/apiary".to_owned(),
                scope_filter: ScopeFilterMode::ProjectAndUniversal,
                user_id: None,
                max_age_days: Some(90.0),
                recency_boost: 1.0,
                scope_boost: 1.1,
                current_boot_count: None,
                current_session_id: None,
            }),
            storage: Some(store.storage.clone()),
            ..Default::default()
        },
    );
    (store, matcher, retriever)
}

async fn triggers_for(retriever: &InstinctRetriever, prompt: &str) -> Vec<String> {
    retriever
        .get_matched_instincts(prompt.into(), None, None)
        .await
        .unwrap()
        .iter()
        .map(|i| i.trigger_pattern.to_string_lossy())
        .collect()
}

fn named(prompt: &'static str, trigger: &'static str) {
    sb_rt::run(async move {
        let (store, _, retriever) = setup();
        assert!(
            triggers_for(&retriever, prompt)
                .await
                .contains(&trigger.to_owned())
        );
        let found = retriever
            .get_insights_for_task(prompt.into(), None, None)
            .await
            .unwrap();
        assert!(!found.matched_instinct_ids.is_empty());
        assert!(
            found
                .insights
                .iter()
                .map(JsString::to_string_lossy)
                .any(|i| i.contains("Strada.Core"))
        );
        store.storage.close().unwrap();
    })
    .unwrap();
}

#[test]
fn use_object_pooling_for_the_bees_in_the_swarm_module_object_pooling() {
    named(
        "Use object pooling for the bees in the swarm module",
        "object_pooling",
    );
}

#[test]
fn register_the_new_pollen_ledger_service_in_the_dependency_injection_container_dependency_injection()
 {
    named(
        "Register the new PollenLedgerService in the dependency injection container",
        "dependency_injection",
    );
}

#[test]
fn implement_the_event_system_that_tells_the_almanac_panel_the_weather_changed_event_system() {
    named(
        "Implement the event system that tells the almanac panel the weather changed",
        "event_system",
    );
}

#[test]
fn a_request_that_shares_one_word_with_a_trigger_is_not_about_it() {
    sb_rt::run(async {
        let (store, _, retriever) = setup();
        let prompt = "Create a new object for the player and save the system settings";
        assert!(triggers_for(&retriever, prompt).await.is_empty());
        assert!(
            triggers_for(&retriever, "Fix the typo in the README")
                .await
                .is_empty()
        );
        store.storage.close().unwrap();
    })
    .unwrap();
}

#[test]
fn comparing_a_trigger_with_a_trigger_stays_symmetric_the_pipelines_duplicate_check() {
    sb_rt::run(async {
        let (store, matcher, _) = setup();
        let similar = matcher
            .find_similar_instincts(
                "Use object pooling for the bees in the swarm module".into(),
                SimilarOptions::default(),
            )
            .await
            .unwrap();
        assert!(similar.is_empty());
        store.storage.close().unwrap();
    })
    .unwrap();
}
