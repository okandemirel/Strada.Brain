//! The runner's queued work: one inference at a time, and the draws and lifts themselves.

use std::cell::RefCell;

use sb_js::number::number_to_string;
use sb_js::{JsString, json, path};
use sb_log::get_logger_safe;
use sb_rt::{Task, start, yield_now};

use super::env::{env_for_repo, env_with_weights, venv_python};
use super::hf_cache::{revision_args, weights_revision_for};
use super::layout::{self, hf_snapshot_dir};
use super::validate::mesh_bytes_are_usable;
use super::{
    BatchJob, BatchOutcome, ImageOptions, LocalModelRunner, Outcome, RunnerError, SpawnImpl,
    SpawnOpts, SpawnOutput, cut, said,
};
use crate::assets_local::machine;
use crate::assets_local::model_catalog::LocalModelSpec;
use crate::fsx;

/// What the original's tests put over private methods of one runner.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Clone, Copy, Default)]
pub(super) struct StandIns {
    pub installed: bool,
    pub no_scripts: bool,
}

/// A promise chain: the last turn, if one was ever taken.
type Chain = RefCell<Option<Task<()>>>;

thread_local! {
    /// One inference at a time, process-wide: two pipelines on one GPU draw slower than one
    /// after the other.
    static INFERENCE: Chain = const { RefCell::new(None) };
    /// Dependency preflight and repair on their own queue, never the inference lock.
    static PREFLIGHT: Chain = const { RefCell::new(None) };
}

/// `turn = queue.then(run, run); queue = turn.catch(...); return turn;`
fn take_turn<T: Clone + 'static>(
    chain: &'static std::thread::LocalKey<Chain>,
    run: impl FnOnce() -> Task<T> + 'static,
) -> Task<T> {
    let before = chain.with_borrow(Clone::clone).unwrap_or_else(|| {
        let resolved = Task::pending();
        resolved.settle(());
        resolved
    });
    let turn = start(async move {
        before.await;
        let own = run();
        // A promise settled with another subscribes to it a microtask later.
        yield_now().await;
        own.await
    });
    let after = turn.clone();
    let next = start(async move {
        after.await;
    });
    chain.with_borrow_mut(|slot| *slot = Some(next));
    // The caller holds the promise of the async method, which follows the turn: the next turn
    // starts before the caller hears of this one.
    start(async move {
        yield_now().await;
        turn.await
    })
}

fn spawned(
    spawn: SpawnImpl,
    args: Vec<String>,
    options: SpawnOpts,
) -> impl FnOnce() -> Task<Result<SpawnOutput, RunnerError>> {
    move || spawn(venv_python(), args, options)
}

/// `run.stderr || run.stdout`.
pub(super) fn complaint(run: &SpawnOutput) -> &str {
    if run.stderr.is_empty() {
        &run.stdout
    } else {
        &run.stderr
    }
}

fn not_installed(spec: &LocalModelSpec) -> String {
    format!(
        "{} is not installed — run assets-local-setup first.",
        spec.label
    )
}

fn family(spec: &LocalModelSpec) -> &'static str {
    match spec.id.as_str() {
        "flux-schnell" => "flux",
        "sdxl" => "sdxl",
        _ => "sd15",
    }
}

/// `text.match(/^KEPT-BG .../gm)`: the lines of the driver that start with the word.
fn kept_lines(stdout: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in stdout.split(['\n', '\r', '\u{2028}', '\u{2029}']) {
        let Some(rest) = line.strip_prefix("KEPT-BG ") else {
            continue;
        };
        // `(.+?) coverage=`: the path is not empty, and ends at the first such text after it.
        let skipped = rest.chars().next().map_or(0, char::len_utf8);
        let Some(at) = rest.get(skipped..).and_then(|r| r.find(" coverage=")) else {
            continue;
        };
        out.push(rest.get(..skipped + at).unwrap_or_default().to_owned());
    }
    out
}

