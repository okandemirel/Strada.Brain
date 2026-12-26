//! Creating the venv and installing a model into it.

use sb_js::{JsString, path};
use sb_log::get_logger_safe;
use sb_rt::{Task, start};

use super::env::{env_with_weights, venv_python};
use super::hf_cache::{Source, revision_args, served_weights_revision, weights_revision_for};
use super::layout;
use super::pinning::now_iso;
use super::queue::complaint;
use super::{
    LocalModelRunner, Outcome, Progress, RunnerError, SpawnImpl, SpawnOpts, SpawnOutput, cut, said,
};
use crate::assets_local::model_catalog::{LocalModelSpec, get_model_spec};
use crate::assets_local::weights_lock::{
    WEIGHTS_LOCK_FILE, WeightsPin, WeightsPinOrigin, is_commit_sha, record_weights_pin,
};
use crate::fsx;

type Step = Result<Outcome, RunnerError>;

fn progress(on_progress: &Progress, line: &str) {
    if let Some(heard) = on_progress {
        heard(line);
    }
}

fn short(sha: &str) -> String {
    cut(sha, 0, Some(12)).to_string_lossy()
}

fn mark_installed(spec: &LocalModelSpec) -> Result<(), RunnerError> {
    let marker = layout::under_root(&format!(".installed-{}", spec.id));
    fsx::write(&marker, format!("{}\n", now_iso()).as_bytes())?;
    Ok(())
}

impl LocalModelRunner {
    #[must_use]
    pub fn venv_ready(&self) -> bool {
        fsx::exists(&venv_python())
    }

    /// Can this model actually run right now? The venv, a marker with content, the install's
    /// own local artifacts and the weights on disk. An id that is not in the catalog is not
    /// installed.
    #[must_use]
    pub fn is_model_installed(&self, model_id: &str) -> bool {
        #[cfg(any(test, feature = "test-hooks"))]
        if self.stand_ins.installed {
            return true;
        }
        if !self.venv_ready() {
            return false;
        }
        let marker = layout::under_root(&format!(".installed-{model_id}"));
        if !std::fs::metadata(marker).is_ok_and(|found| found.len() > 0) {
            return false;
        }
        get_model_spec(model_id).is_some_and(|spec| {
            layout::install_artifacts_present(spec) && layout::model_weights_present(spec)
        })
    }

    /// Creates the venv and installs a model (idempotent). What a step throws is its answer.
    pub fn install(&self, spec: LocalModelSpec, on_progress: Progress) -> Task<Outcome> {
        let runner = self.clone();
        start(async move {
            runner
                .installing(&spec, &on_progress)
                .await
                .unwrap_or_else(|e| Outcome::failed(e.0.as_str()))
        })
    }

    fn run(
        &self,
        command: String,
        args: &[&str],
        timeout_ms: f64,
        env: &[(String, String)],
    ) -> Task<Result<SpawnOutput, RunnerError>> {
        let spawn: &SpawnImpl = &self.spawn;
        let args = args.iter().map(|a| (*a).to_owned()).collect();
        let env = Some(env.to_vec());
        spawn(command, args, SpawnOpts { timeout_ms, env })
    }

