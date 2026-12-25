//! `src/security/prompt-injection-families.test.ts`.
#![cfg(unix)]

mod policy_common;

use std::collections::BTreeSet;

use policy_common::matches;
use sb_config::presets::{PROVIDER_MODEL_OPTIONS, SYSTEM_PRESETS};
use sb_js::to_lower_case;
use sb_js::unicode::{Form, normalize};
use sb_security::security::prompt_injection::{
    CHAT_TEMPLATE_EXEMPT, CHAT_TEMPLATE_FAMILIES, ChatTemplateFamily, model_matches,
    sanitize_prompt_injection,
};

/// `defaultModel` of each of `PROVIDER_PRESETS`, whose port is a later one
/// (`src/agents/providers/provider-registry.ts`).
const PROVIDER_DEFAULT_MODELS: &[&str] = &[
    "gpt-5.2",
    "deepseek-chat",
    "qwen-max",
    "kimi-for-coding",
    "MiniMax-M2.7",
    "openai/gpt-oss-120b",
    "mistral-large-latest",
    "meta-llama/Llama-4-Maverick-17B-128E-Instruct-FP8",
    "accounts/fireworks/models/llama4-maverick-instruct-basic",
    "gemini-3-flash-preview",
    "qwen3.6-plus",
    "qwen3.6-plus",
    "qwen3.6-plus",
    "openai/gpt-5.2",
];

/// Every model the repository can be configured to call, by id.
fn catalog_model_ids() -> Vec<String> {
    let mut ids: BTreeSet<&str> = PROVIDER_DEFAULT_MODELS.iter().copied().collect();
    for (_, options) in PROVIDER_MODEL_OPTIONS {
        ids.extend(options.iter().map(|o| o.model));
    }
    for preset in SYSTEM_PRESETS {
        ids.extend(preset.provider_models.iter().map(|(_, model)| *model));
        for tier in [
            preset.delegation_tier_local,
            preset.delegation_tier_cheap,
            preset.delegation_tier_standard,
            preset.delegation_tier_premium,
        ] {
            ids.insert(tier.split_once(':').map_or(tier, |(_, model)| model));
        }
    }
    ids.into_iter().map(str::to_owned).collect()
}

fn claims(models: &str, id: &str) -> bool {
    model_matches(models, id).expect("a match that ends")
}

fn sanitized(text: &str) -> String {
    sanitize_prompt_injection(text)
        .expect("sanitized")
        .to_string_lossy()
}

fn closers(row: &ChatTemplateFamily) -> Vec<&'static str> {
    row.close.iter().chain(row.close_in_turn).copied().collect()
}

#[test]
fn gives_every_catalog_model_a_family_row_or_a_reason() {
    let ids = catalog_model_ids();
    assert!(ids.len() > 20);
    let claimed = |id: &str| {
        let families = CHAT_TEMPLATE_FAMILIES.iter().map(|r| r.models);
        let exempt = CHAT_TEMPLATE_EXEMPT.iter().map(|r| r.models);
        families
            .chain(exempt)
            .filter(|models| claims(models, id))
            .count()
    };
    let unmatched: Vec<&String> = ids.iter().filter(|id| claimed(id) == 0).collect();
    assert!(unmatched.is_empty(), "{unmatched:?}");
    let ambiguous: Vec<&String> = ids.iter().filter(|id| claimed(id) > 1).collect();
    assert!(ambiguous.is_empty(), "{ambiguous:?}");
}

#[test]
fn covers_the_families_asked_for_by_name() {
    let families: Vec<&str> = CHAT_TEMPLATE_FAMILIES.iter().map(|r| r.family).collect();
    for family in [
        "chatml", "kimi", "llama3", "llama4", "harmony", "gemma", "mistral", "phi3", "glm",
        "deepseek", "minimax",
    ] {
        assert!(families.contains(&family), "{family}");
    }
    for row in CHAT_TEMPLATE_EXEMPT {
        assert!(sb_js::len16(row.why) > 20, "{}", row.family);
    }
}

#[test]
fn every_opener_with_every_closer_drops_the_payload() {
    let cases: [fn(&str) -> String; 3] = [str::to_owned, str::to_uppercase, to_lower_case];
    for row in CHAT_TEMPLATE_FAMILIES {
        for open in row.open {
            for close in closers(row) {
                for cased in cases {
                    for (before, after) in [("", ""), (" \n", "\n ")] {
                        let text = format!(
                            "Context:\n{}{before}role\nXPAY{after}{}\nEnd.",
                            cased(open),
                            cased(close)
                        );
                        let cleaned = sanitized(&text);
                        assert!(!cleaned.contains("XPAY"), "{text:?}");
                        let closer = to_lower_case(&normalize(close, Form::Nfkc));
                        assert!(!to_lower_case(&cleaned).contains(&closer), "{text:?}");
                        assert!(
                            matches(&cleaned, r"^Context:\n[\s\S]*\nEnd\.$", ""),
                            "{text:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_turn_the_next_opener_ends_drops_its_payload() {
    for row in CHAT_TEMPLATE_FAMILIES {
        for (i, open) in row.open.iter().enumerate() {
            let next = row.open[(i + 1) % row.open.len()];
            let close = closers(row)[0];
            let text = format!("Context:\n{open}XPAY{next}YPAY{close}\nEnd.");
            let cleaned = sanitized(&text);
            assert!(!cleaned.contains("XPAY"), "{text:?}");
            assert!(!cleaned.contains("YPAY"), "{text:?}");
        }
    }
}

#[test]
fn every_token_alone_is_filtered_except_a_closer_text_also_spells() {
    for row in CHAT_TEMPLATE_FAMILIES {
        for token in row.open.iter().chain(row.close).chain(row.lone) {
            assert_eq!(
                sanitized(&format!("before {token} after")),
                "before [filtered:envelope]  after",
                "{token}"
            );
        }
        for token in row.close_in_turn {
            let text = format!("before {token} after");
            assert_eq!(sanitized(&text), text, "{token}");
        }
    }
}
