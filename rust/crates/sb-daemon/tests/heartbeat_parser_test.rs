//! `daemon/heartbeat-parser.test.ts`.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::{LazyLock, Mutex, PoisonError};

use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, ChecklistPriority, ChecklistTriggerDef, FileWatchTriggerDef,
    HeartbeatTriggerDef,
};
use sb_daemon::daemon::heartbeat_parser::{TimeConfig, parse_heartbeat_file, parse_natural_time};
use sb_replay::TempDir;

const DEFAULT: TimeConfig = TimeConfig {
    morning_hour: 9.0,
    afternoon_hour: 14.0,
    evening_hour: 18.0,
};

fn parsed(content: &str) -> Vec<HeartbeatTriggerDef> {
    parse_heartbeat_file(content, None)
}

fn kind(def: &HeartbeatTriggerDef) -> &'static str {
    match def {
        HeartbeatTriggerDef::Cron(_) => "cron",
        HeartbeatTriggerDef::FileWatch(_) => "file-watch",
        HeartbeatTriggerDef::Checklist(_) => "checklist",
        HeartbeatTriggerDef::Webhook(_) => "webhook",
    }
}

fn base(def: &HeartbeatTriggerDef) -> &BaseTriggerDef {
    match def {
        HeartbeatTriggerDef::Cron(d) => &d.base,
        HeartbeatTriggerDef::FileWatch(d) => &d.base,
        HeartbeatTriggerDef::Checklist(d) => &d.base,
        HeartbeatTriggerDef::Webhook(d) => &d.base,
    }
}

fn names(defs: &[HeartbeatTriggerDef]) -> Vec<&str> {
    defs.iter().map(|d| base(d).name.as_str()).collect()
}

fn cron(def: &HeartbeatTriggerDef) -> &str {
    match def {
        HeartbeatTriggerDef::Cron(d) => &d.cron,
        other => panic!("not a cron trigger: {other:?}"),
    }
}

fn file_watch(def: &HeartbeatTriggerDef) -> &FileWatchTriggerDef {
    match def {
        HeartbeatTriggerDef::FileWatch(d) => d,
        other => panic!("not a file-watch trigger: {other:?}"),
    }
}

fn checklist(def: &HeartbeatTriggerDef) -> &ChecklistTriggerDef {
    match def {
        HeartbeatTriggerDef::Checklist(d) => d,
        other => panic!("not a checklist trigger: {other:?}"),
    }
}

fn item_text(def: &HeartbeatTriggerDef, i: usize) -> String {
    checklist(def).items[i].text.to_string_lossy()
}

fn time(text: &str) -> Option<String> {
    parse_natural_time(text, &DEFAULT)
}

/// The warnings the parser logged while it read `content`.
fn warnings_of(content: &str) -> (Vec<HeartbeatTriggerDef>, Vec<String>) {
    static LOG: LazyLock<(TempDir, Mutex<()>)> = LazyLock::new(|| {
        let dir = TempDir::new().unwrap();
        sb_log::logger::create_logger_with_console(
            "warn",
            &dir.join("daemon.log"),
            Box::new(std::io::sink()),
        )
        .unwrap();
        (dir, Mutex::new(()))
    });
    let _alone = LOG.1.lock().unwrap_or_else(PoisonError::into_inner);
    let file = LOG.0.join("daemon.log");
    let before = std::fs::read_to_string(&file)
        .unwrap_or_default()
        .lines()
        .count();
    let defs = parsed(content);
    let after = std::fs::read_to_string(&file).unwrap_or_default();
    (
        defs,
        after.lines().skip(before).map(str::to_owned).collect(),
    )
}

