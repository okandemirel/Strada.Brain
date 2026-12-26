//! "Slack confirmation blocks respect the 3000-character section limit" of
//! `channels/confirmation-payload.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_channels::channels::slack::blocks::create_confirmation_blocks;
use sb_js::JsString;
use sb_js::json::Value;

fn text_of(value: &Value) -> &JsString {
    value
        .get("text")
        .and_then(|text| text.get("text"))
        .and_then(Value::as_str)
        .unwrap()
}

/// `/&[a-z]*…/`: an escaped entity cut in two.
fn half_escaped(text: &str) -> bool {
    text.match_indices('&').any(|(at, _)| {
        text.get(at + 1..)
            .unwrap_or_default()
            .trim_start_matches(|c: char| c.is_ascii_lowercase())
            .starts_with('…')
    })
}

#[test]
fn fits_a_6600_character_question_and_an_entity_heavy_details_text() {
    let question = JsString::from("Plan step. ".repeat(600).as_str()); // 6600 chars
    let options: Vec<JsString> = (0..5)
        .map(|i| {
            let long = format!("{i}: {}", "Reuse the existing EnemySystem ".repeat(4));
            JsString::from(long.as_str()).slice(0, Some(100))
        })
        .collect();
    let details = JsString::from("&<>".repeat(2000).as_str());

    let blocks = create_confirmation_blocks(&question, Some(&details), "confirm_abc", &options);

    let kind = |block: &Value| block.get("type").and_then(Value::as_str).cloned();
    let sections: Vec<&Value> = blocks
        .iter()
        .filter(|b| kind(b) == Some("section".into()))
        .collect();
    assert_eq!(sections.len(), 2);
    for section in sections {
        let text = text_of(section);
        assert!(text.len() <= 3000);
        assert!(!half_escaped(&text.to_string_lossy()));
    }
    let buttons = blocks
        .last()
        .and_then(|actions| actions.get("elements"))
        .and_then(Value::as_array)
        .unwrap();
    assert_eq!(buttons.len(), 5);
    for button in buttons {
        assert!(text_of(button).len() <= 75);
        let id = button.get("action_id").and_then(Value::as_str).unwrap();
        assert!(id.len() <= 255);
    }
}
