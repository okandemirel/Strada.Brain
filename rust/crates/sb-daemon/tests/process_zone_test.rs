//! A trigger given no zone hands `croner` the one `Intl` resolves, so what that name does is
//! what the trigger does. Expected text recorded from the original under `TZ=""`.

#![allow(clippy::unwrap_used)]

mod common;

use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, ChecklistItem, ChecklistPriority, ChecklistTriggerDef, ITrigger,
    TriggerMetadata, TriggerType,
};
use sb_daemon::croner::Cron;
use sb_daemon::daemon::triggers::checklist_trigger::ChecklistTrigger;
use sb_daemon::daemon::triggers::cron_trigger::CronTrigger;

const REFUSED: &str = "CronDate: Failed to convert date to timezone 'Etc/Unknown'. This may happen with invalid timezone names or dates. Original error: toTZ: Invalid timezone 'Etc/Unknown' or date. Please provide a valid IANA timezone (e.g., 'America/New_York', 'Europe/Stockholm'). Original error: Invalid time zone specified: Etc/Unknown";

const AT: f64 = 4_000_000_000_000.0;

#[test]
fn a_cron_trigger_without_a_zone_uses_the_resolved_name() {
    if !common::in_zone("", "a_cron_trigger_without_a_zone_uses_the_resolved_name") {
        return;
    }
    let metadata = TriggerMetadata {
        name: "c".to_owned(),
        description: "d".into(),
        r#type: TriggerType::Cron,
        cooldown_seconds: None,
    };
    let trigger = CronTrigger::new(metadata, "0 12 * * *", None).unwrap();
    assert_eq!(trigger.get_next_run().unwrap_err().message, REFUSED);
    assert_eq!(trigger.should_fire(AT).unwrap_err().message, REFUSED);
}

#[test]
fn a_checklist_trigger_without_a_zone_uses_the_resolved_name() {
    if !common::in_zone(
        "",
        "a_checklist_trigger_without_a_zone_uses_the_resolved_name",
    ) {
        return;
    }
    let list = ChecklistTriggerDef {
        base: BaseTriggerDef {
            name: "l".to_owned(),
            action: "a".into(),
            timeout: None,
            enabled: None,
            cooldown: None,
        },
        items: vec![ChecklistItem {
            text: "x".into(),
            checked: false,
            priority: ChecklistPriority::High,
            schedule: Some("0 9 * * *".into()),
            multiline_description: None,
        }],
    };
    let trigger = ChecklistTrigger::new(&list, None).unwrap();
    assert_eq!(trigger.should_fire(AT).unwrap_err().message, REFUSED);
}

/// Lord Howe's clocks go back half an hour: 01:40 comes twice, and with no zone given `croner`
/// leaves the choice to `Date`. Recorded from the original.
#[test]
fn a_time_shown_twice_is_the_earlier_one_without_a_zone() {
    if !common::in_zone(
        "Australia/Lord_Howe",
        "a_time_shown_twice_is_the_earlier_one_without_a_zone",
    ) {
        return;
    }
    let cron = Cron::new("*/20 * * * *", None).unwrap();
    for after in [3_826_189_500_000.0, 3_826_191_660_000.0] {
        assert_eq!(cron.next_run(after).unwrap(), Some(3_826_190_400_000.0));
    }
}