impl LocalModelRunner {
    /// text → PNG.
    pub fn text_to_image(
        &self,
        spec: LocalModelSpec,
        prompt: JsString,
        out_path: String,
        options: ImageOptions,
    ) -> Task<Result<Outcome, RunnerError>> {
        let runner = self.clone();
        start(async move { runner.draw(spec, prompt, out_path, options).await })
    }

    async fn draw(
        &self,
        spec: LocalModelSpec,
        prompt: JsString,
        out_path: String,
        options: ImageOptions,
    ) -> Result<Outcome, RunnerError> {
        if !self.is_model_installed(&spec.id) {
            return Ok(Outcome::failed(not_installed(&spec).as_str()));
        }
        let pinned = match weights_revision_for(&spec) {
            Ok(pinned) => pinned,
            Err(detail) => return Ok(Outcome::failed(detail.as_str())),
        };
        self.write_scripts()?;
        let negative = options.negative.unwrap_or_default();
        let remove = options.remove_background == Some(true);
        // One token each: argparse reads a separate value that begins with "-" as an option.
        let mut args = vec![
            path::join(&[&layout::scripts(), "txt2img.py"]),
            "--model".to_owned(),
            spec.weights_ref.clone(),
            "--family".to_owned(),
            family(&spec).to_owned(),
            format!("--prompt={}", prompt.to_string_lossy()),
            format!("--negative={}", negative.to_string_lossy()),
            "--out".to_owned(),
            out_path.clone(),
            "--steps".to_owned(),
            number_to_string(options.steps.unwrap_or(0.0)),
            "--size".to_owned(),
            number_to_string(options.size.unwrap_or(512.0)),
            "--rmbg".to_owned(),
            if remove { "1" } else { "0" }.to_owned(),
            "--seed".to_owned(),
            number_to_string(options.seed.unwrap_or(-1.0)),
        ];
        args.extend(revision_args(pinned.revision.as_deref()));
        let env = env_with_weights();
        if remove {
            // Before the inference lock.
            let (runner, env, progress) = (self.clone(), env.clone(), options.on_progress);
            let ready = take_turn(&PREFLIGHT, move || {
                runner.ensure_background_removal(Some(env), progress)
            })
            .await?;
            if let Err(detail) = ready {
                return Ok(Outcome::failed(detail));
            }
        }
        let options = SpawnOpts {
            timeout_ms: 1_200_000.0,
            env: Some(env),
        };
        let run = take_turn(&INFERENCE, spawned(self.spawn.clone(), args, options)).await?;
        if run.code != 0 || !fsx::exists(&out_path) {
            return Ok(Outcome::failed(said(
                "inference failed: ",
                &cut(complaint(&run), -400, None),
            )));
        }
        Ok(Outcome::done(if kept_lines_any(&run.stdout) {
            format!("{out_path} (background kept: the cut-out was empty)")
                .as_str()
                .into()
        } else {
            JsString::from(out_path.as_str())
        }))
    }

    /// Many prompts, one pipeline load. Each job is judged by its own file on disk afterwards.
    pub fn text_to_image_batch(
        &self,
        spec: LocalModelSpec,
        jobs: Vec<BatchJob>,
        options: ImageOptions,
    ) -> Task<Result<BatchOutcome, RunnerError>> {
        let runner = self.clone();
        start(async move { runner.draw_batch(spec, jobs, options).await })
    }

