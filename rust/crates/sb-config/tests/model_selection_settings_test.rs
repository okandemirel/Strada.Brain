//! `src/config/model-selection-settings.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use sb_config::config::model_selection_settings::{
    ModelPin, ModelSelectionConfig, ModelSelectionMode,
};
use support::Project;

#[test]
fn default_to_auto_no_pins_no_exclusions_a_derived_ceiling_and_3_probes_a_day() {
    assert_eq!(
        Project::new().load(&[]).model_selection,
        ModelSelectionConfig {
            mode: ModelSelectionMode::Auto,
            pins: Vec::new(),
            exclude: Vec::new(),
            price_ceiling: None,
            probes_per_day: 3.0,
        }
    );
}

#[test]
fn read_the_owners_limits_a_model_id_keeping_its_own_colons() {
    let config = Project::new().load(&[
        ("MODEL_SELECTION", "OFF"),
        ("MODEL_PINS", "opencode:qwen3:free, claude:claude-x"),
        ("MODEL_EXCLUDE", "*-preview,opencode:glm-1"),
        ("MODEL_PRICE_CEILING", "2.5"),
        ("MODEL_PROBES_PER_DAY", "0"),
    ]);
    let pin = |seat: &str, model: &str| ModelPin {
        seat: seat.to_owned(),
        model: model.to_owned(),
    };
    assert_eq!(
        config.model_selection,
        ModelSelectionConfig {
            mode: ModelSelectionMode::Off,
            pins: vec![pin("opencode", "qwen3:free"), pin("claude", "claude-x")],
            exclude: vec!["*-preview".to_owned(), "opencode:glm-1".to_owned()],
            price_ceiling: Some(2.5),
            probes_per_day: 0.0,
        }
    );
}

#[test]
fn stop_the_boot_on_a_limit_that_cannot_be_read_rather_than_run_without_it() {
    let p = Project::new();
    for (name, value) in [
        ("MODEL_SELECTION", "of"),
        ("MODEL_PINS", "opencode"),
        ("MODEL_PINS", "opencode:"),
        ("MODEL_EXCLUDE", "one two"),
        ("MODEL_PRICE_CEILING", "cheap"),
        ("MODEL_PRICE_CEILING", "-1"),
        ("MODEL_PROBES_PER_DAY", "many"),
    ] {
        assert!(
            p.load_env(&p.env(&[(name, value)])).is_err(),
            "{name}={value}"
        );
    }
}
