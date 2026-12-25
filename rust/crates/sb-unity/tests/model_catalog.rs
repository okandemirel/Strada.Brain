//! `assets-local/model-catalog.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_unity::assets_local::model_catalog::{
    DeviceCapability, LOCAL_MODEL_CATALOG, LocalModelKind, LocalModelSpec, default_model_for,
    get_model_spec, supported_models,
};

const MAC_16: DeviceCapability = DeviceCapability {
    total_ram_gb: 16.0,
    apple_silicon: true,
};
const MAC_32: DeviceCapability = DeviceCapability {
    total_ram_gb: 32.0,
    apple_silicon: true,
};
const LINUX: DeviceCapability = DeviceCapability {
    total_ram_gb: 64.0,
    apple_silicon: false,
};

fn ids(device: DeviceCapability) -> Vec<&'static str> {
    supported_models(device)
        .iter()
        .map(|m| m.id.as_str())
        .collect()
}

#[test]
fn offers_triposr_sd15_and_sdxl_on_a_16gb_mac() {
    let ids = ids(MAC_16);
    for id in ["triposr", "sd15", "sdxl"] {
        assert!(ids.contains(&id), "{id}");
    }
    for id in ["trellis", "hunyuan3d", "flux-schnell"] {
        assert!(!ids.contains(&id), "{id}");
    }
}

#[test]
fn blocks_cuda_only_models_on_a_32gb_mac_but_offers_flux() {
    let ids = ids(MAC_32);
    assert!(ids.contains(&"flux-schnell"));
    assert!(!ids.contains(&"trellis"));
    assert!(!ids.contains(&"hunyuan3d"));
}

#[test]
fn offers_nothing_off_apple_silicon() {
    assert!(supported_models(LINUX).is_empty());
}

#[test]
fn picks_the_smallest_supported_model_per_kind_as_default() {
    let pick = |kind, device| default_model_for(kind, device).map(|m| m.id.as_str());
    assert_eq!(pick(LocalModelKind::ImageTo3d, MAC_16), Some("triposr"));
    assert_eq!(pick(LocalModelKind::TextToImage, MAC_16), Some("sd15"));
    assert_eq!(pick(LocalModelKind::TextToImage, MAC_32), Some("sd15"));
}

#[test]
fn sdxl_turbo_is_absent_for_its_non_commercial_license() {
    assert!(get_model_spec("sdxl-turbo").is_none());
    for m in LOCAL_MODEL_CATALOG.iter() {
        assert!(!m.license.contains("Non-Commercial"), "{}", m.id);
    }
}

#[test]
fn keeps_every_entry_license_clean() {
    let allowed = ["MIT", "Apache-2.0", "OpenRAIL", "OpenRAIL++"];
    for m in LOCAL_MODEL_CATALOG.iter() {
        assert!(
            allowed.contains(&m.license.as_str()),
            "{} license {}",
            m.id,
            m.license
        );
    }
}

#[test]
fn carries_no_cuda_gated_row_and_no_requires_cuda_flag() {
    for m in LOCAL_MODEL_CATALOG.iter() {
        // Without `..`: a device flag added to the row's type stops this compiling.
        let LocalModelSpec {
            id: _,
            kind: _,
            label: _,
            blurb: _,
            license: _,
            min_ram_gb: _,
            disk_gb: _,
            pip_packages: _,
            install_method: _,
            repo_url: _,
            repo_commit: _,
            repo_requirements: _,
            weights_ref: _,
            speed_hint: _,
            weight_files: _,
            weights_revision: _,
        } = m;
    }
    assert!(get_model_spec("trellis").is_none());
    assert!(get_model_spec("hunyuan3d").is_none());
}

#[test]
fn every_row_is_offerable_on_some_real_device() {
    let offered = ids(DeviceCapability {
        total_ram_gb: 1024.0,
        apple_silicon: true,
    });
    for m in LOCAL_MODEL_CATALOG.iter() {
        assert!(
            offered.contains(&m.id.as_str()),
            "{} can never be offered",
            m.id
        );
    }
}

#[test]
fn every_row_names_a_weights_repo_and_a_kind_the_runner_can_drive() {
    for m in LOCAL_MODEL_CATALOG.iter() {
        assert!(["image-to-3d", "text-to-image"].contains(&m.kind.as_str()));
        let parts: Vec<&str> = m.weights_ref.split('/').collect();
        assert!(
            parts.len() == 2 && parts.iter().all(|p| !p.is_empty()),
            "{}",
            m.weights_ref
        );
    }
}
