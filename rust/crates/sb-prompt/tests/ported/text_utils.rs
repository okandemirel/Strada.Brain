//! `orchestrator-text-utils.test.ts`

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_prompt::agents::orchestrator_text_utils as tu;

#[path = "tables.rs"]
mod tables;

fn s(text: &str) -> JsString {
    text.into()
}

fn updates(
    prompt: &str,
    personas: Option<&[JsString]>,
    now: f64,
) -> tu::NaturalLanguageDirectiveUpdates {
    tu::extract_natural_language_directive_updates(None, &s(prompt), personas, Some(now), None)
        .unwrap()
}

#[test]
fn honors_exact_response_literal_contracts() {
    let prompt = s("Please reply exactly: \"ship it\"");
    assert_eq!(
        tu::extract_exact_response_literal(&prompt).unwrap(),
        Some(s("ship it"))
    );
    assert_eq!(
        tu::apply_visible_response_contract(&prompt, &s("different text")).unwrap(),
        s("ship it")
    );
}

#[test]
fn strips_provider_reasoning_artifacts_from_visible_output() {
    let raw = s("<reasoning>\ninternal chain of thought\n</reasoning>\n\nVisible answer.");
    assert_eq!(
        tu::strip_visible_provider_artifacts(&raw),
        s("Visible answer.")
    );
    assert_eq!(
        tu::apply_visible_response_contract(&s("Explain briefly"), &raw).unwrap(),
        s("Visible answer.")
    );
}

#[test]
fn extracts_natural_language_profile_and_autonomy_updates() {
    let mut preferences = Object::new();
    preferences.insert("communicationStyle", "formal");
    let latest = tu::DirectiveProfile {
        display_name: None,
        preferences: Value::Object(preferences),
    };
    let personas = ["default", "formal", "casual", "minimal"].map(s);
    let got = tu::extract_natural_language_directive_updates(
        Some(&latest),
        &s(
            "My name is Okan. From now on reply in JSON. Call yourself Atlas. Use the formal persona. Your personality should be calm and precise. I give you full autonomy.",
        ),
        Some(&personas),
        Some(1_700_000_000_000.0),
        None,
    )
    .unwrap();

    assert_eq!(got.display_name, Some(s("Okan")));
    assert_eq!(got.active_persona.as_deref(), Some("formal"));
    let preferences = got.preferences.unwrap();
    for (key, value) in [
        ("communicationStyle", "formal"),
        ("assistantName", "Atlas"),
        ("assistantPersonality", "calm"),
        ("responseFormat", "json"),
    ] {
        assert_eq!(preferences.get(key), Some(&Value::from(value)), "{key}");
    }
    let mode = got.autonomous_mode.unwrap();
    assert!(mode.enabled);
    assert_eq!(mode.expires_at, Some(1_700_086_400_000.0));
}

mod natural_language_autonomy_directive {
    use super::*;

    #[test]
    fn covers_at_least_15_phrasings_per_language_and_direction() {
        for table in [
            tables::MUST_NOT_ENABLE_EN,
            tables::MUST_NOT_ENABLE_TR,
            tables::SHOULD_ENABLE_EN,
            tables::SHOULD_ENABLE_TR,
        ] {
            assert!(table.len() >= 15);
        }
    }

    #[test]
    fn leaves_autonomy_off_for_the_non_directive() {
        for prompt in tables::MUST_NOT_ENABLE_EN
            .iter()
            .chain(tables::MUST_NOT_ENABLE_TR)
        {
            let mode = updates(prompt, None, 0.0).autonomous_mode;
            assert!(!mode.is_some_and(|m| m.enabled), "{prompt}");
        }
    }

    #[test]
    fn enables_autonomy_for_the_directive() {
        for prompt in tables::SHOULD_ENABLE_EN
            .iter()
            .chain(tables::SHOULD_ENABLE_TR)
        {
            let mode = updates(prompt, None, 0.0).autonomous_mode;
            let mode = mode.unwrap_or_else(|| panic!("{prompt}"));
            assert!(mode.enabled, "{prompt}");
            assert_eq!(mode.expires_at, Some(86_400_000.0), "{prompt}");
        }
    }
}

mod natural_language_persona_switch {
    use super::*;

    fn persona_for(prompt: &str) -> Option<String> {
        let personas = ["default", "formal", "casual", "minimal"].map(s);
        updates(prompt, Some(&personas), 0.0).active_persona
    }

    #[test]
    fn switches_nothing_for() {
        for prompt in tables::SWITCHES_NOTHING {
            assert_eq!(persona_for(prompt), None, "{prompt}");
        }
    }

    #[test]
    fn switches_to() {
        for (prompt, persona) in tables::SWITCHES {
            assert_eq!(persona_for(prompt).as_deref(), Some(*persona), "{prompt}");
        }
    }
}

mod detect_language_from_text {
    use super::*;

    #[test]
    fn keeps_the_profile_language_for_the_english_prompt() {
        for prompt in tables::KEEPS_LANGUAGE {
            assert_eq!(
                tu::detect_language_from_text(&s(prompt)).unwrap(),
                None,
                "{prompt}"
            );
            assert_eq!(updates(prompt, None, 0.0).language, None, "{prompt}");
        }
    }

    #[test]
    fn detects_as() {
        for (prompt, language) in tables::DETECTS {
            assert_eq!(
                tu::detect_language_from_text(&s(prompt)).unwrap(),
                Some(*language),
                "{prompt}"
            );
        }
    }
}

#[test]
fn builds_prompt_profile_parts_and_resolves_scope_keys() {
    let mut preferences = Object::new();
    preferences.insert("assistantName", "Atlas");
    preferences.insert("assistantPersona", "technical mentor");
    preferences.insert("assistantPersonality", "calm and challenging");
    preferences.insert("ultrathinkMode", true);
    let parts = tu::build_profile_parts(&tu::ProfileView {
        display_name: Some(s("Okan")),
        language: "tr".to_owned(),
        active_persona: "formal".to_owned(),
        preferences: Value::Object(preferences),
        context_summary: None,
    })
    .unwrap();
    let expected = [
        "Name: Okan",
        "Language: tr",
        "Active Persona Profile: formal",
        "Assistant Identity: When referring to yourself, use the name \"Atlas\".",
        "Assistant Persona Preference: technical mentor",
        "Assistant Personality Preference: calm and challenging",
        "Reasoning Mode: Use extra-careful, multi-step internal reasoning before answering.",
    ]
    .map(s);
    assert_eq!(parts, expected);

    assert_eq!(
        tu::resolve_conversation_scope("chat-1", Some(" convo-2 ")),
        "convo-2"
    );
    let key = |user| tu::resolve_identity_key("chat-1", user, Some(" convo-2 "), None, None);
    assert_eq!(key(None).unwrap(), "convo-2");
    assert_eq!(key(Some(" user-3 ")).unwrap(), "user-3");
}

#[test]
fn detects_assistant_persona_personality_and_explicit_persona_switches() {
    assert_eq!(
        tu::detect_assistant_persona_preference(&s(
            "Bundan sonra persona'n teknik mentor gibi olsun."
        ))
        .unwrap(),
        Some(s("teknik mentor"))
    );
    assert_eq!(
        tu::detect_assistant_personality_preference(&s(
            "Your personality should be calm, warm, and a little playful."
        ))
        .unwrap(),
        Some(s("calm, warm"))
    );
    assert_eq!(
        tu::detect_active_persona_preference(
            &s("Lütfen formal persona kullan."),
            &["default", "formal", "casual"].map(s)
        )
        .unwrap(),
        Some(s("formal"))
    );
}