    async fn draw_batch(
        &self,
        spec: LocalModelSpec,
        jobs: Vec<BatchJob>,
        options: ImageOptions,
    ) -> Result<BatchOutcome, RunnerError> {
        let outs: Vec<String> = jobs.iter().map(|j| j.out.clone()).collect();
        let refused = |detail: JsString| BatchOutcome {
            detail,
            missing: outs.clone(),
            ..BatchOutcome::default()
        };
        if !self.is_model_installed(&spec.id) {
            return Ok(refused(not_installed(&spec).as_str().into()));
        }
        if jobs.is_empty() {
            return Ok(BatchOutcome {
                ok: true,
                detail: "no jobs".into(),
                ..BatchOutcome::default()
            });
        }
        let pinned = match weights_revision_for(&spec) {
            Ok(pinned) => pinned,
            Err(detail) => return Ok(refused(detail.as_str().into())),
        };
        self.write_scripts()?;
        // A unique name: two batches of one process and millisecond must not share a manifest.
        let jobs_path = path::join(&[
            &machine::tmpdir(),
            &format!(
                "strada-txt2img-{}-{}.json",
                std::process::id(),
                random_uuid()
            ),
        ]);
        let manifest: Vec<json::Value> = jobs
            .iter()
            .map(|j| {
                let mut job = json::Object::new();
                job.insert("prompt", json::Value::String(j.prompt.clone()));
                job.insert(
                    "negative",
                    json::Value::String(j.negative.clone().unwrap_or_default()),
                );
                job.insert("out", json::Value::from(j.out.as_str()));
                job.insert("seed", json::Value::Number(j.seed.unwrap_or(-1.0)));
                json::Value::Object(job)
            })
            .collect();
        let manifest =
            json::stringify(&json::Value::Array(manifest)).map_err(|e| RunnerError(e.message))?;
        fsx::write(&jobs_path, manifest.as_bytes())?;
        let outcome = self
            .draw_listed(
                &spec,
                &outs,
                &jobs_path,
                pinned.revision.as_deref(),
                options,
            )
            .await;
        let _ = fsx::rm_force(&jobs_path);
        outcome
    }

    async fn draw_listed(
        &self,
        spec: &LocalModelSpec,
        outs: &[String],
        jobs_path: &str,
        revision: Option<&str>,
        options: ImageOptions,
    ) -> Result<BatchOutcome, RunnerError> {
        let remove = options.remove_background == Some(true);
        let mut args = vec![
            path::join(&[&layout::scripts(), "txt2img.py"]),
            "--model".to_owned(),
            spec.weights_ref.clone(),
            "--family".to_owned(),
            family(spec).to_owned(),
            "--jobs".to_owned(),
            jobs_path.to_owned(),
            "--steps".to_owned(),
            number_to_string(options.steps.unwrap_or(0.0)),
            "--size".to_owned(),
            number_to_string(options.size.unwrap_or(512.0)),
            "--rmbg".to_owned(),
            if remove { "1" } else { "0" }.to_owned(),
        ];
        args.extend(revision_args(revision));
        // Only files this run produced count as written.
        let before: Vec<Option<f64>> = outs.iter().map(|o| fsx::modified(o)).collect();
        let env = env_with_weights();
        if remove {
            // Before the inference lock.
            let (runner, env, progress) = (self.clone(), env.clone(), options.on_progress);
            let ready = take_turn(&PREFLIGHT, move || {
                runner.ensure_background_removal(Some(env), progress)
            })
            .await?;
            if let Err(detail) = ready {
                return Ok(BatchOutcome {
                    detail,
                    missing: outs.to_vec(),
                    ..BatchOutcome::default()
                });
            }
        }
        // Budget scales with the batch.
        let options = SpawnOpts {
            timeout_ms: 3_600_000_f64.min(300_000.0 + 120_000.0 * outs.len() as f64),
            env: Some(env),
        };
        let run = take_turn(&INFERENCE, spawned(self.spawn.clone(), args, options)).await?;
        let produced = |o: &String| {
            let prior = outs
                .iter()
                .rposition(|own| own == o)
                .and_then(|at| before.get(at).copied().flatten());
            fsx::modified(o).is_some_and(|m| prior.is_none_or(|p| m != p))
        };
        let written: Vec<String> = outs.iter().filter(|o| produced(o)).cloned().collect();
        let missing: Vec<String> = outs.iter().filter(|o| !produced(o)).cloned().collect();
        let ok = run.code == 0 && missing.is_empty();
        let detail = if ok {
            format!("{} written", written.len()).as_str().into()
        } else {
            said(
                &format!("{} of {} written; ", written.len(), outs.len()),
                &cut(complaint(&run), -400, None),
            )
        };
        Ok(BatchOutcome {
            ok,
            detail,
            written,
            missing,
            kept_background: kept_lines(&run.stdout),
        })
    }

