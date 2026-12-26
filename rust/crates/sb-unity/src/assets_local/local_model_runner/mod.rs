//! `local-model-runner.ts`: one isolated Python venv for all open-weights models, driven over
//! subprocess.
//!
//! Layout under `~/.strada/assets-local/`:
//!   `venv/`               one shared venv (torch is the heavy shared dep)
//!   `scripts/`            the inference drivers this runner writes
//!   `weights/`            `HF_HOME` cache for downloaded model weights
//!   `.installed-<model>`  marker per successfully installed model (the marker alone is not the
//!                         installed check, see [`LocalModelRunner::is_model_installed`])
//!   `models.lock.json`    the weights commit each model was first downloaded at
//!
//! Everything is optional: with nothing installed the generation tools fall back to their
//! procedural providers.

mod background_removal;
mod drivers;
mod env;
mod hf_cache;
mod installer;
mod layout;
mod pinning;
mod process_tree;
mod queue;
mod validate;

use std::rc::Rc;

use sb_js::JsString;
use sb_rt::Task;

pub use drivers::{FETCH_WEIGHTS_SCRIPT, IMG2MESH_SCRIPT, TXT2IMG_SCRIPT};
pub use env::{model_subprocess_env, venv_identity};
pub use hf_cache::served_weights_revision;
pub use layout::{hf_weights_dir, model_weights_present};
pub use pinning::{AdoptionOutcome, WeightsAdoption, adopt_downloaded_weights};
pub use process_tree::{default_spawn, spawn_on};
pub use validate::mesh_bytes_are_usable;

/// The import the txt2img driver performs under `--rmbg`; probed with the same names.
pub const RMBG_IMPORT_PROBE: &str = "import rembg, onnxruntime";
/// Bound on the in-place rembg/onnxruntime repair: past it the answer is "unavailable", not a
/// hung sprint.
pub const RMBG_REPAIR_TIMEOUT_MS: f64 = 600_000.0;

/// What a spawn, or a step of the runner, threw.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct RunnerError(pub String);

impl From<sb_rt::common::rename::FsError> for RunnerError {
    fn from(error: sb_rt::common::rename::FsError) -> Self {
        RunnerError(error.message)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpawnOpts {
    pub timeout_ms: f64,
    /// `None`: what [`model_subprocess_env`] makes of this process's.
    pub env: Option<Vec<(String, String)>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpawnOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// `SpawnImpl`: the command, its arguments and the options; the task is its promise.
pub type SpawnImpl =
    Rc<dyn Fn(String, Vec<String>, SpawnOpts) -> Task<Result<SpawnOutput, RunnerError>>>;

pub type Progress = Option<Rc<dyn Fn(&str)>>;

/// `{ ok, detail }`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub ok: bool,
    pub detail: JsString,
}

impl Outcome {
    pub(crate) fn failed(detail: impl Into<JsString>) -> Outcome {
        Outcome {
            ok: false,
            detail: detail.into(),
        }
    }

    pub(crate) fn done(detail: impl Into<JsString>) -> Outcome {
        Outcome {
            ok: true,
            detail: detail.into(),
        }
    }
}

#[derive(Clone, Default)]
pub struct ImageOptions {
    pub negative: Option<JsString>,
    pub size: Option<f64>,
    pub steps: Option<f64>,
    pub remove_background: Option<bool>,
    pub seed: Option<f64>,
    pub on_progress: Progress,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BatchJob {
    pub prompt: JsString,
    pub out: String,
    pub negative: Option<JsString>,
    pub seed: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchOutcome {
    pub ok: bool,
    pub detail: JsString,
    pub written: Vec<String>,
    pub missing: Vec<String>,
    pub kept_background: Vec<String>,
}

#[derive(Clone)]
pub struct LocalModelRunner {
    spawn: SpawnImpl,
    #[cfg(any(test, feature = "test-hooks"))]
    stand_ins: queue::StandIns,
}

impl Default for LocalModelRunner {
    fn default() -> Self {
        LocalModelRunner::new(default_spawn())
    }
}

/// `text.slice(start, end)`.
pub(crate) fn cut(text: &str, start: i64, end: Option<i64>) -> JsString {
    JsString::from(text).slice(start, end)
}

/// `prefix` followed by `tail`.
pub(crate) fn said(prefix: &str, tail: &JsString) -> JsString {
    let mut out = JsString::from(prefix);
    out.push(tail);
    out
}

impl LocalModelRunner {
    /// `new LocalModelRunner(spawn)`.
    #[must_use]
    pub fn new(spawn: SpawnImpl) -> LocalModelRunner {
        LocalModelRunner {
            spawn,
            #[cfg(any(test, feature = "test-hooks"))]
            stand_ins: queue::StandIns::default(),
        }
    }

    /// The weights half of `install` on its own, for the live check against the real hub
    /// (`scripts/ci/live-verify-weights.mjs` reaches the two private methods by name).
    ///
    /// # Errors
    ///
    /// What a step of the fetch threw.
    pub async fn fetch_weights_only(
        &self,
        spec: &crate::assets_local::model_catalog::LocalModelSpec,
        on_progress: &Progress,
    ) -> Result<Outcome, RunnerError> {
        self.fetch_weights(spec, &env::env_with_weights(), on_progress)
            .await
    }

    /// For tests: every model is installed and no script is written, as the original's tests
    /// put their own `isModelInstalled` and `writeScripts` over a runner's.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn stand_in(&mut self, installed: bool, no_scripts: bool) {
        self.stand_ins = queue::StandIns {
            installed,
            no_scripts,
        };
    }

    /// For tests: `writeScripts`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn write_scripts_now(&self) -> Result<(), RunnerError> {
        self.write_scripts()
    }
}