#[test]
fn parses_a_single_cron_trigger_with_heading_cron_and_action() {
    let result = parsed(
        "## Triggers\n\n### Every morning at 9am\n- cron: 0 9 * * *\n- action: Check for new Unity compile errors\n",
    );
    assert_eq!(result.len(), 1);
    assert_eq!(kind(&result[0]), "cron");
    assert_eq!(names(&result), ["every-morning-at-9am"]);
    assert_eq!(cron(&result[0]), "0 9 * * *");
    assert_eq!(
        base(&result[0]).action.to_string_lossy(),
        "Check for new Unity compile errors"
    );
}

#[test]
fn defaults_to_cron_type_when_no_type_field_but_cron_field_present() {
    let result = parsed("### Legacy trigger\n- cron: 0 * * * *\n- action: Legacy action\n");
    assert_eq!(result.len(), 1);
    assert_eq!(kind(&result[0]), "cron");
}

#[test]
fn parses_multiple_triggers_from_one_file() {
    let result = parsed(
        "## Triggers\n\n### Every morning at 9am\n- cron: 0 9 * * *\n- action: Check for new Unity compile errors\n\n### Every hour\n- cron: 0 * * * *\n- action: Summarize recent git commits\n",
    );
    assert_eq!(names(&result), ["every-morning-at-9am", "every-hour"]);
}

#[test]
fn parses_explicit_type_cron() {
    let result =
        parsed("### Scheduled check\n- type: cron\n- cron: 0 9 * * *\n- action: Run tests\n");
    assert_eq!(result.len(), 1);
    assert_eq!(cron(&result[0]), "0 9 * * *");
}

#[test]
fn slugifies_heading_correctly_lowercase_hyphens_no_leading_trailing_hyphens() {
    let result = parsed("### ---Hello World 123---\n- cron: 0 9 * * *\n- action: test\n");
    assert_eq!(names(&result), ["hello-world-123"]);
}

#[test]
fn skips_a_section_whose_heading_slugifies_to_an_already_used_name_with_a_warning_instead_of_aborting_boot_audited_2026_09_02()
 {
    let (result, warnings) = warnings_of(
        "### Nightly Build\n- cron: 0 2 * * *\n- action: Build the game\n\n### nightly-build\n- cron: 0 3 * * *\n- action: Build it again\n",
    );
    assert_eq!(names(&result), ["nightly-build"]);
    assert_eq!(cron(&result[0]), "0 2 * * *");
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("trigger 'nightly-build'")
                && w.contains("duplicate")
                && w.contains("skipping")),
        "{warnings:?}"
    );
}

#[test]
fn a_skipped_section_does_not_reserve_its_slug_the_later_valid_one_still_parses_audited_2026_09_02()
{
    let (result, warnings) = warnings_of(
        "### Nightly Build\n- type: cron\n- action: Build the game\n\n### nightly-build\n- cron: 0 3 * * *\n- action: Build the game\n\n### Morning Report\n- action: Summarize overnight work\n\n### morning-report\n- cron: 0 9 * * *\n- action: Summarize overnight work\n",
    );
    assert_eq!(names(&result), ["nightly-build", "morning-report"]);
    assert_eq!(cron(&result[0]), "0 3 * * *");
    assert_eq!(cron(&result[1]), "0 9 * * *");
    assert!(
        !warnings.iter().any(|w| w.contains("duplicate")),
        "{warnings:?}"
    );
}

#[test]
fn skips_cron_triggers_with_missing_cron_field() {
    let result = parsed(
        "### Missing cron\n- type: cron\n- action: do something\n\n### Valid trigger\n- cron: 0 9 * * *\n- action: do another thing\n",
    );
    assert_eq!(names(&result), ["valid-trigger"]);
}

#[test]
fn skips_cron_triggers_with_missing_action_field() {
    let result = parsed(
        "### Missing action\n- cron: 0 9 * * *\n\n### Valid trigger\n- cron: 0 9 * * *\n- action: do something\n",
    );
    assert_eq!(names(&result), ["valid-trigger"]);
}

#[test]
fn handles_optional_timeout_field_seconds_ms() {
    let result =
        parsed("### With timeout\n- cron: 0 9 * * *\n- action: long task\n- timeout: 120\n");
    assert_eq!(base(&result[0]).timeout, Some(120_000.0));
}