    /// image → OBJ mesh (TripoSR family).
    pub fn image_to_mesh(
        &self,
        spec: LocalModelSpec,
        image_path: String,
        out_path: String,
    ) -> Task<Result<Outcome, RunnerError>> {
        let runner = self.clone();
        start(async move { runner.lift(spec, image_path, out_path).await })
    }

    async fn lift(
        &self,
        spec: LocalModelSpec,
        image_path: String,
        out_path: String,
    ) -> Result<Outcome, RunnerError> {
        if !self.is_model_installed(&spec.id) {
            return Ok(Outcome::failed(not_installed(&spec).as_str()));
        }
        // TSR.from_pretrained takes no revision: a pinned one is loaded from its own snapshot
        // directory. With that gone there is nothing to load.
        let pinned = match weights_revision_for(&spec) {
            Ok(pinned) => pinned,
            Err(detail) => return Ok(Outcome::failed(detail.as_str())),
        };
        let weights = match pinned.revision {
            None => Some(spec.weights_ref.clone()),
            Some(_) => hf_snapshot_dir(&spec),
        };
        let Some(weights) = weights else {
            return Ok(Outcome::failed(
                format!(
                    "{}'s pinned weights snapshot is missing — run assets-local-setup first.",
                    spec.label
                )
                .as_str(),
            ));
        };
        self.write_scripts()?;
        // Into a staging path that keeps the extension, which is the format.
        let slash = out_path.rfind('/');
        let staged = match out_path.rfind('.') {
            Some(dot) if slash.is_none_or(|slash| dot > slash) => {
                let (stem, extension) = out_path.split_at(dot);
                format!("{stem}.staging{extension}")
            }
            _ => format!("{out_path}.staging"),
        };
        let _ = fsx::rm_force(&staged);
        let args = vec![
            path::join(&[&layout::scripts(), "img2mesh.py"]),
            "--weights".to_owned(),
            weights,
            "--image".to_owned(),
            image_path,
            "--out".to_owned(),
            staged.clone(),
        ];
        // The options are made when the turn comes.
        let (spawn, repo) = (self.spawn.clone(), spec.clone());
        let run = take_turn(&INFERENCE, move || {
            let env = if repo.install_method.as_deref() == Some("repo") {
                env_for_repo(&repo)
            } else {
                env_with_weights()
            };
            let options = SpawnOpts {
                timeout_ms: 1_200_000.0,
                env: Some(env),
            };
            spawn(venv_python(), args, options)
        })
        .await?;
        if run.code != 0 || !fsx::exists(&staged) {
            let _ = fsx::rm_force(&staged);
            return Ok(Outcome::failed(said(
                "inference failed: ",
                &cut(complaint(&run), -400, None),
            )));
        }
        // And it must be geometry.
        let bytes = fsx::read(&staged)?;
        if let Err(why) = mesh_bytes_are_usable(&out_path, &bytes) {
            let _ = fsx::rm_force(&staged);
            return Ok(Outcome::failed(
                format!("inference produced no usable geometry: {why}").as_str(),
            ));
        }
        sb_rt::common::rename::system_rename(&staged, &out_path)?;
        Ok(Outcome::done(out_path.as_str()))
    }

    pub(super) fn log_progress(line: &str) {
        let _ = get_logger_safe().info(format!("assets-local: {line}").as_str(), None);
    }
}

/// `/^KEPT-BG /m.test(stdout)`.
fn kept_lines_any(stdout: &str) -> bool {
    stdout
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .any(|line| line.starts_with("KEPT-BG "))
}

/// `randomUUID()`.
fn random_uuid() -> String {
    let mut bytes = [0_u8; 16];
    // Without a random source Node does not start.
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut out = String::with_capacity(36);
    for (at, byte) in bytes.iter().enumerate() {
        if matches!(at, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
