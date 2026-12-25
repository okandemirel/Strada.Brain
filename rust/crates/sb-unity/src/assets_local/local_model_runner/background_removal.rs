//! `rembg` in the venv: measured, or repaired in place, or refused by name.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_js::JsString;
use sb_rt::{Task, start};

use super::env::{env_with_weights, venv_identity, venv_python};
use super::layout;
use super::{
    LocalModelRunner, Progress, RMBG_IMPORT_PROBE, RMBG_REPAIR_TIMEOUT_MS, RunnerError, SpawnOpts,
    SpawnOutput, cut,
};
use crate::assets_local::model_catalog::BACKGROUND_REMOVAL_PACKAGES;
use crate::fsx;

/// Ready, or why background removal is unavailable.
type Ready = Result<(), JsString>;

thread_local! {
    /// A repair that failed is not retried on the next call: by venv path, bound to the venv's
    /// identity, so a rebuilt venv is tried afresh.
    static FAILED_REPAIRS: RefCell<HashMap<String, (String, JsString)>> = RefCell::default();
}

impl LocalModelRunner {
    /// The venv can run `--rmbg`, or the reason it cannot.
    pub fn ensure_background_removal(
        &self,
        env: Option<Vec<(String, String)>>,
        on_progress: Progress,
    ) -> Task<Result<Ready, RunnerError>> {
        let env = env.unwrap_or_else(env_with_weights);
        let runner = self.clone();
        start(async move { runner.ensure(env, on_progress).await })
    }

    async fn ensure(
        &self,
        env: Vec<(String, String)>,
        on_progress: Progress,
    ) -> Result<Ready, RunnerError> {
        let identity = venv_identity();
        if !identity.is_empty() && read_rmbg_marker() == identity {
            return Ok(Ok(()));
        }
        let venv = layout::venv();
        let remembered = FAILED_REPAIRS.with_borrow(|failed| failed.get(&venv).cloned());
        if let Some((of, mut detail)) = remembered
            && of == venv_identity()
        {
            detail.push_str(
                " (repair already attempted for this venv; not retried until it is reinstalled)",
            );
            return Ok(Err(detail));
        }
        let progress = |line: &str| {
            if let Some(heard) = &on_progress {
                heard(line);
            }
            Self::log_progress(line);
        };
        let probe = || {
            (self.spawn)(
                venv_python(),
                vec!["-c".to_owned(), RMBG_IMPORT_PROBE.to_owned()],
                SpawnOpts {
                    timeout_ms: 120_000.0,
                    env: Some(env.clone()),
                },
            )
        };
        let packages = BACKGROUND_REMOVAL_PACKAGES.join("/");
        progress(&format!(
            "checking the venv for {packages} (background removal)…"
        ));
        let mut check: SpawnOutput = probe().await?;
        if check.code != 0 {
            progress(&format!(
                "installing {} into the venv (bounded to {} min)…",
                BACKGROUND_REMOVAL_PACKAGES.join(" "),
                sb_js::number::number_to_string(sb_js::number::round(
                    RMBG_REPAIR_TIMEOUT_MS / 60_000.0
                ))
            ));
            let mut args = vec!["-m".to_owned(), "pip".to_owned(), "install".to_owned()];
            args.extend(BACKGROUND_REMOVAL_PACKAGES.map(str::to_owned));
            let options = SpawnOpts {
                timeout_ms: RMBG_REPAIR_TIMEOUT_MS,
                env: Some(env.clone()),
            };
            let install = (self.spawn)(venv_python(), args, options).await?;
            check = if install.code == 0 {
                probe().await?
            } else {
                install
            };
            if check.code != 0 {
                let tail = cut(super::queue::complaint(&check), -300, None);
                let tail = JsString::from_units(sb_js::trim_units(tail.units()).to_vec());
                let mut detail = JsString::from(
                    format!(
                        "background removal unavailable — the venv cannot import {packages} and \
                         installing them failed ("
                    )
                    .as_str(),
                );
                if tail.is_empty() {
                    detail.push_str("no output");
                } else {
                    detail.push(&tail);
                }
                detail.push_str(
                    "). Reinstall the model with `strada assets-local-setup --model <id>`, or \
                     pass keepBackground: true.",
                );
                let entry = (venv_identity(), detail.clone());
                FAILED_REPAIRS.with_borrow_mut(|failed| failed.insert(venv.clone(), entry));
                return Ok(Err(detail));
            }
        }
        // The marker is a cache.
        let _ = fsx::write(
            &layout::rmbg_ready(),
            format!("{}\n", venv_identity()).as_bytes(),
        );
        Ok(Ok(()))
    }

    /// `install` is about to create or change the venv: what was measured on the old one no
    /// longer applies.
    pub(super) fn forget_background_removal(&self) {
        let _ = fsx::rm_force(&layout::rmbg_ready());
        FAILED_REPAIRS.with_borrow_mut(|failed| failed.remove(&layout::venv()));
    }
}

fn read_rmbg_marker() -> String {
    fsx::read_text(&layout::rmbg_ready())
        .map(|text| sb_js::trim(&text).to_owned())
        .unwrap_or_default()
}
