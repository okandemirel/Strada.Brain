//! `model-catalog.ts`: the menu of open-weights models a user can install, gated by what their
//! device can run. The procedural generators stay the always-works floor.

use std::sync::LazyLock;

use super::machine;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalModelKind {
    ImageTo3d,
    TextToImage,
}

impl LocalModelKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ImageTo3d => "image-to-3d",
            Self::TextToImage => "text-to-image",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalModelSpec {
    pub id: String,
    pub kind: LocalModelKind,
    pub label: String,
    /// One-line "what it's good at" for the setup menu.
    pub blurb: String,
    /// SPDX-style license tag shown to the user.
    pub license: String,
    /// Minimum free RAM (GB) measured to load and run without swapping.
    pub min_ram_gb: f64,
    /// Disk the venv packages and weights take (GB, informational).
    pub disk_gb: f64,
    /// pip requirements installed into the model venv.
    pub pip_packages: Vec<String>,
    /// `"repo"`: the model ships as a source repo, not a pip package.
    pub install_method: Option<String>,
    pub repo_url: Option<String>,
    /// The commit of `repo_url` the runner checks out. Absent = HEAD.
    pub repo_commit: Option<String>,
    /// Path to the requirements file inside the cloned repo.
    pub repo_requirements: Option<String>,
    /// HF repo the runner pulls weights from at install time.
    pub weights_ref: String,
    /// Relative speed on Apple Silicon (menu hint).
    pub speed_hint: String,
    /// The weight files the inference driver loads by name. Absent = a diffusers pipeline
    /// folder, fetched whole.
    pub weight_files: Option<Vec<String>>,
    /// The cache ref whose snapshot the driver loads; wins over the recorded pin.
    pub weights_revision: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeviceCapability {
    pub total_ram_gb: f64,
    /// Apple Silicon (MPS), the local-inference path this catalog targets.
    pub apple_silicon: bool,
}

#[must_use]
pub fn probe_device() -> DeviceCapability {
    DeviceCapability {
        total_ram_gb: sb_js::number::round(machine::total_memory() / 1_073_741_824.0),
        apple_silicon: machine::platform() == "darwin" && std::env::consts::ARCH == "aarch64",
    }
}

/// What every text-to-image install needs so `--rmbg` (the sprite default) can run: rembg cuts
/// the subject out, onnxruntime is its undeclared runtime dependency.
pub const BACKGROUND_REMOVAL_PACKAGES: [&str; 2] = ["rembg", "onnxruntime"];

fn owned(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn diffusers(extra: &[&str]) -> Vec<String> {
    let mut list = vec![
        "torch",
        "diffusers",
        "transformers",
        "accelerate",
        "safetensors",
    ];
    list.extend_from_slice(extra);
    list.extend(BACKGROUND_REMOVAL_PACKAGES);
    owned(&list)
}

#[allow(clippy::too_many_arguments)] // one row of the table
fn image_model(
    id: &str,
    label: &str,
    blurb: &str,
    license: &str,
    min_ram_gb: f64,
    disk_gb: f64,
    pip_packages: Vec<String>,
    weights_ref: &str,
    speed_hint: &str,
) -> LocalModelSpec {
    LocalModelSpec {
        id: id.to_owned(),
        kind: LocalModelKind::TextToImage,
        label: label.to_owned(),
        blurb: blurb.to_owned(),
        license: license.to_owned(),
        min_ram_gb,
        disk_gb,
        pip_packages,
        install_method: None,
        repo_url: None,
        repo_commit: None,
        repo_requirements: None,
        weights_ref: weights_ref.to_owned(),
        speed_hint: speed_hint.to_owned(),
        weight_files: None,
        weights_revision: None,
    }
}

pub static LOCAL_MODEL_CATALOG: LazyLock<Vec<LocalModelSpec>> = LazyLock::new(|| {
    vec![
        // ---- 3D (image → mesh) ----
        LocalModelSpec {
            id: "triposr".to_owned(),
            kind: LocalModelKind::ImageTo3d,
            label: "TripoSR — image to 3D mesh".to_owned(),
            blurb: "Seconds per mesh from a single image; the casual-prop workhorse.".to_owned(),
            license: "MIT".to_owned(),
            min_ram_gb: 8.0,
            disk_gb: 5.0,
            pip_packages: Vec::new(),
            weights_ref: "stabilityai/TripoSR".to_owned(),
            // Exactly what img2mesh.py asks TSR.from_pretrained for.
            weight_files: Some(owned(&["config.yaml", "model.ckpt"])),
            speed_hint: "fast".to_owned(),
            install_method: Some("repo".to_owned()),
            repo_url: Some("https://github.com/VAST-AI-Research/TripoSR.git".to_owned()),
            repo_commit: Some("107cefdc244c39106fa830359024f6a2f1c78871".to_owned()),
            repo_requirements: Some("requirements.txt".to_owned()),
            weights_revision: None,
        },
        // ---- 2D (text → image) ----
        image_model(
            "sd15",
            "Stable Diffusion 1.5 — light sprite/art generator",
            "Fast on small machines; the widest choice of community fine-tunes and LoRAs.",
            "OpenRAIL",
            8.0,
            6.0,
            diffusers(&[]),
            "stable-diffusion-v1-5/stable-diffusion-v1-5",
            "fast",
        ),
        image_model(
            "sdxl",
            "SDXL 1.0 — sharper 2D art",
            "Cleaner shapes and color than SD1.5, about 3× the cost per image.",
            "OpenRAIL++",
            12.0,
            9.0,
            diffusers(&[]),
            "stabilityai/stable-diffusion-xl-base-1.0",
            "medium",
        ),
        image_model(
            "flux-schnell",
            "FLUX.1 schnell — best free 2D quality",
            "Apache-2.0 flagship; the best license-clean art you can run locally.",
            "Apache-2.0",
            24.0,
            24.0,
            diffusers(&["sentencepiece"]),
            "black-forest-labs/FLUX.1-schnell",
            "slow",
        ),
    ]
});

#[must_use]
pub fn get_model_spec(id: &str) -> Option<&'static LocalModelSpec> {
    LOCAL_MODEL_CATALOG.iter().find(|m| m.id == id)
}

/// What this device may install: every model whose RAM bar clears, smallest first. Off Apple
/// Silicon the menu is empty.
#[must_use]
pub fn supported_models(device: DeviceCapability) -> Vec<&'static LocalModelSpec> {
    if !device.apple_silicon {
        return Vec::new();
    }
    let mut list: Vec<&LocalModelSpec> = LOCAL_MODEL_CATALOG
        .iter()
        .filter(|m| device.total_ram_gb >= m.min_ram_gb)
        .collect();
    list.sort_by(|a, b| a.min_ram_gb.total_cmp(&b.min_ram_gb));
    list
}

/// The catalog annotated for the setup menu.
#[must_use]
pub fn catalog_for_device(device: DeviceCapability) -> Vec<(&'static LocalModelSpec, bool)> {
    let supported = supported_models(device);
    LOCAL_MODEL_CATALOG
        .iter()
        .map(|m| (m, supported.iter().any(|s| s.id == m.id)))
        .collect()
}

/// Default picks per kind: the smallest supported model of that kind.
#[must_use]
pub fn default_model_for(
    kind: LocalModelKind,
    device: DeviceCapability,
) -> Option<&'static LocalModelSpec> {
    supported_models(device)
        .into_iter()
        .find(|m| m.kind == kind)
}

/// The model a generation tool actually runs for a kind: the first supported model of that kind
/// that `is_installed` reports installed, else the smallest supported one.
#[must_use]
pub fn installed_model_for(
    kind: LocalModelKind,
    is_installed: impl Fn(&str) -> bool,
    device: DeviceCapability,
) -> Option<&'static LocalModelSpec> {
    let candidates: Vec<_> = supported_models(device)
        .into_iter()
        .filter(|m| m.kind == kind)
        .collect();
    candidates
        .iter()
        .find(|m| is_installed(&m.id))
        .or_else(|| candidates.first())
        .copied()
}
