//! `src/agents/autonomy/terminal-outcome.test.ts`. `isTerminalFailureReport` belongs to
//! `verifier-pipeline.ts`, a later wave: the branch of it that reads this module stands in.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json::Object;
use sb_values::agents::autonomy::terminal_key::TerminalKey as K;
use sb_values::agents::autonomy::terminal_outcome::{
    FAILED_TERMINAL_KEYS, RunStatus as S, is_failed_terminal_key, system_stamps_in,
    terminal_key_of, terminal_message_key_of,
};
use sb_values::agents::resilience_messages::{
    MessageKey as M, get_resilience_message, renderings_of,
};

#[test]
fn counts_a_provider_outage_as_one() {
    assert!(is_failed_terminal_key(Some("provider_abort")));
}

#[test]
fn counts_a_stuck_run_and_an_exhausted_budget_as_failures() {
    assert!(is_failed_terminal_key(Some("task_stuck")));
    assert!(is_failed_terminal_key(Some("token_budget_exceeded")));
}

#[test]
fn leaves_a_clean_terminal_alone() {
    assert!(!is_failed_terminal_key(None));
}

#[test]
fn does_not_treat_a_question_to_the_user_as_a_failure() {
    assert!(!is_failed_terminal_key(Some("provider_ask_user")));
    assert!(!FAILED_TERMINAL_KEYS.contains(&"provider_ask_user"));
}

