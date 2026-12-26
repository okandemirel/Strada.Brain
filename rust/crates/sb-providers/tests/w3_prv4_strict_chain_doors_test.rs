//! `agents/providers/strict-chain-doors.test.ts`, and the manager case of
//! `selection/model-pins.test.ts`. The original mocks the registry and the preference store; here
//! both are the real ones: a provider names itself by its label, and what a chain was built from
//! is read off the "Provider ready" lines.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/w3_prv4_manager.rs"]
mod manager;

use std::rc::Rc;

use sb_config::config::model_selection_settings::ModelPin;

use common::chain::*;
use manager::*;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_providers::agents::providers::selection::model_pins::install_model_pins;

const OPENCODE: &str = "OpenCode (Zen/Go)";

/// `manager(strict)` of the original.
fn doors(setup: &Setup, strict: bool) -> Rc<ProviderManager> {
    let mut spec = spec(
        credentials(&["openai", "opencode", "opencode2"]),
        &[
            ("opencode", "oc-a"),
            ("opencode2", "oc-b"),
            ("openai", "gpt-5.4"),
        ],
        &["opencode", "opencode2"],
    );
    spec.default_provider = Scripted::answering("chain(opencode->opencode2)", "ok");
    spec.strict = strict;
    setup.manager(spec)
}

/// `claudeManager(chain, strict)`.
fn claude_manager(setup: &Setup, chain: &[&str], strict: bool) -> Rc<ProviderManager> {
    let mut spec = spec(credentials(&["claude", "anthropic", "openai"]), &[], chain);
    spec.default_provider = Scripted::answering(&format!("chain({})", chain.join("->")), "ok");
    spec.strict = strict;
    setup.manager(spec)
}

fn candidate_names(manager: &ProviderManager, chat: &str) -> Vec<String> {
    manager
        .list_execution_candidates(Some(chat))
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect()
}

#[test]
fn the_vision_door_picks_a_seeing_provider_inside_the_chain_never_the_excluded_account() {
    world(|| async {
        let setup = Setup::new();
        let vision = doors(&setup, true).get_vision_provider().unwrap();
        assert_eq!(vision.name, "opencode");
        assert_eq!(vision.provider.name(), OPENCODE);
    });
}

#[test]
fn the_by_name_primary_door_refuses_an_excluded_provider() {
    world(|| async {
        let setup = Setup::new();
        let m = doors(&setup, true);
        assert!(
            m.get_primary_provider_by_name("openai", Some("gpt-5.4"))
                .is_none()
        );
        let second = m.get_primary_provider_by_name("opencode2", None).unwrap();
        assert_eq!(second.name(), "OpenCode #2 (Zen)");
    });
}

#[test]
fn the_by_name_chain_door_refuses_an_excluded_provider_instead_of_answering_with_the_chain() {
    world(|| async {
        let setup = Setup::new();
        let m = doors(&setup, true);
        assert!(m.get_provider_by_name("openai", None).is_none());
        assert!(m.get_provider_by_name("openai", Some("gpt-5.4")).is_none());
        assert!(m.get_provider_by_name("opencode2", None).is_some());
    });
}

#[test]
fn a_stored_preference_for_an_excluded_provider_is_reported_as_what_actually_runs() {
    world(|| async {
        let setup = Setup::new();
        let store = setup.store();
        store
            .set("chat-1", "openai", Some("gpt-5.4"), BIAS)
            .unwrap();
        store.set("chat-2", "openai", Some("gpt-5.4"), PIN).unwrap();
        let m = doors(&setup, true);
        for chat in ["chat-1", "chat-2"] {
            let info = m.get_active_info(chat).unwrap();
            assert_eq!(info.provider_name, "opencode", "{chat}");
            assert_eq!(info.selection_mode, BIAS, "{chat}");
        }
        // The execution pool a hard pin outside the chain offers is the chain.
        assert_eq!(candidate_names(&m, "chat-2"), ["opencode", "opencode2"]);
    });
}

#[test]
fn the_model_catalog_does_not_list_the_chains_models_under_an_excluded_providers_name() {
    world(|| async {
        let setup = Setup::new();
        setup.http.answer(|_| Some((404, "no list".to_owned())));
        let chain = Scripted::answering("chain(opencode->opencode2)", "ok");
        *chain.models.borrow_mut() = Some(Ok(names(&["oc-a", "oc-b"])));
        let mut spec = spec(
            credentials(&["openai", "opencode", "opencode2"]),
            &[
                ("opencode", "oc-a"),
                ("opencode2", "oc-b"),
                ("openai", "gpt-5.4"),
            ],
            &["opencode", "opencode2"],
        );
        spec.default_provider = chain;
        spec.strict = true;
        let m = setup.manager(spec);

        let listed = m.list_available_with_models().await.unwrap();

        let openai = listed.iter().find(|p| p.entry.name == "openai").unwrap();
        assert_eq!(openai.models, ["gpt-5.4"]);
    });
}

