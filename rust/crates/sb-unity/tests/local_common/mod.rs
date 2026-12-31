//! A throwaway install root and stood-in spawns for the local model runner's tests. Nothing here
//! runs a program.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use sb_rt::Task;
use sb_unity::assets_local::local_model_runner::{
    LocalModelRunner, RunnerError, SpawnImpl, SpawnOpts, SpawnOutput, hf_weights_dir,
};
use sb_unity::assets_local::model_catalog::{LocalModelSpec, get_model_spec};
use sb_unity::assets_local::test_hooks::set_env;

/// A temporary folder, removed with everything in it.
pub struct Dir(pub String);

impl Dir {
    pub fn new(tag: &str) -> Dir {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path: PathBuf = std::env::temp_dir().join(format!(
            "{tag}-{}-{}-{nanos}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Dir(path.to_str().unwrap().to_owned())
    }

    pub fn path(&self, rel: &str) -> String {
        join(&self.0, rel)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `join(dir, rel)` as the product writes it: with `\\` on Windows.
pub fn join(dir: &str, rel: &str) -> String {
    let joined = format!("{dir}/{rel}");
    if cfg!(windows) {
        joined.replace('/', "\\")
    } else {
        joined
    }
}

pub fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

pub fn put(path: &str, body: &[u8]) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

pub fn text(path: &str) -> String {
    std::fs::read_to_string(path).unwrap()
}

pub fn remove_all(path: &str) {
    let _ = std::fs::remove_dir_all(path);
}

pub fn names(dir: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

/// `utimesSync(path, at, at)`.
pub fn touch(path: &str, at: SystemTime) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(at).unwrap();
}

pub fn later(seconds: u64) -> SystemTime {
    SystemTime::now() + Duration::from_secs(seconds)
}

/// The environment every test runs under: its own install root and home, and nothing of this
/// process but `PATH`.
pub fn environment(root: &str, home: &str, more: &[(&str, &str)]) {
    let mut vars = vec![
        ("STRADA_ASSETS_LOCAL_ROOT".to_owned(), root.to_owned()),
        ("HOME".to_owned(), home.to_owned()),
        ("USERPROFILE".to_owned(), home.to_owned()),
        (
            "TMPDIR".to_owned(),
            std::env::temp_dir().to_str().unwrap().to_owned(),
        ),
    ];
    // Node asks `TEMP` for the temporary folder on Windows, `TMPDIR` elsewhere.
    if cfg!(windows) {
        let temp = std::env::temp_dir().to_str().unwrap().to_owned();
        vars.push(("TEMP".to_owned(), temp));
    }
    if let Ok(path) = std::env::var("PATH") {
        vars.push(("PATH".to_owned(), path));
    }
    vars.extend(more.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    set_env(Some(vars));
}

/// An install root and a home of this test's own, in force on this thread.
pub struct World {
    pub dir: Dir,
    pub home: Dir,
}

impl World {
    pub fn new() -> World {
        let world = World {
            dir: Dir::new("lmr-root"),
            home: Dir::new("lmr-home"),
        };
        environment(&world.dir.0, &world.home.0, &[]);
        world
    }

    pub fn root(&self) -> &str {
        &self.dir.0
    }

    pub fn path(&self, rel: &str) -> String {
        self.dir.path(rel)
    }

    pub fn marker(&self, id: &str) -> String {
        self.path(&format!(".installed-{id}"))
    }

    pub fn venv(&self) {
        put(&self.path("venv/bin/python3"), b"#!/bin/sh\n");
    }

    pub fn repo_source(&self, id: &str) {
        put(&self.path(&format!("src/{id}/tsr/system.py")), b"# TSR\n");
    }

    pub fn lock_path(&self) -> String {
        self.path("models.lock.json")
    }
}

pub fn spec(id: &str) -> LocalModelSpec {
    get_model_spec(id).unwrap().clone()
}

/// The files the readiness check of this model wants.
pub fn weight_files(spec: &LocalModelSpec) -> Vec<String> {
    spec.weight_files
        .clone()
        .unwrap_or_else(|| vec!["unet/diffusion_pytorch_model.safetensors".to_owned()])
}

/// A file inside the HF cache directory of this model's weights repo.
pub fn weight_file(id: &str, rel: &str, body: &str) {
    put(
        &join(&hf_weights_dir(&spec(id).weights_ref), rel),
        body.as_bytes(),
    );
}

/// What a complete install of this model looks like on disk.
pub fn fully_install(world: &World, id: &str) {
    world.venv();
    put(&world.marker(id), b"2026-09-17\n");
    let spec = spec(id);
    if spec.install_method.as_deref() == Some("repo") {
        world.repo_source(id);
    }
    for f in weight_files(&spec) {
        weight_file(id, &format!("snapshots/rev1/{f}"), "weight-bytes");
    }
}

#[derive(Clone, Debug)]
pub struct Call {
    pub cmd: String,
    pub args: Vec<String>,
    pub env: Option<Vec<(String, String)>>,
}

impl Call {
    pub fn has(&self, arg: &str) -> bool {
        self.args.iter().any(|a| a == arg)
    }

    pub fn runs(&self, script: &str) -> bool {
        self.args.iter().any(|a| a.ends_with(script))
    }

    pub fn var(&self, name: &str) -> Option<&str> {
        self.env
            .as_ref()?
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

pub type Calls = Rc<RefCell<Vec<Call>>>;

/// The argument after `flag`.
pub fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

pub fn said(code: i32, stdout: &str, stderr: &str) -> SpawnOutput {
    SpawnOutput {
        code,
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
    }
}

pub fn settled(out: SpawnOutput) -> Task<Result<SpawnOutput, RunnerError>> {
    let task = Task::pending();
    task.settle(Ok(out));
    task
}

/// A spawn that answers at once with what `answer` says.
pub fn answering(
    answer: impl Fn(&str, &[String], &SpawnOpts) -> SpawnOutput + 'static,
) -> SpawnImpl {
    Rc::new(move |cmd, args, opts| settled(answer(&cmd, &args, &opts)))
}

/// [`answering`], keeping every call.
pub fn recording(answer: impl Fn(&str, &[String]) -> SpawnOutput + 'static) -> (SpawnImpl, Calls) {
    let calls: Calls = Rc::default();
    let seen = calls.clone();
    let spawn = answering(move |cmd, args, opts| {
        seen.borrow_mut().push(Call {
            cmd: cmd.to_owned(),
            args: args.to_vec(),
            env: opts.env.clone(),
        });
        answer(cmd, args)
    });
    (spawn, calls)
}

pub fn spawn_ok() -> (SpawnImpl, Calls) {
    recording(|_, _| said(0, "ok", ""))
}

pub fn spawn_fail(code: i32, stderr: &'static str) -> SpawnImpl {
    answering(move |_, _, _| said(code, "", stderr))
}

pub fn ok_runner() -> LocalModelRunner {
    LocalModelRunner::new(spawn_ok().0)
}

/// A runner whose models all read as installed, and that writes no script.
pub fn standing_in(spawn: SpawnImpl) -> LocalModelRunner {
    let mut runner = LocalModelRunner::new(spawn);
    runner.stand_in(true, true);
    runner
}

/// Runs a test's async body on the spine's runtime.
pub fn run<T: Clone + 'static>(body: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(body).unwrap()
}
