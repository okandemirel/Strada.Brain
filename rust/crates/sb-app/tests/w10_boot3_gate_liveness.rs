//! `gate-liveness.test.ts`: the boot's own gate probes.
#![allow(clippy::unwrap_used)]

use sb_app::core::gate_liveness::{
    GateProbe, probe_gate_liveness, probe_gate_liveness_on, summarize_gate_liveness,
};
use sb_log::runtime_paths;
use sb_unity::assets_local::model_catalog::DeviceCapability;

#[test]
fn every_probed_gate_fires_on_its_own_fixture_on_this_machine() {
    let probes = probe_gate_liveness(&runtime_paths::process_env()).unwrap();
    let dead: Vec<&GateProbe> = probes.iter().filter(|p| !p.ok).collect();
    assert_eq!(dead, Vec::<&GateProbe>::new());
    assert_eq!(probes.len(), 6);
    assert_eq!(
        summarize_gate_liveness(&probes).summary,
        "Gate liveness: 6/6 gates fire on their fixtures"
    );
}

#[test]
fn a_dead_gate_is_reported_with_its_reason() {
    let summary = summarize_gate_liveness(&[GateProbe {
        gate: "local model availability".to_owned(),
        ok: false,
        detail: "require is not defined".to_owned(),
    }]);
    assert_eq!(
        summary.summary,
        "Gate liveness: 0/1 gates fire on their fixtures"
    );
    assert_eq!(
        summary.dead,
        vec!["GATE DEAD: local model availability — require is not defined"]
    );
}

#[test]
fn survives_a_device_the_model_catalog_does_not_support_and_says_what_it_could_not_prove() {
    let device = DeviceCapability {
        total_ram_gb: 64.0,
        apple_silicon: false,
    };
    let probes = probe_gate_liveness_on(&runtime_paths::process_env(), device).unwrap();
    assert_eq!(summarize_gate_liveness(&probes).dead, Vec::<String>::new());
    let local = probes
        .iter()
        .find(|p| p.gate == "local model availability")
        .unwrap();
    assert!(
        local
            .detail
            .contains("catalog offers no text-to-image model on this device"),
        "{}",
        local.detail
    );
}