    async fn installing(&self, spec: &LocalModelSpec, on_progress: &Progress) -> Step {
        fsx::mkdirs(&layout::scripts())?;
        fsx::mkdirs(&layout::weights())?;
        self.write_scripts()?;
        self.forget_background_removal();

        if !self.venv_ready() {
            progress(on_progress, "creating venv…");
            let venv = layout::venv();
            let made = self
                .run(
                    "python3".to_owned(),
                    &["-m", "venv", &venv],
                    120_000.0,
                    &env_with_weights(),
                )
                .await?;
            if made.code != 0 {
                return Ok(Outcome::failed(said(
                    "venv creation failed: ",
                    &cut(&made.stderr, 0, Some(300)),
                )));
            }
        }

        let env = env_with_weights();
        let up = self
            .run(
                venv_python(),
                &["-m", "pip", "install", "--upgrade", "pip"],
                300_000.0,
                &env,
            )
            .await?;
        if up.code != 0 {
            return Ok(Outcome::failed(said(
                "pip upgrade failed: ",
                &cut(&up.stderr, 0, Some(300)),
            )));
        }

        if spec.install_method.as_deref() == Some("repo") {
            // `return await`, so what it throws is caught here.
            let runner = self.clone();
            let (spec, env, on_progress) = (spec.clone(), env, on_progress.clone());
            return start(async move { runner.install_from_repo(&spec, &env, &on_progress).await })
                .await;
        }

        progress(
            on_progress,
            &format!(
                "installing {} pip packages (this is the long step)…",
                spec.pip_packages.len()
            ),
        );
        let mut args = vec!["-m", "pip", "install"];
        args.extend(spec.pip_packages.iter().map(String::as_str));
        let install = self.run(venv_python(), &args, 1_800_000.0, &env).await?;
        if install.code != 0 {
            return Ok(Outcome::failed(said(
                "pip install failed: ",
                &cut(&install.stderr, -500, None),
            )));
        }

        let weights = self.fetched(spec, &env, on_progress).await?;
        if !weights.ok {
            return Ok(weights);
        }

        mark_installed(spec)?;
        Ok(Outcome::done(format!("{} installed.", spec.label).as_str()))
    }

    /// `await this.fetchWeights(...)`.
    async fn fetched(
        &self,
        spec: &LocalModelSpec,
        env: &[(String, String)],
        on_progress: &Progress,
    ) -> Step {
        let runner = self.clone();
        let (spec, env, on_progress) = (spec.clone(), env.to_vec(), on_progress.clone());
        start(async move { runner.fetch_weights(&spec, &env, &on_progress).await }).await
    }

