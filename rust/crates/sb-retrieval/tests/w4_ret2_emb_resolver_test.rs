//! `src/rag/embeddings/embedding-resolver.test.ts`.

#![allow(clippy::unwrap_used)]

mod w4_ret2_emb;

use std::rc::Rc;

use sb_config::config::config::validate_config;
use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::providers::EmbeddingProvider;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::types::index::ValidationResult;
use sb_js::json::Value;
use sb_replay::object;
use sb_retrieval::rag::embeddings::embedding_resolver::{
    EmbeddingResolution, ResolvedEmbeddingProvider, collect_api_keys, resolve_embedding_provider,
};
use w4_ret2_emb::{Scripted, text};

/// A fake key, which looks like no provider's.
fn key(owner: &str) -> Option<String> {
    Some([owner, "-placeholder"].concat())
}

/// `makeConfig`: no key, no chain, and `auto` with no model, address or size.
fn make_config(overrides: impl FnOnce(&mut Config)) -> Config {
    let raw: Value = object([
        ("anthropicApiKey", text("placeholder")),
        ("unityProjectPath", text("/test/project")),
    ]);
    let ValidationResult::Valid { value: mut config } = validate_config(&raw).unwrap() else {
        panic!("the base configuration is not valid");
    };
    config.anthropic_api_key = None;
    config.openai_api_key = None;
    config.deepseek_api_key = None;
    config.qwen_api_key = None;
    config.kimi_api_key = None;
    config.minimax_api_key = None;
    config.groq_api_key = None;
    config.mistral_api_key = None;
    config.together_api_key = None;
    config.fireworks_api_key = None;
    config.gemini_api_key = None;
    config.opencode_api_key = None;
    config.opencode2_api_key = None;
    config.opencode3_api_key = None;
    config.openrouter_api_key = None;
    config.provider_chain = None;
    provider(&mut config, "auto");
    config.rag.model = None;
    config.rag.base_url = None;
    config.rag.dimensions = None;
    overrides(&mut config);
    config
}

fn provider(config: &mut Config, name: &str) {
    config.rag.provider = EmbeddingProvider::parse(name).unwrap();
}

/// Resolving makes no request.
fn resolve(config: &Config) -> Option<EmbeddingResolution> {
    resolve_embedding_provider(config, Scripted::once([]))
}

fn found(config: &Config) -> (String, Rc<dyn IEmbeddingProvider>, bool) {
    let found = resolve(config).unwrap();
    let is_openai = matches!(found.provider, ResolvedEmbeddingProvider::OpenAI(_));
    (found.source, found.provider.into_provider(), is_openai)
}

#[test]
fn auto_mode_selects_first_embedding_capable_provider_from_chain() {
    let config = make_config(|c| {
        c.provider_chain = Some("kimi,deepseek,openai".to_owned());
        c.kimi_api_key = key("kimi");
        c.deepseek_api_key = key("ds");
        c.openai_api_key = key("oai");
    });

    let (source, provider, is_openai) = found(&config);
    // DeepSeek no longer supports embeddings, so OpenAI should be selected.
    assert_eq!(source, "auto:openai");
    assert!(is_openai);
    assert!(provider.name().contains("OpenAI"));
}

#[test]
fn auto_mode_falls_back_to_ollama_when_chain_has_only_unsupported_providers_and_no_cloud_key() {
    let config = make_config(|c| {
        c.provider_chain = Some("kimi,groq,minimax".to_owned());
        c.kimi_api_key = key("kimi");
        c.groq_api_key = key("groq");
        c.minimax_api_key = key("mm");
    });

    let (source, _, is_openai) = found(&config);
    assert_eq!(source, "auto-fallback:ollama");
    assert!(!is_openai);
}

#[test]
fn auto_mode_falls_back_to_configured_embedding_provider_outside_the_response_chain() {
    let config = make_config(|c| {
        c.provider_chain = Some("kimi".to_owned());
        c.kimi_api_key = key("kimi");
        c.gemini_api_key = key("gem");
    });

    let (source, provider, _) = found(&config);
    assert_eq!(source, "auto-fallback:gemini");
    assert!(provider.name().contains("Gemini"));
    assert_eq!(provider.dimensions(), 3072.0);
}

#[test]
fn explicit_mode_openai_returns_openaiembeddingprovider() {
    let config = make_config(|c| {
        c.openai_api_key = key("oai");
        provider(c, "openai");
    });

    let (source, _, is_openai) = found(&config);
    assert_eq!(source, "explicit:openai");
    assert!(is_openai);
}

