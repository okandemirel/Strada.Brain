//! `src/core/backup-roots.ts`: the cases of `backup-script.test.ts` and of
//! `entry-guard-symlink.test.ts` that are about the resolver.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;

use sb_app::core::backup_roots::{resolve_backup_roots, run_backup_roots_cli};
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;

/// A built install and a Strada home beside it, the memory root holding one database.
struct World {
    folder: TempDir,
}

impl World {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        let world = World { folder };
        for dir in ["install/dist/core", "home", "memory"] {
            fs::create_dir_all(world.at(dir)).unwrap();
        }
        fs::write(
            world.at("install/package.json"),
            "{\"name\":\"strada-brain\"}",
        )
        .unwrap();
        fs::write(world.at("memory/memory.db"), "live").unwrap();
        world
    }

    fn at(&self, name: &str) -> String {
        sb_js::path::join(&[&self.folder.path(), name])
    }

    fn module_dir(&self) -> String {
        self.at("install/dist/core")
    }

    fn env(&self, given: &[(&str, String)]) -> Env {
        let mut env = Env::new();
        env.insert("HOME".to_owned(), self.folder.path());
        env.insert("STRADA_HOME".to_owned(), self.at("home"));
        env.insert("STRADA_SOURCE_CHECKOUT".to_owned(), "false".to_owned());
        env.insert("MEMORY_DB_PATH".to_owned(), self.at("memory"));
        for (name, value) in given {
            if value.is_empty() {
                env.remove(*name);
            } else {
                env.insert((*name).to_owned(), value.clone());
            }
        }
        env
    }

    fn cli(&self, argv: &[String], env: Env) -> (u8, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_backup_roots_cli(
            argv,
            env,
            &self.module_dir(),
            &self.folder.path(),
            &mut out,
            &mut err,
        );
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }
}

#[test]
fn fails_when_the_memory_root_does_not_exist() {
    let world = World::new();
    let env = world.env(&[("MEMORY_DB_PATH", world.at("no-memory"))]);
    let error = resolve_backup_roots(&env, &world.module_dir(), "/").unwrap_err();
    assert_eq!(
        error,
        format!(
            "Memory root not found at {} (resolved from the config root {}; MEMORY_DB_PATH or STRADA_HOME moves it)",
            world.at("no-memory"),
            world.at("home")
        )
    );
}

#[test]
fn fails_when_the_memory_root_holds_no_database() {
    let world = World::new();
    fs::remove_file(world.at("memory/memory.db")).unwrap();
    fs::write(world.at("memory/chunks.json"), "[]").unwrap();
    let (code, out, err) = world.cli(&[], world.env(&[]));
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(
        err.starts_with("No database under the memory root "),
        "{err}"
    );
}

#[test]
fn reads_memory_db_path_from_the_config_roots_dotenv() {
    let world = World::new();
    fs::write(
        world.at("home/.env"),
        format!("MEMORY_DB_PATH={}\n", world.at("memory")),
    )
    .unwrap();
    let env = world.env(&[("MEMORY_DB_PATH", String::new())]);
    let (code, out, err) = world.cli(&[], env);
    assert_eq!(
        (code, out, err.as_str()),
        (
            0,
            format!(
                "memory-root={}\nstrada-home={}\n",
                world.at("memory"),
                world.at("home")
            ),
            ""
        )
    );
}

#[test]
fn resolves_a_relative_memory_db_path_against_the_config_root() {
    let world = World::new();
    fs::create_dir_all(world.at("home/state")).unwrap();
    fs::write(world.at("home/state/tasks.db"), "live").unwrap();
    let env = world.env(&[("MEMORY_DB_PATH", "state".to_owned())]);
    let roots = resolve_backup_roots(&env, &world.module_dir(), "/").unwrap();
    assert_eq!(roots.memory_root, world.at("home/state"));
}

#[test]
fn takes_strada_home_from_a_source_checkouts_dotenv_for_both_roots() {
    let world = World::new();
    for dir in ["install/.git", "install/src", "named/.strada-memory"] {
        fs::create_dir_all(world.at(dir)).unwrap();
    }
    fs::write(world.at("named/.strada-memory/memory.db"), "live").unwrap();
    fs::write(
        world.at("install/.env"),
        format!("STRADA_HOME={}\n", world.at("named")),
    )
    .unwrap();
    let mut env = world.env(&[
        ("STRADA_HOME", String::new()),
        ("MEMORY_DB_PATH", String::new()),
    ]);
    env.remove("STRADA_SOURCE_CHECKOUT");
    let (code, out, err) = world.cli(&[], env);
    assert_eq!(err, "");
    assert_eq!(
        (code, out),
        (
            0,
            format!(
                "memory-root={}\nstrada-home={}\n",
                world.at("named/.strada-memory"),
                world.at("named")
            )
        )
    );
}

#[test]
fn an_argument_gets_the_usage_line() {
    let world = World::new();
    let (code, out, err) = world.cli(&["--help".to_owned()], world.env(&[]));
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (
            2,
            "",
            "usage: backup-roots (takes no arguments; reads the runtime's environment)\n"
        )
    );
}