#[test]
fn an_unpinned_deployment_still_reaches_every_credentialed_provider() {
    world(|| async {
        let setup = Setup::new();
        let m = doors(&setup, false);
        assert_eq!(m.get_vision_provider().unwrap().name, "openai");
        let primary = m.get_primary_provider_by_name("openai", None).unwrap();
        assert_eq!(primary.name(), "OpenAI");
        assert!(m.get_provider_by_name("openai", None).is_some());
    });
}

#[test]
fn either_claude_spelling_opens_every_door_to_the_claude_seat_and_none_to_openai() {
    world(|| async {
        for spelling in ["anthropic", "claude", "Anthropic Claude"] {
            let setup = Setup::new();
            let m = claude_manager(&setup, &[spelling], true);
            for name in ["claude", "anthropic"] {
                assert!(m.allows_provider(name), "{spelling} {name}");
                assert!(
                    m.get_primary_provider_by_name(name, None).is_some(),
                    "{name}"
                );
                assert!(m.get_provider_by_name(name, None).is_some(), "{name}");
            }
            assert_eq!(m.get_vision_provider().unwrap().name, "claude");
            let routable: Vec<String> = m.list_routable().into_iter().map(|p| p.name).collect();
            assert_eq!(routable, ["claude"], "{spelling}");
            assert!(!m.allows_provider("openai"));
            assert!(m.get_primary_provider_by_name("openai", None).is_none());
            assert!(m.get_provider_by_name("openai", None).is_none());
        }
    });
}

#[test]
fn a_preference_under_the_other_spelling_is_what_runs_reported_and_pooled_as_itself() {
    world(|| async {
        let setup = Setup::new();
        setup
            .store()
            .set("chat-1", "claude", Some("claude-x"), PIN)
            .unwrap();
        let m = claude_manager(&setup, &["anthropic"], true);
        let info = m.get_active_info("chat-1").unwrap();
        assert_eq!(info.provider_name, "claude");
        assert_eq!(info.model, "claude-x");
        assert_eq!(info.selection_mode, PIN);
        assert_eq!(candidate_names(&m, "chat-1"), ["claude"]);
    });
}

#[test]
fn a_row_stored_under_a_label_keeps_its_model_in_the_pool() {
    world(|| async {
        for mode in [BIAS, PIN] {
            let setup = Setup::new();
            setup
                .store()
                .set("chat-1", "Anthropic Claude", Some("claude-x"), mode)
                .unwrap();
            let row = setup.store().get("chat-1").unwrap().unwrap();
            assert_eq!(row.provider_name, "Anthropic Claude");
            let m = claude_manager(&setup, &["anthropic"], true);
            let pool: Vec<(String, String)> = m
                .list_execution_candidates(Some("chat-1"))
                .unwrap()
                .into_iter()
                .map(|c| (c.name, c.default_model))
                .collect();
            assert_eq!(pool, pairs(&[("claude", "claude-x")]), "{mode:?}");
        }
    });
}

#[test]
fn a_chain_built_for_the_other_spelling_holds_the_seat_once_and_keeps_the_requested_model() {
    world(|| async {
        let setup = Setup::new();
        claude_manager(&setup, &["anthropic"], true)
            .get_provider_by_name("claude", Some("claude-x"));
        let first = built();
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(first[0].1, "claude-x");
        // Unpinned too: the seat is not tried twice under two names.
        claude_manager(&setup, &["anthropic", "openai"], false)
            .get_provider_by_name("claude", None);
        let both: Vec<String> = built().split_off(1).into_iter().map(|(n, _)| n).collect();
        assert_eq!(both, ["claude", "OpenAI"]);
    });
}

#[test]
fn a_model_pin_is_what_the_manager_says_the_seat_runs() {
    world(|| async {
        let uninstall = install_model_pins(Rc::new(vec![ModelPin {
            seat: "opencode".to_owned(),
            model: "pinned-model".to_owned(),
        }]));
        let setup = Setup::new();
        let mut spec = spec(
            credentials(&["opencode", "kimi"]),
            &[("opencode", "configured-model")],
            &["opencode"],
        );
        spec.default_provider = Scripted::answering(OPENCODE, "ok");
        spec.base_urls = Some(pairs(&[("opencode", "http://127.0.0.1:1/v1")]));
        let m = setup.manager(spec);
        assert_eq!(m.get_active_info("chat").unwrap().model, "pinned-model");
        uninstall();
    });
}
