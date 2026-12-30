//! `src/tasks/orchestrator-intent-parser.test.ts`.

use sb_js::JsString;
use sb_tasks::tasks::orchestrator_intent_parser::{
    IntentParseContext, RecoveryIntent, parse_recovery_intent,
};

fn parse(message: &str, pending: bool, stage: Option<&str>) -> RecoveryIntent {
    let message = JsString::from(message);
    parse_recovery_intent(IntentParseContext {
        message: &message,
        has_pending_checkpoint: pending,
        last_checkpoint_stage: stage,
    })
}

fn kind(intent: &RecoveryIntent) -> &'static str {
    intent.kind.as_str()
}

fn acts_at_threshold(message: &str) -> bool {
    let intent = parse(message, true, Some("budget_exceeded"));
    kind(&intent) != "none" && intent.confidence >= 0.8
}

fn confidence(message: &str) -> f64 {
    parse(message, true, Some("budget_exceeded")).confidence
}

fn goes_on(message: &str, stage: &str) -> bool {
    let intent = parse(message, true, Some(stage));
    if intent.confidence < 0.8 {
        return false;
    }
    match kind(&intent) {
        "retry" | "resume" => true,
        "update_budget" => intent.and_continue == Some(true) || intent.token_k.is_some(),
        _ => false,
    }
}

fn in_either_stage(message: &str) -> [bool; 2] {
    [
        goes_on(message, "provider_failed"),
        goes_on(message, "budget_exceeded"),
    ]
}

#[test]
fn detects_direct_turkish_retry_phrase() {
    let r = parse("Tekrar dene", true, None);
    assert_eq!(kind(&r), "retry");
    assert_eq!(r.confidence, 0.9);
}

#[test]
fn detects_direct_english_resume_phrase() {
    let r = parse("Please continue where you left off", true, None);
    assert_eq!(kind(&r), "resume");
    assert_eq!(r.confidence, 0.9);
}

#[test]
fn detects_turkish_budget_update_with_token_count() {
    let r = parse(
        "Bütçeyi 500k arttırdım, devam et",
        true,
        Some("budget_exceeded"),
    );
    assert_eq!(kind(&r), "update_budget");
    assert_eq!(r.token_k, Some(500.0));
    assert!(r.confidence >= 0.8);
}

#[test]
fn extracts_budget_from_budget_500k_keyword_number() {
    let r = parse("budget 500k", false, None);
    assert_eq!(kind(&r), "update_budget");
    assert_eq!(r.token_k, Some(500.0));
}

#[test]
fn returns_none_for_unrelated_chit_chat() {
    let r = parse("How's the weather today?", true, None);
    assert_eq!(kind(&r), "none");
    assert_eq!(r.confidence, 0.0);
}

#[test]
fn requires_pending_checkpoint_for_weak_turkish_devam() {
    let with = parse("şimdi devam konusu", true, None);
    let without = parse("şimdi devam konusu", false, None);
    assert_eq!(kind(&with), "resume");
    assert_eq!(with.confidence, 0.5);
    assert_eq!(kind(&without), "none");
}

#[test]
fn treats_contextual_budget_keyword_budget_exceeded_checkpoint_as_weak_budget_intent() {
    let r = parse("token limit yeterli", true, Some("budget_exceeded"));
    assert_eq!(kind(&r), "update_budget");
    assert_eq!(r.confidence, 0.5);
}

#[test]
fn budget_update_outranks_retry_when_both_appear() {
    let r = parse(
        "I raised the budget, try again",
        true,
        Some("budget_exceeded"),
    );
    assert_eq!(kind(&r), "update_budget");
}

#[test]
fn diacritic_stripped_match_butceyi_arttirdim() {
    let r = parse("butceyi arttirdim", true, None);
    assert_eq!(kind(&r), "update_budget");
    assert!(r.confidence >= 0.8);
}

#[test]
fn empty_string_returns_none() {
    assert_eq!(kind(&parse("   ", true, None)), "none");
}

#[test]
fn leaves_alone() {
    for message in [
        "Add a Continue button to the invoice page",
        "Add a Try Again button to the error screen",
        "The export dialog needs a resume option",
        "Do not continue",
        "devam etme",
        "don't retry it, start something else",
        "Rerun the import whenever the file changes",
        "Fiyat tablosuna 'devam et' düğmesi ekle",
        "Add a limit of 5k rows to the export",
        "Show the raised budget in the report header",
    ] {
        assert!(!acts_at_threshold(message), "{message}");
    }
}

#[test]
fn still_acts_on() {
    for message in [
        "continue",
        "Please continue.",
        "resume the task",
        "try again please",
        "tekrar dene",
        "Devam et lütfen!",
        "kaldığın yerden devam et",
        "DEVAM EDELİM",
        "I've raised the budget, keep going",
        "limiti yükselttim, devam et",
        "budget 500k",
    ] {
        assert!(acts_at_threshold(message), "{message}");
    }
}