#[test]
fn explicit_mode_ollama_returns_ollamaembeddingprovider() {
    let config = make_config(|c| provider(c, "ollama"));

    let (source, _, is_openai) = found(&config);
    assert_eq!(source, "explicit:ollama");
    assert!(!is_openai);
}

#[test]
fn explicit_auto_mode_with_kimi_only_chain_falls_back_when_a_supported_provider_key_exists() {
    let config = make_config(|c| {
        c.kimi_api_key = key("kimi");
        c.gemini_api_key = key("gem");
        provider(c, "auto");
        c.provider_chain = Some("kimi".to_owned());
    });

    assert_eq!(found(&config).0, "auto-fallback:gemini");
}

#[test]
fn returns_null_when_api_key_is_missing_for_explicit_provider() {
    let config = make_config(|c| provider(c, "openai"));

    assert!(resolve(&config).is_none());
}

#[test]
fn embedding_model_override_is_applied() {
    let config = make_config(|c| {
        c.openai_api_key = key("oai");
        provider(c, "openai");
        c.rag.model = Some("text-embedding-3-large".to_owned());
    });

    assert!(found(&config).1.name().contains("text-embedding-3-large"));
}

#[test]
fn declares_the_configured_models_size_not_the_preset_models() {
    for dimensions in [None, Some(3072.0)] {
        let config = make_config(|c| {
            c.openai_api_key = key("oai");
            provider(c, "openai");
            c.rag.model = Some("text-embedding-3-large".to_owned());
            c.rag.dimensions = dimensions;
        });
        assert_eq!(
            found(&config).1.dimensions(),
            3072.0,
            "EMBEDDING_DIMENSIONS={dimensions:?}"
        );
    }
}

#[test]
fn keeps_the_presets_size_for_a_model_the_table_does_not_list_the_gemini_presets_model() {
    let config = make_config(|c| {
        c.gemini_api_key = key("gem");
        provider(c, "gemini");
        c.rag.model = Some("gemini-embedding-exp-03-07".to_owned());
    });
    assert_eq!(found(&config).1.dimensions(), 3072.0);
}

#[test]
fn gemini_uses_gemini_embedding_2_preview_with_3072_dimensions() {
    let config = make_config(|c| {
        c.gemini_api_key = key("gem");
        provider(c, "gemini");
    });

    let provider = found(&config).1;
    assert!(provider.name().contains("Gemini"));
    assert_eq!(provider.dimensions(), 3072.0);
}

#[test]
fn gemini_respects_embedding_dimensions_override_via_matryoshka() {
    let config = make_config(|c| {
        c.gemini_api_key = key("gem");
        provider(c, "gemini");
        c.rag.dimensions = Some(768.0);
    });

    assert_eq!(found(&config).1.dimensions(), 768.0);
}

#[test]
fn ignores_unsupported_dimension_override() {
    let config = make_config(|c| {
        c.gemini_api_key = key("gem");
        provider(c, "gemini");
        c.rag.dimensions = Some(999.0);
    });

    assert_eq!(found(&config).1.dimensions(), 3072.0);
}

#[test]
fn auto_mode_without_chain_falls_back_to_any_available_key() {
    let config = make_config(|c| c.mistral_api_key = key("mistral"));

    let (source, provider, _) = found(&config);
    assert_eq!(source, "auto:mistral");
    assert!(provider.name().contains("Mistral"));
}

#[test]
fn auto_mode_skips_claude_in_chain_no_embedding_support() {
    let config = make_config(|c| {
        c.provider_chain = Some("claude,openai".to_owned());
        c.anthropic_api_key = key("ant");
        c.openai_api_key = key("oai");
    });

    assert_eq!(found(&config).0, "auto:openai");
}

fn collected(config: &Config, name: &str) -> Option<String> {
    collect_api_keys(config)
        .into_iter()
        .find(|(of, _)| *of == name)
        .and_then(|(_, key)| key)
}

#[test]
fn includes_opencode_so_the_provider_is_not_dead_by_omission() {
    let config = make_config(|c| c.opencode_api_key = key("opencode"));
    assert_eq!(collected(&config, "opencode"), key("opencode"));
}

#[test]
fn maps_every_configured_provider_key() {
    let config = make_config(|c| {
        c.anthropic_api_key = Some("a".to_owned());
        c.openai_api_key = Some("o".to_owned());
        c.gemini_api_key = Some("g".to_owned());
        c.opencode_api_key = Some("oc".to_owned());
    });
    for (name, value) in [
        ("claude", "a"),
        ("anthropic", "a"),
        ("openai", "o"),
        ("gemini", "g"),
        ("opencode", "oc"),
    ] {
        assert_eq!(collected(&config, name).as_deref(), Some(value), "{name}");
    }
}
