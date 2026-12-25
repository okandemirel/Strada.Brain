//! `src/learning/feedback/teaching-parser.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::learning::types::ScopeType;
use sb_learning::learning::feedback::teaching_parser::TeachingParser;

fn intent(text: &str) -> bool {
    TeachingParser::is_teaching_intent(text)
}

fn content(text: &str) -> String {
    TeachingParser::parse(text).content
}

#[test]
fn should_detect_en_teaching_patterns_with_colon() {
    assert!(intent("remember: always use strict mode"));
    assert!(intent("learn: prefer const over let"));
    assert!(intent("note: this project uses tabs"));
    assert!(intent("memorize: the API key format"));
}

#[test]
fn should_detect_en_teaching_patterns_with_that() {
    assert!(intent("remember that I prefer TypeScript"));
    assert!(intent("learn that we use ESM modules"));
    assert!(intent("note that the config is in root"));
    assert!(intent("memorize that tests go in __tests__"));
}

#[test]
fn should_detect_tr_teaching_patterns() {
    assert!(intent("hatirla: her zaman strict mode kullan"));
    assert!(intent("ogren: const kullanmayi tercih et"));
    assert!(intent("not et: bu projede tab kullaniyoruz"));
    assert!(intent("unutma: API key formati"));
}

#[test]
fn detects_tr_teaching_written_with_turkish_letters() {
    assert!(intent("hatırla: testleri her zaman EditMode ile çalıştır"));
    assert!(intent("Hatırla: x"));
    assert!(intent("HATIRLA: x"));
    assert!(intent("öğren: const kullanmayı tercih et"));
    assert!(intent("ÖĞREN: x"));
}

#[test]
fn keeps_the_turkish_letters_of_the_content_it_extracts() {
    assert_eq!(
        content("hatırla: testleri her zaman EditMode ile çalıştır"),
        "testleri her zaman EditMode ile çalıştır"
    );
    assert_eq!(
        content("öğren: şu dosyayı değiştirme"),
        "şu dosyayı değiştirme"
    );
}

#[test]
fn should_be_case_insensitive() {
    assert!(intent("REMEMBER: always use strict mode"));
    assert!(intent("Remember that I prefer dark mode"));
    assert!(intent("HATIRLA: her zaman"));
}

#[test]
fn should_return_false_for_non_teaching_text() {
    assert!(!intent("fix the bug in main.ts"));
    assert!(!intent("what is the status?"));
    assert!(!intent("run the tests"));
    assert!(!intent(""));
}

#[test]
fn should_extract_content_from_colon_style_teaching() {
    assert_eq!(
        content("remember: always use strict mode"),
        "always use strict mode"
    );
}

#[test]
fn should_extract_content_from_that_style_teaching() {
    assert_eq!(
        content("remember that I prefer TypeScript"),
        "I prefer TypeScript"
    );
}

#[test]
fn should_detect_user_scope_hint_from_i_prefer() {
    let result = TeachingParser::parse("remember that I prefer tabs");
    assert_eq!(result.scope, Some(ScopeType::User));
}

#[test]
fn should_detect_project_scope_hint_from_in_this_project() {
    let result = TeachingParser::parse("remember: in this project we use ESM");
    assert_eq!(result.scope, Some(ScopeType::Project));
}

#[test]
fn should_return_no_scope_when_no_hint_present() {
    let result = TeachingParser::parse("remember: always handle errors");
    assert_eq!(result.scope, None);
}

#[test]
fn should_extract_content_from_tr_teaching() {
    assert_eq!(
        content("hatirla: her zaman strict mode kullan"),
        "her zaman strict mode kullan"
    );
}

#[test]
fn should_trim_whitespace_from_extracted_content() {
    assert_eq!(content("remember:   lots of spaces   "), "lots of spaces");
}

#[test]
fn should_return_full_text_as_content_when_pattern_not_recognized() {
    assert_eq!(content("some random text"), "some random text");
}
