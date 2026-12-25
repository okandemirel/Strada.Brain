//! `src/config/campaign-config.test.ts`: the campaign scope gate's settings.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use sb_config::config::campaign_settings::AcceptanceWriter;
use sb_config::config::scope_gate_mode::ScopeGateMode;
use support::Project;

#[test]
fn defaults_gate_off_writer_auto_400_requirement_rows() {
    let p = Project::new();
    let campaign = p.load(&[]).campaign.clone();
    assert_eq!(campaign.scope_gate, ScopeGateMode::Off);
    assert_eq!(campaign.acceptance_writer, None);
    assert_eq!(campaign.max_requirement_rows, 400.0);
    assert!(!p.said().contains("CAMPAIGN_SCOPE_GATE"));
}

#[test]
fn campaign_scope_gate_takes_off_shadow_and_on() {
    let p = Project::new();
    let gate = |value: &str| {
        p.load(&[("CAMPAIGN_SCOPE_GATE", value)])
            .campaign
            .scope_gate
    };
    for (value, mode) in [
        ("off", ScopeGateMode::Off),
        ("shadow", ScopeGateMode::Shadow),
        ("on", ScopeGateMode::On),
        (" Shadow ", ScopeGateMode::Shadow),
        ("", ScopeGateMode::Off),
    ] {
        assert_eq!(gate(value), mode, "{value:?}");
    }
}

#[test]
fn an_unreadable_campaign_scope_gate_boots_with_the_gate_off_and_a_warning_naming_it() {
    for raw in ["true", "1", "enforce"] {
        let p = Project::new();
        let config = p.load(&[("CAMPAIGN_SCOPE_GATE", raw)]);
        assert_eq!(config.campaign.scope_gate, ScopeGateMode::Off, "{raw}");
        let said = p.said();
        assert!(said.contains("CAMPAIGN_SCOPE_GATE"), "{raw}: {said}");
        assert!(said.contains(&format!("\"{raw}\"")), "{raw}: {said}");
    }
}

#[test]
fn campaign_acceptance_writer_reads_provider_model_auto_or_empty_means_pick_at_run_time() {
    let p = Project::new();
    let writer = |value: &str| {
        p.load(&[("CAMPAIGN_ACCEPTANCE_WRITER", value)])
            .campaign
            .acceptance_writer
            .clone()
    };
    let named = |provider: &str, model: Option<&str>| {
        Some(AcceptanceWriter {
            provider: provider.to_owned(),
            model: model.map(str::to_owned),
        })
    };
    assert_eq!(writer("opencode2"), named("opencode2", None));
    assert_eq!(
        writer(" OpenRouter:vendor/model-x:free "),
        named("openrouter", Some("vendor/model-x:free"))
    );
    assert_eq!(writer("auto"), None);
    assert_eq!(writer(""), None);
}

#[test]
fn a_malformed_campaign_acceptance_writer_is_a_config_error_that_names_the_setting() {
    let p = Project::new();
    for raw in [":model", "open code", "provider:"] {
        let message = p.refusal(&[("CAMPAIGN_ACCEPTANCE_WRITER", raw)]);
        assert!(message.contains("campaignAcceptanceWriter"), "{raw}");
    }
}

#[test]
fn campaign_max_requirement_rows_is_held_to_50_to_2000() {
    let p = Project::new();
    let at = |value: &str| {
        p.load_env(&p.env(&[("CAMPAIGN_MAX_REQUIREMENT_ROWS", value)]))
            .map(|c| c.campaign.max_requirement_rows)
            .map_err(|e| e.to_string())
    };
    assert_eq!(at("50"), Ok(50.0));
    assert_eq!(at("2000"), Ok(2000.0));
    for value in ["49", "2001", "many"] {
        assert!(
            at(value)
                .unwrap_err()
                .contains("campaignMaxRequirementRows"),
            "{value}"
        );
    }
}

#[test]
fn defaults_no_physical_device_named_and_xcode_may_not_change_provisioning() {
    let p = Project::new();
    let campaign = p.load(&[]).campaign.clone();
    assert_eq!(campaign.device_id, None);
    assert_eq!(campaign.allow_provisioning_updates, Some(false));
    let blank = p.load(&[("CAMPAIGN_DEVICE_ID", "  ")]);
    assert_eq!(blank.campaign.device_id, None);
}

#[test]
fn campaign_device_id_names_the_device_and_provisioning_is_on_only_when_it_says_so() {
    let p = Project::new();
    let config = p.load(&[
        ("CAMPAIGN_DEVICE_ID", " R5CT90ABCDE "),
        ("CAMPAIGN_ALLOW_PROVISIONING_UPDATES", "true"),
    ]);
    assert_eq!(config.campaign.device_id.as_deref(), Some("R5CT90ABCDE"));
    assert_eq!(config.campaign.allow_provisioning_updates, Some(true));
    for off in ["false", "0", "", "maybe"] {
        let config = p.load(&[("CAMPAIGN_ALLOW_PROVISIONING_UPDATES", off)]);
        assert_eq!(
            config.campaign.allow_provisioning_updates,
            Some(false),
            "{off}"
        );
    }
}
