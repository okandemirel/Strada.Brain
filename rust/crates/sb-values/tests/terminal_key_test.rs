//! `src/agents/autonomy/terminal-key.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::json::Value;
use sb_values::agents::autonomy::terminal_key::{
    OUTAGE_TERMINALS, RED_TERMINALS, RunIntegritySource, TERMINAL_KEYS, TerminalClass,
    TerminalKey as K, is_terminal_key, terminal_class, worst_terminal,
};

#[test]
fn every_key_is_in_exactly_one_class() {
    for key in TERMINAL_KEYS {
        let in_red = RED_TERMINALS.contains(&key);
        let in_outage = OUTAGE_TERMINALS.contains(&key);
        assert!(!(in_red && in_outage), "{key:?}");
        let expected = if in_red {
            TerminalClass::Red
        } else if in_outage {
            TerminalClass::Outage
        } else if key == K::Done {
            TerminalClass::Done
        } else {
            TerminalClass::Interrupted
        };
        assert_eq!(terminal_class(key), expected, "{key:?}");
    }
    let interrupted: Vec<K> = TERMINAL_KEYS
        .into_iter()
        .filter(|k| terminal_class(*k) == TerminalClass::Interrupted)
        .collect();
    assert_eq!(interrupted, [K::Interrupted]);
}

#[test]
fn a_stuck_cut_short_or_crashed_run_is_red_a_provider_that_failed_it_is_an_outage() {
    for key in [
        K::TaskStuck,
        K::MaxStepsReached,
        K::TokenBudgetExceeded,
        K::CutShort,
        K::Error,
    ] {
        assert_eq!(terminal_class(key), TerminalClass::Red, "{key:?}");
    }
    for key in [K::ProviderQuota, K::ProviderAbort, K::ProviderAskUser] {
        assert_eq!(terminal_class(key), TerminalClass::Outage, "{key:?}");
    }
}

#[test]
fn recognizes_only_the_keys_it_defines() {
    assert!(is_terminal_key(&Value::from("task_stuck")));
    assert!(is_terminal_key(&Value::from("done")));
    assert!(!is_terminal_key(&Value::from("provider_slow")));
    assert!(!is_terminal_key(&Value::from("TASK_STUCK")));
    assert!(!is_terminal_key(&Value::Undefined));
    assert!(!is_terminal_key(&Value::Number(3.0)));
}

#[test]
fn red_outranks_an_outage_whichever_came_first() {
    assert_eq!(
        worst_terminal([K::ProviderQuota, K::TaskStuck]),
        Some(K::TaskStuck)
    );
    assert_eq!(
        worst_terminal([K::TaskStuck, K::ProviderQuota]),
        Some(K::TaskStuck)
    );
    assert_eq!(
        worst_terminal([K::Done, K::CutShort, K::ProviderAbort]),
        Some(K::CutShort)
    );
}

#[test]
fn an_outage_outranks_an_interruption_and_an_interruption_outranks_done() {
    assert_eq!(
        worst_terminal([K::Done, K::Interrupted, K::ProviderAskUser]),
        Some(K::ProviderAskUser)
    );
    assert_eq!(
        worst_terminal([K::Done, K::Interrupted, K::Done]),
        Some(K::Interrupted)
    );
    assert_eq!(worst_terminal([K::Done, K::Done]), Some(K::Done));
}

#[test]
fn is_deterministic_inside_a_class_the_key_listed_first_in_terminal_keys_wins() {
    assert_eq!(worst_terminal([K::Error, K::TaskStuck]), Some(K::TaskStuck));
    assert_eq!(
        worst_terminal([K::ProviderAskUser, K::ProviderQuota]),
        Some(K::ProviderQuota)
    );
}

#[test]
fn orders_every_pair_of_classes_not_just_the_ones_above() {
    let rank = |k: K| match terminal_class(k) {
        TerminalClass::Red => 3,
        TerminalClass::Outage => 2,
        TerminalClass::Interrupted => 1,
        TerminalClass::Done => 0,
    };
    for a in TERMINAL_KEYS {
        for b in TERMINAL_KEYS {
            let worst = worst_terminal([a, b]).unwrap();
            assert_eq!(rank(worst), rank(a).max(rank(b)), "{a:?} vs {b:?}");
        }
    }
}

#[test]
fn no_key_observed_is_not_a_clean_finish() {
    assert_eq!(worst_terminal([]), None);
}

#[test]
fn a_source_is_spelled_as_the_original_stores_it() {
    assert_eq!(RunIntegritySource::Spine.as_str(), "spine");
    assert_eq!(RunIntegritySource::LegacyStamp.as_str(), "legacy-stamp");
}