#[test]
fn handles_optional_enabled_field() {
    let result =
        parsed("### Disabled trigger\n- cron: 0 9 * * *\n- action: skipped\n- enabled: false\n");
    assert_eq!(result.len(), 1);
    assert_eq!(base(&result[0]).enabled, Some(false));
}

#[test]
fn defaults_enabled_to_true_when_not_specified() {
    let result = parsed("### No enabled field\n- cron: 0 9 * * *\n- action: test\n");
    assert_eq!(base(&result[0]).enabled, Some(true));
}

#[test]
fn extracts_cooldown_field_for_cron_trigger() {
    let result = parsed("### With cooldown\n- cron: 0 9 * * *\n- action: test\n- cooldown: 60\n");
    assert_eq!(base(&result[0]).cooldown, Some(60.0));
}

#[test]
fn extracts_cooldown_field_for_file_watch_trigger() {
    let result = parsed(
        "### Watch with cooldown\n- type: file-watch\n- path: ./src\n- action: check\n- cooldown: 120\n",
    );
    assert_eq!(base(&result[0]).cooldown, Some(120.0));
}

#[test]
fn returns_empty_array_for_empty_content() {
    assert!(parsed("").is_empty());
}

#[test]
fn returns_empty_array_for_content_with_no_h3_headings() {
    assert!(parsed("## Triggers\n\nJust some text without any h3 triggers.\n").is_empty());
}

#[test]
fn ignores_content_before_first_heading() {
    let result = parsed(
        "# My HEARTBEAT.md\n\nSome description text here.\n\n## Triggers\n\nSome more text.\n\n### Actual trigger\n- cron: 0 9 * * *\n- action: do work\n",
    );
    assert_eq!(names(&result), ["actual-trigger"]);
}

#[test]
fn skips_triggers_with_invalid_cron_expressions() {
    let result = parsed(
        "### Bad cron\n- cron: not-a-cron\n- action: will be skipped\n\n### Good trigger\n- cron: 0 9 * * *\n- action: will be kept\n",
    );
    assert_eq!(names(&result), ["good-trigger"]);
}

#[test]
fn parses_file_watch_trigger_with_full_fields() {
    let result = parsed(
        "### Watch Unity scripts\n- type: file-watch\n- path: ./Assets/Scripts\n- pattern: *.cs\n- debounce: 500\n- recursive: true\n- ignore: node_modules, .git, *.d.ts\n- action: Check for compile errors in changed scripts\n",
    );
    assert_eq!(result.len(), 1);
    let fw = file_watch(&result[0]);
    assert_eq!(fw.path, "./Assets/Scripts");
    assert_eq!(fw.pattern.as_deref(), Some("*.cs"));
    assert_eq!(fw.debounce, Some(500.0));
    assert_eq!(fw.recursive, Some(true));
    assert_eq!(
        fw.ignore.as_deref(),
        Some(
            &[
                "node_modules".to_owned(),
                ".git".to_owned(),
                "*.d.ts".to_owned()
            ][..]
        )
    );
    assert_eq!(
        fw.base.action.to_string_lossy(),
        "Check for compile errors in changed scripts"
    );
}

#[test]
fn skips_file_watch_trigger_with_missing_path() {
    let result = parsed(
        "### Missing path\n- type: file-watch\n- action: check\n\n### Valid\n- cron: 0 9 * * *\n- action: test\n",
    );
    assert_eq!(names(&result), ["valid"]);
}

#[test]
fn uses_default_values_for_optional_file_watch_fields() {
    let result =
        parsed("### Minimal watch\n- type: file-watch\n- path: ./src\n- action: check changes\n");
    let fw = file_watch(&result[0]);
    assert_eq!(fw.path, "./src");
    assert_eq!(fw.pattern, None);
    assert_eq!(fw.debounce, None);
    assert_eq!(fw.recursive, Some(true));
    assert_eq!(
        fw.ignore.as_deref(),
        Some(
            &[
                "node_modules".to_owned(),
                ".git".to_owned(),
                "*.d.ts".to_owned()
            ][..]
        )
    );
}