    /// Clone-installs a repo-shipped model.
    async fn install_from_repo(
        &self,
        spec: &LocalModelSpec,
        env: &[(String, String)],
        on_progress: &Progress,
    ) -> Step {
        let repo = path::join(&[&layout::root_dir(), "src", &spec.id]);
        let url = spec.repo_url.as_deref().unwrap_or_default();
        let shown_url = spec.repo_url.as_deref().unwrap_or("undefined");
        if let Some(commit) = spec.repo_commit.as_deref().filter(|_| fsx::exists(&repo)) {
            // An existing tree is reused only as a finished checkout of the pin.
            let at = self
                .run(
                    "git".to_owned(),
                    &["-C", &repo, "rev-parse", "HEAD"],
                    60_000.0,
                    env,
                )
                .await?;
            // -1 is git that never answered: nothing measured, so nothing is deleted.
            if at.code == -1 {
                return Ok(Outcome::failed(said(
                    &format!("cannot check {repo} against the pinned commit: "),
                    &cut(&at.stderr, 0, Some(300)),
                )));
            }
            let head = if at.code == 0 {
                sb_js::trim(&at.stdout)
            } else {
                ""
            };
            if head != commit {
                let found = short(head);
                let found = if found.is_empty() {
                    "no commit"
                } else {
                    &found
                };
                progress(
                    on_progress,
                    &format!(
                        "discarding {repo}: at {found}, not the pinned {}",
                        short(commit)
                    ),
                );
                fsx::rm_recursive(&repo)?;
            }
        }
        match spec.repo_commit.as_deref() {
            Some(commit) if !fsx::exists(&repo) => {
                // The pinned commit, not whatever HEAD is today.
                progress(
                    on_progress,
                    &format!("fetching {shown_url} at {}…", short(commit)),
                );
                let runner = self.clone();
                let (url, commit, repo, env) = (
                    url.to_owned(),
                    commit.to_owned(),
                    repo.clone(),
                    env.to_vec(),
                );
                let pinned = start(async move {
                    runner
                        .checkout_pinned_repo(&url, &commit, &repo, &env)
                        .await
                })
                .await?;
                if !pinned.ok {
                    return Ok(pinned);
                }
            }
            _ if !fsx::exists(&repo) => {
                progress(on_progress, &format!("cloning {shown_url}…"));
                let clone = self
                    .run(
                        "git".to_owned(),
                        &["clone", "--depth", "1", url, &repo],
                        600_000.0,
                        env,
                    )
                    .await?;
                if clone.code != 0 {
                    return Ok(Outcome::failed(said(
                        "git clone failed: ",
                        &cut(&clone.stderr, 0, Some(300)),
                    )));
                }
            }
            _ => {}
        }
        let requirements = path::join(&[
            &repo,
            spec.repo_requirements
                .as_deref()
                .unwrap_or("requirements.txt"),
        ]);
        // TripoSR's requirements do not pin torch: install it first.
        let probe = self
            .run(venv_python(), &["-c", "import torch"], 30_000.0, env)
            .await?;
        if probe.code != 0 {
            progress(on_progress, "installing torch (the long step)…");
            let torch = self
                .run(
                    venv_python(),
                    &["-m", "pip", "install", "torch", "torchvision"],
                    1_800_000.0,
                    env,
                )
                .await?;
            if torch.code != 0 {
                return Ok(Outcome::failed(said(
                    "torch install failed: ",
                    &cut(&torch.stderr, -400, None),
                )));
            }
        }
        // Native deps that fail to build on modern Apple toolchains are swapped for
        // wheel-only equivalents.
        let compat = path::join(&[&repo, "requirements-compat.txt"]);
        if !fsx::exists(&compat) {
            let text = fsx::read_text(&requirements)?;
            let mut kept: Vec<&str> = text
                .split('\n')
                .filter(|line| {
                    let lower = sb_js::to_lower_case(line);
                    !["torchmcubes", "xatlas"]
                        .iter()
                        .any(|native| lower.contains(native))
                })
                .collect();
            kept.push("scikit-image");
            kept.push("onnxruntime"); // rembg's undeclared runtime dep
            fsx::write(&compat, kept.join("\n").as_bytes())?;
            self.apply_triposr_compat_patch(&repo)?;
        }
        progress(
            on_progress,
            "installing repo requirements (torch is the long step)…",
        );
        let install = self
            .run(
                venv_python(),
                &["-m", "pip", "install", "-r", &compat],
                1_800_000.0,
                env,
            )
            .await?;
        if install.code != 0 {
            return Ok(Outcome::failed(said(
                "repo requirements failed: ",
                &cut(&install.stderr, -500, None),
            )));
        }

        let weights = self.fetched(spec, env, on_progress).await?;
        if !weights.ok {
            return Ok(weights);
        }

        mark_installed(spec)?;
        Ok(Outcome::done(
            format!("{} installed (from source).", spec.label).as_str(),
        ))
    }

    /// Exactly one commit of a repo-shipped model, verified: a fetch that did not land on it
    /// leaves no source tree behind to be taken as installed.
    async fn checkout_pinned_repo(
        &self,
        url: &str,
        commit: &str,
        repo: &str,
        env: &[(String, String)],
    ) -> Step {
        let git = |args: &[&str], timeout: f64| self.run("git".to_owned(), args, timeout, env);
        let fail = |detail: JsString| {
            let _ = fsx::rm_recursive(repo);
            Ok(Outcome::failed(detail))
        };
        let steps: [(&str, Vec<&str>, f64); 3] = [
            ("git init", vec!["init", "-q", repo], 60_000.0),
            (
                "git fetch",
                vec!["-C", repo, "fetch", "--depth", "1", "-q", "--", url, commit],
                600_000.0,
            ),
            (
                "git checkout",
                vec!["-C", repo, "checkout", "-q", "--detach", "FETCH_HEAD"],
                60_000.0,
            ),
        ];
        for (what, args, timeout) in steps {
            let run = git(&args, timeout).await?;
            if run.code != 0 {
                return fail(said(
                    &format!("{what} failed: "),
                    &cut(&run.stderr, 0, Some(300)),
                ));
            }
        }
        let head = git(&["-C", repo, "rev-parse", "HEAD"], 60_000.0).await?;
        let head = sb_js::trim(&head.stdout);
        if head == commit {
            return Ok(Outcome::done(commit));
        }
        let found = short(head);
        let found = if found.is_empty() { "nothing" } else { &found };
        fail(
            format!(
                "the source checkout is at {found}, not the pinned {}",
                short(commit)
            )
            .as_str()
            .into(),
        )
    }

