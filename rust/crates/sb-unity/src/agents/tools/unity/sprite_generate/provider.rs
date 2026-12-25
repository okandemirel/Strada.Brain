//! Which local runner and model the tool draws with: the seams, and what is really there.

use std::rc::Rc;

use sb_js::JsString;
use sb_rt::Task;

use crate::assets_local::local_model_runner::{
    BatchJob, BatchOutcome, ImageOptions, LocalModelRunner, Outcome, RunnerError,
};
use crate::assets_local::model_catalog::{
    DeviceCapability, LocalModelKind, LocalModelSpec, installed_model_for, probe_device,
};

/// Which local model kinds exist on this machine.
pub type LocalAvailability = Rc<dyn Fn(LocalModelKind) -> bool>;

/// Which model spec a kind, and an optional explicit id, resolves to.
pub type SpecFor = Rc<dyn Fn(LocalModelKind, Option<&str>) -> Option<LocalModelSpec>>;

/// The runner surface the tools touch.
pub trait LocalRunnerLike {
    fn is_model_installed(&self, model_id: &str) -> bool;

    fn text_to_image(
        &self,
        spec: LocalModelSpec,
        prompt: JsString,
        out_path: String,
        options: ImageOptions,
    ) -> Task<Result<Outcome, RunnerError>>;

    fn image_to_mesh(
        &self,
        spec: LocalModelSpec,
        image_path: String,
        out_path: String,
    ) -> Task<Result<Outcome, RunnerError>>;

    /// One pipeline load for many sprites; `None` for a runner without it, and then the batch
    /// is drawn one by one.
    fn text_to_image_batch(
        &self,
        _spec: &LocalModelSpec,
        _jobs: &[BatchJob],
        _options: &ImageOptions,
    ) -> Option<Task<Result<BatchOutcome, RunnerError>>> {
        None
    }
}

impl LocalRunnerLike for LocalModelRunner {
    fn is_model_installed(&self, model_id: &str) -> bool {
        LocalModelRunner::is_model_installed(self, model_id)
    }

    fn text_to_image(
        &self,
        spec: LocalModelSpec,
        prompt: JsString,
        out_path: String,
        options: ImageOptions,
    ) -> Task<Result<Outcome, RunnerError>> {
        LocalModelRunner::text_to_image(self, spec, prompt, out_path, options)
    }

    fn image_to_mesh(
        &self,
        spec: LocalModelSpec,
        image_path: String,
        out_path: String,
    ) -> Task<Result<Outcome, RunnerError>> {
        LocalModelRunner::image_to_mesh(self, spec, image_path, out_path)
    }

    fn text_to_image_batch(
        &self,
        spec: &LocalModelSpec,
        jobs: &[BatchJob],
        options: &ImageOptions,
    ) -> Option<Task<Result<BatchOutcome, RunnerError>>> {
        Some(LocalModelRunner::text_to_image_batch(
            self,
            spec.clone(),
            jobs.to_vec(),
            options.clone(),
        ))
    }
}

#[derive(Clone)]
pub struct GeneratorOptions {
    pub local_available: LocalAvailability,
    pub runner: Option<Rc<dyn LocalRunnerLike>>,
    pub spec_for: Option<SpecFor>,
    /// The device the catalog is gated by; `None` is the one probed here.
    pub device: Option<DeviceCapability>,
}

impl Default for GeneratorOptions {
    fn default() -> Self {
        GeneratorOptions {
            local_available: real_local_availability(None),
            runner: None,
            spec_for: None,
            device: None,
        }
    }
}

/// The probe and the venv check run at call time; any installed supported model counts.
#[must_use]
pub fn real_local_availability(device: Option<DeviceCapability>) -> LocalAvailability {
    Rc::new(move |kind| {
        let runner = LocalModelRunner::default();
        let device = device.unwrap_or_else(probe_device);
        installed_model_for(kind, |id| runner.is_model_installed(id), device)
            .is_some_and(|spec| runner.is_model_installed(&spec.id))
    })
}
