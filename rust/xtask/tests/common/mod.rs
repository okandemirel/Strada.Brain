//! Invented repositories for the gates' tests.

#![allow(dead_code, clippy::unwrap_used)]

use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use sb_replay::TempDir;
use xtask::support::{Ctx, Env, dispatch};

/// The repository the tests are built in: its scripts, tests and node_modules.
pub fn repository() -> PathBuf {
    xtask::support::repository_root()
}

const GIT_IDENTITY: [(&str, &str); 6] = [
    ("GIT_AUTHOR_NAME", "fixture"),
    ("GIT_AUTHOR_EMAIL", "fixture@example.invalid"),
    ("GIT_AUTHOR_DATE", "2026-11-04T00:00:00Z"),
    ("GIT_COMMITTER_NAME", "fixture"),
    ("GIT_COMMITTER_EMAIL", "fixture@example.invalid"),
    ("GIT_COMMITTER_DATE", "2026-11-04T00:00:00Z"),
];

/// A repository under a fresh directory, with `bin/` first on PATH and a home of its own.
pub struct World {
    pub base: PathBuf,
    pub root: PathBuf,
    pub env: Env,
    _temp: TempDir,
}

/// What one command said.
#[derive(Debug)]
pub struct Said {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl World {
    pub fn new() -> World {
        let temp = TempDir::new().unwrap();
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let root = base.join("repo");
        let bin = base.join("bin");
        for dir in [&root, &bin, &base.join("tmp")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let mut path = bin.into_os_string();
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap());
        let mut env: Env = GIT_IDENTITY
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect();
        env.insert("PATH".into(), path);
        env.insert("HOME".into(), base.clone().into_os_string());
        env.insert("TMPDIR".into(), base.join("tmp").into_os_string());
        env.insert("LOG".into(), base.join("calls.log").into_os_string());
        World {
            base,
            root,
            env,
            _temp: temp,
        }
    }

    /// A path of a step: `bin/…` lies beside the repository.
    pub fn path(&self, rel: &str) -> PathBuf {
        if rel.starts_with("bin/") {
            self.base.join(rel)
        } else {
            self.root.join(rel)
        }
    }

    pub fn write(&self, rel: &str, content: &str) {
        let file = self.path(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    }

    /// A file with a modification time, in seconds.
    pub fn write_at(&self, rel: &str, content: &str, mtime: u64) {
        self.write(rel, content);
        self.touch(rel, mtime);
    }

    pub fn touch(&self, rel: &str, mtime: u64) {
        File::options()
            .write(true)
            .open(self.path(rel))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(mtime))
            .unwrap();
    }

    pub fn executable(&self, rel: &str, content: &str) {
        self.write(rel, content);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(self.path(rel), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
    }

    pub fn git(&self, args: &[&str]) -> String {
        let run = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .env_clear()
            .envs(&self.env)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        String::from_utf8_lossy(&run.stdout).trim().to_owned()
    }

    pub fn init(&self) {
        if !self.root.join(".git").exists() {
            self.git(&["init", "-q", "-b", "main"]);
        }
    }

    /// Writes (or, for `None`, removes) the files and commits them; the new sha.
    pub fn commit(&self, files: &[(&str, Option<&str>)], message: &str) -> String {
        self.init();
        for (file, content) in files {
            match content {
                Some(content) => self.write(file, content),
                None => std::fs::remove_file(self.path(file)).unwrap(),
            }
        }
        for (file, _) in files {
            self.git(&["add", "-A", "--", file]);
        }
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn link_modules(&self) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            repository().join("node_modules"),
            self.root.join("node_modules"),
        )
        .unwrap();
    }

    /// A command through the library, with this repository as the tool's own.
    pub fn run_in(&self, dir: &str, args: &[&str], extra: &[(&str, &str)]) -> Said {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut env = self.env.clone();
        for (k, v) in extra {
            env.insert((*k).into(), (*v).into());
        }
        let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        let status = dispatch(
            &mut Ctx {
                root: self.root.clone(),
                cwd: if dir.is_empty() {
                    self.root.clone()
                } else {
                    self.root.join(dir)
                },
                env,
                out: &mut out,
                err: &mut err,
            },
            &args,
        );
        Said {
            status,
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
        }
    }

    pub fn run(&self, args: &[&str]) -> Said {
        self.run_in("", args, &[])
    }

    /// The built program, started in the repository.
    pub fn binary(&self, args: &[&str]) -> Said {
        self.binary_with(args, &[])
    }

    pub fn binary_with(&self, args: &[&str], extra: &[(&str, &str)]) -> Said {
        let mut env = self.env.clone();
        env.extend(extra.iter().map(|(k, v)| ((*k).into(), (*v).into())));
        binary(&self.root, &env, args)
    }

    /// What the fakes on PATH noted, and forgets it.
    pub fn calls(&self) -> String {
        let log = self.base.join("calls.log");
        let calls = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(log);
        calls
    }

    /// Paths and durations out of what a command said.
    pub fn mask(&self, said: &str) -> String {
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let said = said
            .replace(&text(&self.base.join("tmp")), "<tmp>")
            .replace(&text(&self.root), "<root>")
            .replace(&text(&self.base), "<base>");
        let mut fresh = xtask::support::re(r"(strada-vitest-batches-)\w+", "g");
        let said = sb_js::jsre::replace(
            &xtask::support::units(&said),
            &mut fresh,
            &xtask::support::units("$1<fresh>"),
        );
        let said = xtask::support::text(&said);
        let mut seconds = xtask::support::re(r"\b\d+s\b", "g");
        let said = sb_js::jsre::replace(
            &xtask::support::units(&said),
            &mut seconds,
            &xtask::support::units("<n>s"),
        );
        let mut padding = xtask::support::re(r" +<n>s", "g");
        let said = sb_js::jsre::replace(&said, &mut padding, &xtask::support::units(" <n>s"));
        xtask::support::text(&said)
    }
}

pub fn binary(cwd: &Path, env: &Env, args: &[&str]) -> Said {
    let run = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .output()
        .unwrap();
    Said {
        status: run.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&run.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&run.stderr).into_owned(),
    }
}

/// A shell program on PATH that notes its arguments.
pub fn fake(world: &World, name: &str, body: &str) {
    world.executable(
        &format!("bin/{name}"),
        &format!("#!/bin/sh\necho \"{name} $*\" >> \"$LOG\"\n{body}\n"),
    );
}