#[test]
fn acts_on() {
    for message in [
        "can you continue?",
        "could you try again?",
        "would you resume the task, thanks",
        "just continue",
        "continue right now",
        "go ahead and continue",
        "hemen devam et",
        "tekrar deneyin",
        "devam edin lütfen",
    ] {
        assert!(confidence(message) >= 0.8, "{message}");
    }
}

#[test]
fn still_leaves_alone() {
    for message in [
        "you can't retry it",
        "can you add a continue button",
        "just don't continue",
    ] {
        assert!(confidence(message) < 0.8, "{message}");
    }
}

#[test]
fn after_saying_what_was_repaired() {
    for message in [
        "I added credits, try again",
        "I fixed the API key, try again",
        "I topped up the balance, continue",
        "I've renewed the subscription, retry it",
        "fixed the connection, try again",
        "we added more credits, keep going",
        "I sorted out the quota, resume",
        "I increased the limit, continue",
        "I raised the budget, try again",
        "anahtarı düzelttim tekrar dene",
        "krediyi yükledim devam et",
        "kotayı yeniledim tekrar dene",
        "interneti düzelttim, kaldığın yerden devam et",
        "API anahtarını değiştirdim devam et",
    ] {
        assert_eq!(in_either_stage(message), [true, true], "{message}");
    }
}

#[test]
fn after_a_budget_report_with_no_figure_in_either_spelling() {
    for message in [
        "bütçeyi artırdım devam et",
        "bütçeyi arttırdım devam et",
        "limiti artırdım tekrar dene",
        "limiti arttırdım, devam edelim",
        "butceyi artirdim, devam",
    ] {
        assert_eq!(in_either_stage(message), [true, true], "{message}");
    }
}

#[test]
fn naming_the_work_already_under_way() {
    for message in [
        "continue with the task",
        "continue working",
        "continue the work",
        "please continue working on it",
        "continue from where you stopped",
        "resume where you stopped",
        "continue with that",
        "carry on with the work",
        "continue the job",
        "resume from where it stopped",
        "continue the previous task",
        "göreve devam et",
        "işe devam et",
        "çalışmaya devam et",
        "durduğun yerden devam et",
    ] {
        assert_eq!(in_either_stage(message), [true, true], "{message}");
    }
}

#[test]
fn after_an_acknowledgement() {
    for message in [
        "sure, continue",
        "great, continue",
        "alright, keep going",
        "perfect, carry on",
        "yeah try again",
        "cool, resume",
        "nice, continue please",
        "go on, continue",
        "let's continue",
        "you can continue now",
        "peki devam et",
        "harika devam et",
        "süper, devam edelim",
        "güzel, tekrar dene",
        "olur devam et",
        "devam et bakalım",
    ] {
        assert_eq!(in_either_stage(message), [true, true], "{message}");
    }
}

#[test]
fn but_a_request_of_its_own_stays_one() {
    for message in [
        "I didn't fix the key, do not retry",
        "I changed the key colour, continue the footer",
        "I added a token counter, continue the sidebar",
        "I fixed the login bug, try the signup flow again",
        "continue working on the export feature",
        "continue with the settings page",
        "great, now add dark mode",
        "sure, but first add a logout button",
        "increase the limit and continue the report page",
        "göreve yeni bir buton ekle",
        "bütçe sayfasına devam et butonu ekle",
        "I added a credits screen, make it scroll",
    ] {
        assert_eq!(in_either_stage(message), [false, false], "{message}");
    }
}

#[test]
fn a_budget_report_that_does_not_ask_to_go_on_resumes_nothing() {
    assert_eq!(in_either_stage("bütçeyi artırdım"), [false, false]);
}

// The rows of `src/tasks/checkpoint-replay.test.ts` that judge only how a sentence is read. The
// handler acts at 0.8 with a checkpoint pending; its own half waits for the command handler.
fn read_with_the_pending_checkpoint(message: &str) -> RecoveryIntent {
    parse(message, true, Some("provider_failed"))
}

#[test]
fn a_new_request_is_not_read_as_recovery() {
    for message in [
        "Add a Continue button to the invoice page",
        "do not continue",
    ] {
        let intent = read_with_the_pending_checkpoint(message);
        assert!(
            kind(&intent) == "none" || intent.confidence < 0.8,
            "{message}"
        );
    }
}

#[test]
fn a_budget_report_with_no_figure_is_read_as_a_resume_without_a_budget() {
    let intent = read_with_the_pending_checkpoint("bütçeyi artırdım devam et");
    assert!(kind(&intent) != "none" && intent.confidence >= 0.8);
    assert!(kind(&intent) != "update_budget" || intent.token_k.is_none());
}