    /// Downloads the weights into the HF cache as part of the install.
    pub(super) async fn fetch_weights(
        &self,
        spec: &LocalModelSpec,
        env: &[(String, String)],
        on_progress: &Progress,
    ) -> Step {
        self.write_scripts()?;
        // A pinned model is fetched at its pin, never at "main"; an unreadable lock stops it.
        let pinned = match weights_revision_for(spec) {
            Ok(pinned) => pinned,
            Err(detail) => {
                return Ok(Outcome::failed(
                    format!("weights download refused: {detail}").as_str(),
                ));
            }
        };
        progress(
            on_progress,
            &format!(
                "downloading {} weights (~{} GB, resumable)…",
                spec.label,
                sb_js::number::number_to_string(spec.disk_gb)
            ),
        );
        let mut args = vec![
            path::join(&[&layout::scripts(), "fetch_weights.py"]),
            "--model".to_owned(),
            spec.weights_ref.clone(),
        ];
        if let Some(files) = spec.weight_files.as_ref().filter(|f| !f.is_empty()) {
            args.push("--files".to_owned());
            args.push(files.join(","));
        }
        args.extend(revision_args(pinned.revision.as_deref()));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let run = self.run(venv_python(), &args, 3_600_000.0, env).await?;
        if run.code != 0 {
            return Ok(Outcome::failed(said(
                "weights download failed: ",
                &cut(complaint(&run), -400, None),
            )));
        }
        let served = match served_weights_revision(&run.stdout) {
            Ok(served) => served,
            Err(detail) => {
                return Ok(Outcome::failed(
                    format!("weights download failed: {detail}").as_str(),
                ));
            }
        };
        if let (Some(wanted), Some(got)) = (pinned.revision.as_deref(), served.as_deref())
            && is_commit_sha(wanted)
            && got != wanted
        {
            return Ok(Outcome::failed(
                format!(
                    "weights download failed: the hub served {}, not the pinned {}",
                    short(got),
                    short(wanted)
                )
                .as_str(),
            ));
        }
        if pinned.source == Source::None {
            // Trust on first use.
            match served {
                None => {
                    let line = format!(
                        "assets-local: the {} weights download reported no commit; they stay \
                         unpinned until the next install",
                        spec.id
                    );
                    let _ = get_logger_safe().warn(line.as_str(), None);
                }
                Some(revision) => {
                    let pin = WeightsPin {
                        weights_ref: spec.weights_ref.as_str().into(),
                        revision: revision.clone(),
                        recorded_at: now_iso().as_str().into(),
                        origin: Some(WeightsPinOrigin::Download),
                    };
                    record_weights_pin(&layout::weights_lock(), &spec.id, &pin, false)
                        .map_err(|e| RunnerError(e.to_string()))?;
                    let line = format!(
                        "pinned {} weights ({}) to commit {revision} in {WEIGHTS_LOCK_FILE}",
                        spec.id, spec.weights_ref
                    );
                    progress(on_progress, &line);
                    Self::log_progress(&line);
                }
            }
        }
        Ok(Outcome::done(
            format!("{} weights cached.", spec.label).as_str(),
        ))
    }
}