type Row = (Option<&'static str>, Option<S>, Option<bool>, K);

#[test]
fn terminal_key_of_is_the_key_that_says_how_the_run_ended() {
    let rows: [Row; 38] = [
        (
            Some("verdict-stop:loop-detected"),
            Some(S::Completed),
            None,
            K::TaskStuck,
        ),
        (
            Some("verdict-stop:loop-detected"),
            Some(S::Failed),
            None,
            K::TaskStuck,
        ),
        (
            Some("hard-timeout:x"),
            Some(S::Completed),
            None,
            K::CutShort,
        ),
        (
            Some("hard-timeout:task"),
            Some(S::Failed),
            None,
            K::CutShort,
        ),
        (Some("task-inactivity"), Some(S::Failed), None, K::CutShort),
        (
            Some("budget-exhausted:cost"),
            Some(S::Blocked),
            None,
            K::CutShort,
        ),
        (
            Some("budget-exhausted:tokens"),
            Some(S::Blocked),
            None,
            K::TokenBudgetExceeded,
        ),
        (Some("end_turn"), Some(S::Completed), None, K::Done),
        (Some("done"), Some(S::Completed), None, K::Done),
        (Some("plan-review"), Some(S::Completed), None, K::Done),
        (Some("goal-handoff"), Some(S::Completed), None, K::Done),
        (None, Some(S::Completed), None, K::Done),
        (
            Some("first-success-satisfied"),
            Some(S::Completed),
            None,
            K::Done,
        ),
        (None, Some(S::Failed), Some(true), K::ProviderQuota),
        (None, Some(S::Failed), Some(false), K::Error),
        (None, Some(S::Failed), None, K::Error),
        (
            Some("publication failed: the workspace commit threw"),
            Some(S::Failed),
            None,
            K::Error,
        ),
        (None, Some(S::Blocked), None, K::Error),
        (
            Some("provider-stall:call"),
            Some(S::Failed),
            None,
            K::ProviderAbort,
        ),
        (
            Some("verdict-stop:health"),
            Some(S::Failed),
            None,
            K::ProviderAbort,
        ),
        (
            Some("provider-failure"),
            Some(S::Completed),
            None,
            K::ProviderAbort,
        ),
        (
            Some("blocked:ask_user"),
            Some(S::Blocked),
            None,
            K::ProviderAskUser,
        ),
        (
            Some("blocked:provider_unavailable"),
            Some(S::Blocked),
            None,
            K::ProviderAskUser,
        ),
        (
            Some("max-iterations"),
            Some(S::Completed),
            None,
            K::MaxStepsReached,
        ),
        (
            Some("epoch-budget-exhausted"),
            Some(S::Blocked),
            None,
            K::TaskStuck,
        ),
        (
            Some("max-tokens-runaway"),
            Some(S::Blocked),
            None,
            K::TaskStuck,
        ),
        (
            Some("terminal-failure"),
            Some(S::Failed),
            Some(true),
            K::TaskStuck,
        ),
        (Some("failed"), Some(S::Failed), Some(true), K::TaskStuck),
        (Some("blocked"), Some(S::Blocked), None, K::TaskStuck),
        (
            Some("blocked:question"),
            Some(S::Blocked),
            None,
            K::TaskStuck,
        ),
        (
            Some("self-managed-write-rejected"),
            Some(S::Blocked),
            None,
            K::TaskStuck,
        ),
        (
            Some("user-cancel"),
            Some(S::Completed),
            None,
            K::Interrupted,
        ),
        (
            Some("task-winddown"),
            Some(S::Completed),
            None,
            K::Interrupted,
        ),
        (
            Some("parent-cancelled(user-cancel)"),
            Some(S::Completed),
            None,
            K::Interrupted,
        ),
        (
            Some("parent-cancelled(parent-cancelled(task-winddown))"),
            Some(S::Completed),
            None,
            K::Interrupted,
        ),
        (
            Some("parent-cancelled(hard-timeout:task)"),
            Some(S::Failed),
            None,
            K::CutShort,
        ),
        (
            Some("parent-cancelled(provider-stall:call)"),
            Some(S::Failed),
            None,
            K::ProviderAbort,
        ),
        (
            Some("parent-cancelled(verdict-stop:loop-detected)"),
            Some(S::Failed),
            None,
            K::TaskStuck,
        ),
    ];
    for (reason, status, quota, expected) in rows {
        let mut ask = || quota == Some(true);
        let ask = quota.map(|_| &mut ask as &mut dyn FnMut() -> bool);
        let key = terminal_key_of(reason, status, ask);
        assert_eq!(key, expected, "{reason:?} {status:?}");
        assert_eq!(K::parse(key.as_str()), Some(key));
    }
}

#[test]
fn asks_the_provider_registry_only_when_the_reason_does_not_already_say_why() {
    let mut asked = 0;
    let mut ask = || {
        asked += 1;
        true
    };
    let status = Some(S::Failed);
    assert_eq!(
        terminal_key_of(Some("verdict-stop:loop-detected"), status, Some(&mut ask)),
        K::TaskStuck
    );
    assert_eq!(
        terminal_key_of(Some("hard-timeout:task"), status, Some(&mut ask)),
        K::CutShort
    );
    assert_eq!(asked, 0);
}

/// The mapper as it stood before the terminal key was carried, as the test file freezes it.
fn mapping_before_terminal_key(reason: Option<&str>, status: Option<S>, quota: bool) -> Option<M> {
    if let Some(reason) = reason.filter(|r| !r.is_empty()) {
        if reason.starts_with("budget-exhausted") {
            return Some(if reason.ends_with(":tokens") {
                M::TokenBudgetExceeded
            } else {
                M::CostBudgetExceeded
            });
        }
        if reason.starts_with("provider-stall")
            || reason.starts_with("hard-timeout")
            || reason == "task-inactivity"
        {
            return Some(M::ProviderAbort);
        }
        if reason.starts_with("verdict-stop") {
            return Some(if reason.ends_with(":loop-detected") {
                M::TaskStuck
            } else {
                M::ProviderAbort
            });
        }
        if reason.contains("ask_user") || reason.contains("provider_unavailable") {
            return Some(M::ProviderAskUser);
        }
        if [
            "provider-failure",
            "max-tokens-runaway",
            "epoch-budget-exhausted",
        ]
        .contains(&reason)
        {
            return Some(M::TaskStuck);
        }
        if reason == "max-iterations" {
            return Some(M::MaxStepsReached);
        }
        if reason.starts_with("parent-cancelled") {
            return Some(M::ProviderAbort);
        }
    }
    (status == Some(S::Failed)).then_some(if quota {
        M::ProviderQuota
    } else {
        M::ProviderAbort
    })
}

const REASONS: [Option<&str>; 36] = [
    None,
    Some(""),
    Some("done"),
    Some("end_turn"),
    Some("plan-review"),
    Some("goal-handoff"),
    Some("user-cancel"),
    Some("task-winddown"),
    Some("first-success-satisfied"),
    Some("parent-cancelled(user-cancel)"),
    Some("parent-cancelled(hard-timeout:task)"),
    Some("parent-cancelled(provider-stall:call)"),
    Some("parent-cancelled(budget-exhausted:tokens)"),
    Some("parent-cancelled(verdict-stop:loop-detected)"),
    Some("provider-stall:call"),
    Some("provider-stall:task"),
    Some("hard-timeout:call"),
    Some("hard-timeout:task"),
    Some("hard-timeout:x"),
    Some("task-inactivity"),
    Some("budget-exhausted:tokens"),
    Some("budget-exhausted:cost"),
    Some("verdict-stop:health"),
    Some("verdict-stop:loop-detected"),
    Some("blocked:ask_user"),
    Some("blocked:provider_unavailable"),
    Some("provider-failure"),
    Some("max-tokens-runaway"),
    Some("epoch-budget-exhausted"),
    Some("max-iterations"),
    Some("terminal-failure"),
    Some("failed"),
    Some("blocked"),
    Some("self-managed-write-rejected"),
    Some("publication failed: the workspace commit threw"),
    Some("something-new"),
];

#[test]
fn matches_the_mapping_that_predates_the_terminal_key_for_every_reason_status_and_quota_state() {
    for reason in REASONS {
        for status in [Some(S::Completed), Some(S::Failed), Some(S::Blocked), None] {
            for quota in [false, true] {
                let mut ask = || quota;
                assert_eq!(
                    terminal_message_key_of(reason, status, Some(&mut ask)),
                    mapping_before_terminal_key(reason, status, quota),
                    "{reason:?} / {status:?} / quota={quota}"
                );
            }
        }
    }
}

const STAMPED: [(K, M); 5] = [
    (K::TaskStuck, M::TaskStuck),
    (K::ProviderAbort, M::ProviderAbort),
    (K::ProviderQuota, M::ProviderQuota),
    (K::TokenBudgetExceeded, M::TokenBudgetExceeded),
    (K::MaxStepsReached, M::MaxStepsReached),
];

fn stamps(text: &str) -> Vec<K> {
    system_stamps_in(Some(&JsString::from(text)))
}

fn message(key: M, language: &str, params: &[(&str, &str)]) -> String {
    let params: Object = params
        .iter()
        .map(|(k, v)| (JsString::from(*k), sb_js::json::Value::from(*v)))
        .collect();
    get_resilience_message(key, language, Some(&params))
        .unwrap()
        .to_string_lossy()
}

fn fill(template: &str) -> String {
    template
        .replace("{provider}", "Kimi")
        .replace(
            "{detail}",
            "You've reached your usage limit for this billing cycle.",
        )
        .replace("{used}", "812")
        .replace("{budget}", "800")
}

#[test]
fn knows_every_locale() {
    assert_eq!(renderings_of(M::TaskStuck).len(), 8);
}

#[test]
fn finds_task_stuck_in_all_eight_locales() {
    for text in renderings_of(M::TaskStuck) {
        assert_eq!(stamps(text), [K::TaskStuck], "{text}");
    }
}

#[test]
fn finds_each_stamped_key_in_every_locale_parameters_filled_in() {
    for (key, message_key) in STAMPED {
        for template in renderings_of(message_key) {
            let text = format!(
                "Worker report: wired the sprinkler timers.\n\n{}",
                fill(template)
            );
            assert_eq!(stamps(&text), [key], "{key:?}: {template}");
        }
    }
}

#[test]
fn finds_a_stamp_whose_start_the_500_character_excerpt_cut_off() {
    assert_eq!(
        stamps(
            "fter multiple approaches. I'll share what I tried and where I got blocked so we can move forward together."
        ),
        [K::TaskStuck]
    );
}

#[test]
fn finds_the_quota_notice_with_its_provider_and_reply_filled_in() {
    let en = message(
        M::ProviderQuota,
        "en",
        &[
            ("provider", "Kimi"),
            ("detail", "Your quota will be refreshed in the next cycle."),
        ],
    );
    let tr = message(
        M::ProviderQuota,
        "tr",
        &[("provider", "Kimi"), ("detail", "Kota doldu.")],
    );
    assert_eq!(stamps(&en), [K::ProviderQuota]);
    assert_eq!(stamps(&tr), [K::ProviderQuota]);
}

#[test]
fn finds_a_stamp_that_a_line_wrap_broke() {
    let wrapped =
        message(M::TaskStuck, "en", &[]).replacen(" after multiple", "\n  after multiple", 1);
    assert_eq!(stamps(&wrapped), [K::TaskStuck]);
}

#[test]
fn names_every_stamp_in_a_result_worst_first() {
    let text = [
        message(
            M::ProviderQuota,
            "en",
            &[("provider", "Kimi"), ("detail", "limit")],
        ),
        "Then the next attempt ran.".to_owned(),
        message(M::TaskStuck, "en", &[]),
    ]
    .join("\n");
    assert_eq!(stamps(&text), [K::TaskStuck, K::ProviderQuota]);
}

#[test]
fn reads_a_workers_own_words_as_nothing() {
    assert_eq!(
        stamps("I'll add the double jump; enemies can't pass walls."),
        []
    );
    assert_eq!(
        stamps("I got stuck on the jump physics for a while, then fixed it. Tests are green."),
        []
    );
    assert_eq!(stamps(""), []);
    assert_eq!(system_stamps_in(None), []);
}

/// The `systemStamps` branch of `isTerminalFailureReport`.
fn failure_report_by_stamps(text: &str) -> bool {
    stamps(text)
        .iter()
        .any(|key| FAILED_TERMINAL_KEYS.contains(&key.as_str()))
}

#[test]
fn is_a_failure_report_in_every_locale_when_the_caller_asks_for_the_stamps() {
    for text in renderings_of(M::TaskStuck) {
        assert!(failure_report_by_stamps(text), "{text}");
    }
    let quota = message(
        M::ProviderQuota,
        "en",
        &[("provider", "Kimi"), ("detail", "limit")],
    );
    assert!(failure_report_by_stamps(&quota));
}

#[test]
fn still_reads_a_workers_description_of_the_game_as_no_failure() {
    assert!(!failure_report_by_stamps(
        "I'll add the double jump; enemies can't pass walls."
    ));
}
