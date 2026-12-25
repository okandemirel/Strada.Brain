//! A local model that is "installed" and refuses to draw or lift.

use std::rc::Rc;

use sb_js::JsString;
use sb_rt::Task;
use sb_unity::agents::tools::unity::mesh_generate::MeshGenerateTool;
use sb_unity::agents::tools::unity::sprite_generate::{GeneratorOptions, LocalRunnerLike};
use sb_unity::assets_local::local_model_runner::{
    BatchJob, BatchOutcome, ImageOptions, Outcome, RunnerError,
};
use sb_unity::assets_local::model_catalog::LocalModelSpec;

use super::uni3_common::ready;

pub struct Refusing;

fn refused() -> Task<Result<Outcome, RunnerError>> {
    ready(Ok(Outcome {
        ok: false,
        detail: "stub: model refused".into(),
    }))
}

impl LocalRunnerLike for Refusing {
    fn is_model_installed(&self, _id: &str) -> bool {
        true
    }

    fn text_to_image(
        &self,
        _spec: LocalModelSpec,
        _prompt: JsString,
        _out: String,
        _options: ImageOptions,
    ) -> Task<Result<Outcome, RunnerError>> {
        refused()
    }

    fn image_to_mesh(
        &self,
        _spec: LocalModelSpec,
        _image: String,
        _out: String,
    ) -> Task<Result<Outcome, RunnerError>> {
        refused()
    }

    fn text_to_image_batch(
        &self,
        _spec: &LocalModelSpec,
        _jobs: &[BatchJob],
        _options: &ImageOptions,
    ) -> Option<Task<Result<BatchOutcome, RunnerError>>> {
        None
    }
}

pub fn options(available: bool, runner: Option<Rc<dyn LocalRunnerLike>>) -> GeneratorOptions {
    GeneratorOptions {
        local_available: Rc::new(move |_| available),
        runner,
        spec_for: None,
        device: None,
    }
}

/// `new MeshGenerateTool({ localAvailable: () => false })`.
#[allow(dead_code)]
pub fn procedural_mesh() -> MeshGenerateTool {
    MeshGenerateTool::new(options(false, None))
}