#[test]
fn parses_recursive_false_for_file_watch() {
    let result = parsed(
        "### Watch flat\n- type: file-watch\n- path: ./root\n- recursive: false\n- action: check\n",
    );
    assert_eq!(file_watch(&result[0]).recursive, Some(false));
}

#[test]
fn parses_checklist_trigger_with_emoji_priorities() {
    let result = parsed(
        "### Daily checklist\n- type: checklist\n- action: Review pending items\n\n#### Tasks\n- [ ] \u{1F534} Fix login bug (every morning)\n- [ ] \u{1F7E2} Update README (weekly on Monday)\n- [ ] Review PR queue (every afternoon)\n",
    );
    let items = &checklist(&result[0]).items;
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].priority, ChecklistPriority::High);
    assert_eq!(item_text(&result[0], 0), "Fix login bug");
    assert!(!items[0].checked);
    assert!(items[0].schedule.is_some());
    assert_eq!(items[1].priority, ChecklistPriority::Low);
    assert_eq!(item_text(&result[0], 1), "Update README");
    assert_eq!(items[2].priority, ChecklistPriority::Medium);
    assert_eq!(item_text(&result[0], 2), "Review PR queue");
}

#[test]
fn parses_checked_items_with_x() {
    let result = parsed(
        "### Tasks\n- type: checklist\n- action: review\n\n#### Tasks\n- [x] \u{1F534} Already done\n- [ ] Still todo\n",
    );
    let items = &checklist(&result[0]).items;
    assert!(items[0].checked);
    assert_eq!(item_text(&result[0], 0), "Already done");
    assert!(!items[1].checked);
}

#[test]
fn parses_multi_line_checklist_descriptions() {
    let result = parsed(
        "### Tasks\n- type: checklist\n- action: review\n\n#### Tasks\n- [ ] \u{1F534} Fix login bug (every morning)\n  Check authentication flow,\n  verify session tokens,\n  test edge cases\n- [ ] Simple item\n",
    );
    let items = &checklist(&result[0]).items;
    assert_eq!(
        items[0]
            .multiline_description
            .as_ref()
            .unwrap()
            .to_string_lossy(),
        "Check authentication flow,\nverify session tokens,\ntest edge cases"
    );
    assert_eq!(items[1].multiline_description, None);
}

#[test]
fn parses_yellow_circle_emoji_as_medium_priority() {
    let result = parsed(
        "### Tasks\n- type: checklist\n- action: review\n\n#### Tasks\n- [ ] \u{1F7E1} Medium priority item\n",
    );
    assert_eq!(
        checklist(&result[0]).items[0].priority,
        ChecklistPriority::Medium
    );
}

#[test]
fn defaults_to_medium_priority_when_no_emoji() {
    let result = parsed(
        "### Tasks\n- type: checklist\n- action: review\n\n#### Tasks\n- [ ] No emoji item\n",
    );
    assert_eq!(
        checklist(&result[0]).items[0].priority,
        ChecklistPriority::Medium
    );
}

#[test]
fn parses_checklist_items_without_tasks_heading() {
    let result = parsed(
        "### Tasks\n- type: checklist\n- action: review\n\n- [ ] Direct item one\n- [ ] Direct item two\n",
    );
    assert_eq!(checklist(&result[0]).items.len(), 2);
}

#[test]
fn parses_webhook_trigger_minimal() {
    let result = parsed("### External hook\n- type: webhook\n- action: Process incoming event\n");
    assert_eq!(result.len(), 1);
    assert_eq!(kind(&result[0]), "webhook");
    assert_eq!(
        base(&result[0]).action.to_string_lossy(),
        "Process incoming event"
    );
    assert_eq!(names(&result), ["external-hook"]);
}

#[test]
fn parses_mixed_trigger_types_in_a_single_file() {
    let result = parsed(
        "## Triggers\n\n### Morning check\n- cron: 0 9 * * *\n- action: Morning routine\n\n### Watch scripts\n- type: file-watch\n- path: ./src\n- action: Check changes\n\n### Daily tasks\n- type: checklist\n- action: Review items\n\n#### Tasks\n- [ ] Item one\n\n### API hook\n- type: webhook\n- action: Handle API event\n",
    );
    let kinds: Vec<&str> = result.iter().map(kind).collect();
    assert_eq!(kinds, ["cron", "file-watch", "checklist", "webhook"]);
}

#[test]
fn skips_sections_with_invalid_type_value() {
    let result = parsed(
        "### Unknown type\n- type: unknown-type\n- action: something\n\n### Valid cron\n- cron: 0 9 * * *\n- action: test\n",
    );
    assert_eq!(names(&result), ["valid-cron"]);
}

#[test]
fn skips_sections_with_neither_type_nor_cron_field() {
    let result = parsed(
        "### Ambiguous section\n- action: something\n\n### Valid\n- cron: 0 9 * * *\n- action: test\n",
    );
    assert_eq!(names(&result), ["valid"]);
}

#[test]
fn parses_every_morning() {
    assert_eq!(time("every morning").as_deref(), Some("0 9 * * *"));
}

#[test]
fn parses_every_afternoon() {
    assert_eq!(time("every afternoon").as_deref(), Some("0 14 * * *"));
}

#[test]
fn parses_every_evening() {
    assert_eq!(time("every evening").as_deref(), Some("0 18 * * *"));
}

#[test]
fn parses_daily() {
    assert_eq!(time("daily").as_deref(), Some("0 9 * * *"));
}

#[test]
fn parses_every_hour() {
    assert_eq!(time("every hour").as_deref(), Some("0 * * * *"));
}

#[test]
fn parses_every_n_min_patterns() {
    assert_eq!(time("every 5 min").as_deref(), Some("*/5 * * * *"));
    assert_eq!(time("every 15 minutes").as_deref(), Some("*/15 * * * *"));
}

#[test]
fn parses_weekly_on_monday() {
    assert_eq!(time("weekly on Monday").as_deref(), Some("0 9 * * 1"));
}

#[test]
fn parses_weekly_on_friday() {
    assert_eq!(time("weekly on Friday").as_deref(), Some("0 9 * * 5"));
}

#[test]
fn is_case_insensitive() {
    assert_eq!(time("Every Morning").as_deref(), Some("0 9 * * *"));
    assert_eq!(time("DAILY").as_deref(), Some("0 9 * * *"));
    assert_eq!(time("Weekly On Wednesday").as_deref(), Some("0 9 * * 3"));
}

#[test]
fn returns_undefined_for_unrecognized_phrases() {
    assert_eq!(time("sometime later"), None);
    assert_eq!(time(""), None);
}

#[test]
fn respects_configurable_hours() {
    let custom = TimeConfig {
        morning_hour: 7.0,
        afternoon_hour: 13.0,
        evening_hour: 20.0,
    };
    for (text, expected) in [
        ("every morning", "0 7 * * *"),
        ("every afternoon", "0 13 * * *"),
        ("every evening", "0 20 * * *"),
        ("daily", "0 7 * * *"),
    ] {
        assert_eq!(parse_natural_time(text, &custom).as_deref(), Some(expected));
    }
}

#[test]
fn parses_weekly_on_all_days() {
    for (day, number) in [
        ("Sunday", 0),
        ("Tuesday", 2),
        ("Wednesday", 3),
        ("Thursday", 4),
        ("Saturday", 6),
    ] {
        let expected = format!("0 9 * * {number}");
        assert_eq!(time(&format!("weekly on {day}")), Some(expected));
    }
}
