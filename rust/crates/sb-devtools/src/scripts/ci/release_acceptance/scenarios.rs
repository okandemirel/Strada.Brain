//! The three scenarios and the runner.

use std::fs;

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::runtime_paths::Env;

use super::machinery::{self, Ran, RunOptions, ScenarioRun, assert};
use super::previous::{
    PreviousOptions, PreviousRelease, compare_versions, npm_pack_spec, resolve_previous_release,
};
use super::report::{
    ACCEPTANCE_SCENARIOS, Scenario, ScenarioResult, State, exit_code_for_acceptance,
    format_acceptance_report, parse_acceptance_args, summarize_acceptance,
};
use crate::scripts::support;

/// What the runner is given: the checkout it belongs to and the programs it drives.
pub struct Tools {
    pub env: Env,
    pub repo_root: String,
    pub cwd: String,
    /// The `strada` binary.
    pub binary: String,
    /// The command of the boot smoke: a program and its first arguments.
    pub boot_smoke: Vec<String>,
}

/// The `ctx` of a run.
pub struct Context<'a> {
    pub tools: &'a Tools,
    pub root: String,
    pub tarball: Option<String>,
    pub pack_failure: Option<String>,
    pub port: f64,
    pub boot_timeout_s: f64,
    pub previous_release: Option<String>,
    /// What overrides the options of the search for a previous release.
    pub previous_options: Option<PreviousOverrides<'a>>,
}

/// The options a caller replaces.
pub struct PreviousOverrides<'a> {
    pub env: &'a Env,
    pub fixture_dir: String,
    pub pack_spec: &'a dyn Fn(&str, &str) -> Result<super::PackedRelease, String>,
}

impl Tools {
    fn run(&self, command: &str, args: &[&str], cwd: &str, timeout_ms: f64) -> Result<Ran, String> {
        machinery::run(
            command,
            args,
            &RunOptions {
                cwd,
                env: &self.env,
                timeout_ms,
            },
        )
    }

    fn node(&self) -> String {
        support::node_program(&self.env)
    }

    /// The `strada` of an installed file set: a copy of the binary under its root.
    fn installed_binary(install_root: &str) -> String {
        sb_js::path::join(&[install_root, "rust-bin", "strada"])
    }

    fn install_binary(&self, install_root: &str) -> Result<(), String> {
        let into = Self::installed_binary(install_root);
        machinery::make_dirs(&sb_js::path::dirname(&into))?;
        let _ = fs::remove_file(&into);
        fs::copy(&self.binary, &into)
            .map(|_| ())
            .map_err(|e| support::fs_error(&e, "copyfile", &self.binary))
    }

    /// One boot check for every scenario.
    fn boot_smoke(
        &self,
        install_root: &str,
        home: &str,
        port: f64,
        timeout_s: f64,
    ) -> Result<Ran, String> {
        let text = sb_js::number::number_to_string;
        let mut env = self.env.clone();
        for (name, value) in [
            ("BOOT_SMOKE_ENTRY", Self::installed_binary(install_root)),
            ("BOOT_SMOKE_INSTALL_ROOT", install_root.to_owned()),
            ("BOOT_SMOKE_HOME", home.to_owned()),
            ("BOOT_SMOKE_PORT", text(port)),
            ("BOOT_SMOKE_TIMEOUT_S", text(timeout_s)),
        ] {
            env.insert(name.to_owned(), value);
        }
        let (program, first) = self
            .boot_smoke
            .split_first()
            .ok_or_else(|| "no boot smoke command".to_owned())?;
        let args: Vec<&str> = first.iter().map(String::as_str).collect();
        machinery::run(
            program,
            &args,
            &RunOptions {
                cwd: &self.repo_root,
                env: &env,
                timeout_ms: (timeout_s + 90.0) * 1000.0,
            },
        )
    }

    /// The `boot smoke` step of a scenario.
    fn booted(
        &self,
        install_root: &str,
        home: &str,
        port: f64,
        timeout_s: f64,
    ) -> Result<Option<String>, String> {
        let result = self.boot_smoke(install_root, home, port, timeout_s)?;
        assert(result.code == Some(0), || {
            format!(
                "boot smoke exited {}: {}",
                result.code_text(),
                result.tail(1200)
            )
        })?;
        Ok(result.last_line())
    }

    fn pack_published_file_set(&self, root: &str) -> Result<String, String> {
        let dest = sb_js::path::join(&[root, "pack"]);
        machinery::make_dirs(&dest)?;
        // `--ignore-scripts` skips prepack: the run tests the `dist/` that was built.
        let packed = self.run(
            "npm",
            &["pack", "--ignore-scripts", "--pack-destination", &dest],
            &self.repo_root,
            300_000.0,
        )?;
        assert(packed.code == Some(0), || {
            format!("npm pack failed: {}", packed.tail(800))
        })?;
        let tarballs: Vec<String> = machinery::read_dir(&dest)?
            .into_iter()
            .filter(|n| n.ends_with(".tgz"))
            .collect();
        match tarballs.as_slice() {
            [only] => Ok(sb_js::path::join(&[&dest, only])),
            _ => Err(format!(
                "expected one tarball in {dest}, found {}",
                tarballs.len()
            )),
        }
    }

    fn link_modules(&self, install_root: &str) -> Result<(), String> {
        let modules = sb_js::path::join(&[install_root, "node_modules"]);
        if !support::exists(&modules) {
            let ours = sb_js::path::join(&[&self.repo_root, "node_modules"]);
            machinery::symlink(&ours, &modules)?;
        }
        Ok(())
    }

    /// Extracts the tarball into `<into>/package` and links this checkout's dependencies.
    fn install_packed(&self, tarball: &str, into: &str) -> Result<String, String> {
        machinery::make_dirs(into)?;
        machinery::tar(&self.env, &self.cwd, &["-xzf", tarball, "-C", into])?;
        let install_root = sb_js::path::join(&[into, "package"]);
        assert(support::exists(&install_root), || {
            format!("tarball did not contain package/: {tarball}")
        })?;
        self.link_modules(&install_root)?;
        self.install_binary(&install_root)?;
        Ok(install_root)
    }

    /// Extracts or copies a release file set, a tarball or a directory.
    fn install_release(&self, source: &str, into: &str) -> Result<String, String> {
        let kind = fs::metadata(source).map_err(|e| support::fs_error(&e, "stat", source))?;
        if !kind.is_dir() {
            return self.install_packed(source, into);
        }
        machinery::make_dirs(into)?;
        let install_root = sb_js::path::join(&[into, "package"]);
        machinery::copy_tree(source, &install_root, 0)?;
        self.link_modules(&install_root)?;
        self.install_binary(&install_root)?;
        Ok(install_root)
    }
}

fn scenario(id: &str) -> Result<Scenario, String> {
    ACCEPTANCE_SCENARIOS
        .iter()
        .find(|s| s.id == id)
        .copied()
        .ok_or_else(|| format!("no scenario {id}"))
}

fn version_of(install_root: &str) -> Result<Value, String> {
    let pkg = sb_js::path::join(&[install_root, "package.json"]);
    machinery::property(&machinery::read_json(&pkg)?, "version")
}

/// `a === b` of two values read from JSON.
fn same(a: &Value, b: &Value) -> bool {
    !matches!(a, Value::Array(_) | Value::Object(_)) && a == b
}

/// `JSON.stringify` of a text.
fn quoted(units: Vec<u16>) -> String {
    sb_js::json::stringify(&Value::String(JsString::from_units(units))).unwrap_or_default()
}

fn no_tarball(ctx: &Context) -> String {
    ctx.pack_failure
        .clone()
        .unwrap_or_else(|| "the published file set could not be packed".to_owned())
}

fn scenario_clean_install(ctx: &Context) -> Result<ScenarioResult, String> {
    let mut runner = ScenarioRun::new(scenario("clean-install")?);
    let Some(tarball) = ctx.tarball.as_deref() else {
        return Ok(runner.not_run(no_tarball(ctx)));
    };
    let tools = ctx.tools;
    let install_root = sb_js::path::join(&[&ctx.root, "clean", "package"]);
    let home = sb_js::path::join(&[&ctx.root, "clean-home"]);

    if !runner.step("extract the packed file set into an empty root", || {
        machinery::make_dirs(&home)?;
        let root = tools.install_packed(tarball, &sb_js::path::join(&[&ctx.root, "clean"]))?;
        assert(root == install_root, || {
            format!("unexpected install root {root}")
        })?;
        Ok(Some(install_root.clone()))
    }) {
        return Ok(runner.failed());
    }

    let mut packed_version = Value::Undefined;
    if !runner.step(
        "published file set carries the CLI and the web dashboard",
        || {
            let entry = sb_js::path::join(&[&install_root, "dist", "index.js"]);
            let dashboard = sb_js::path::join(&[
                &install_root,
                "dist",
                "channels",
                "web",
                "static",
                "index.html",
            ]);
            for file in [&entry, &dashboard] {
                assert(support::exists(file), || {
                    format!("{file} is not in the published file set")
                })?;
            }
            let pkg = machinery::read_json(&sb_js::path::join(&[&install_root, "package.json"]))?;
            let bin = machinery::property(&pkg, "bin")?;
            let strada = bin.get("strada").cloned().unwrap_or(Value::Undefined);
            assert(machinery::truthy(&strada), || {
                "package.json declares no `strada` bin".to_owned()
            })?;
            packed_version = machinery::property(&pkg, "version")?;
            Ok(Some(format!(
                "v{}, bin strada -> {}",
                machinery::shown(&packed_version),
                machinery::shown(&strada)
            )))
        },
    ) {
        return Ok(runner.failed());
    }

    if !runner.step("the installed CLI reports its version", || {
        let binary = Tools::installed_binary(&install_root);
        let result = tools.run(&binary, &["--version"], &install_root, 120_000.0)?;
        assert(result.code == Some(0), || {
            format!(
                "--version exited {}: {}",
                result.code_text(),
                result.tail(400)
            )
        })?;
        let version = machinery::shown(&packed_version);
        assert(result.output.contains(&version), || {
            let head: Vec<u16> = sb_js::trim(&result.output)
                .encode_utf16()
                .take(200)
                .collect();
            format!("--version printed {}, expected {version}", quoted(head))
        })?;
        Ok(sb_js::trim(&result.output)
            .split('\n')
            .next_back()
            .map(str::to_owned))
    }) {
        return Ok(runner.failed());
    }

    if !runner.step(
        "it boots against a fresh home and shuts down cleanly",
        || tools.booted(&install_root, &home, ctx.port, ctx.boot_timeout_s),
    ) {
        return Ok(runner.failed());
    }

    runner.unmeasured(
        "dependency resolution from the npm registry",
        "node_modules was symlinked from this checkout, so `npm install strada-brain` was not exercised".to_owned(),
    );
    Ok(runner.proven())
}

/// `readdirSync(dir).filter((name) => name.endsWith(".db")).sort()`.
fn databases(dir: &str) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = machinery::read_dir(dir)?
        .into_iter()
        .filter(|n| n.ends_with(".db"))
        .collect();
    names.sort_by(|a, b| sb_js::cmp16(a, b));
    Ok(names)
}

fn open(file: &str, readonly: bool) -> Result<sb_sqlite::Connection, String> {
    let opened = if readonly {
        sb_sqlite::open_existing_database(file, true)
    } else {
        sb_sqlite::open_database(file)
    };
    opened.map_err(|e| e.message().to_owned())
}

fn db_error(e: sb_sqlite::DbError) -> String {
    e.message().to_owned()
}

fn integrity_check(file: &str) -> Result<(), String> {
    let db = open(file, true)?;
    let rows = sb_sqlite::pragma(&db, "integrity_check").map_err(db_error)?;
    let verdict = rows
        .first()
        .and_then(|row| row.get("integrity_check"))
        .cloned()
        .unwrap_or(Value::Undefined);
    let name = sb_js::path::basename(file);
    assert(verdict == Value::from("ok"), || {
        format!("{name} integrity_check: {}", machinery::shown(&verdict))
    })
}

/// The upgrade: a real previous release is installed and booted, this release is laid over it,
/// and it boots against the same home with its databases intact.
pub fn scenario_upgrade(ctx: &Context) -> Result<ScenarioResult, String> {
    let mut runner = ScenarioRun::new(scenario("upgrade")?);
    let Some(tarball) = ctx.tarball.as_deref() else {
        return Ok(runner.not_run(no_tarball(ctx)));
    };
    let tools = ctx.tools;
    let install_root = sb_js::path::join(&[&ctx.root, "upgrade", "package"]);
    let home = sb_js::path::join(&[&ctx.root, "upgrade-home"]);
    let memory_root = sb_js::path::join(&[&home, ".strada", "memory"]);
    let newer = version_of(&tools.repo_root)?;
    let newer_text = machinery::shown(&newer);

    // The older half of an upgrade must be older code, resolved before anything is installed.
    let npm = |spec: &str, dest: &str| npm_pack_spec(&tools.env, &tools.repo_root, spec, dest);
    let overrides = ctx.previous_options.as_ref();
    let previous = resolve_previous_release(
        &PreviousOptions {
            current_version: newer,
            explicit_path: ctx.previous_release.clone().filter(|p| !p.is_empty()),
            env: overrides.map_or(&tools.env, |o| o.env),
            fixture_dir: overrides.map_or_else(
                || {
                    sb_js::path::join(&[
                        &tools.repo_root,
                        "tests",
                        "fixtures",
                        "release-acceptance",
                    ])
                },
                |o| o.fixture_dir.clone(),
            ),
            download_dir: Some(sb_js::path::join(&[&ctx.root, "previous-release"])),
            pack_spec: overrides.map_or(&npm, |o| o.pack_spec),
        },
        &tools.cwd,
    )?;
    let (source, older, provenance) = match previous {
        PreviousRelease::Unavailable { reason, .. } => return Ok(runner.not_run(reason)),
        PreviousRelease::Available {
            source,
            version,
            provenance,
            ..
        } => (source, version, provenance),
    };
    let older_text = machinery::shown(&older);

    if !runner.step(
        &format!("install the previous release {older_text} (real older code)"),
        || {
            machinery::make_dirs(&home)?;
            let root =
                tools.install_release(&source, &sb_js::path::join(&[&ctx.root, "upgrade"]))?;
            assert(root == install_root, || {
                format!("unexpected install root {root}")
            })?;
            let installed = version_of(&install_root)?;
            let text = machinery::shown(&installed);
            assert(same(&installed, &older), || {
                format!(
                    "the installed file set reports {text}, but {source} declared {older_text}"
                )
            })?;
            assert(compare_versions(&text, &newer_text) < 0, || {
                format!(
                    "{text} is not older than the release under test ({newer_text}) — the upgrade would prove nothing"
                )
            })?;
            Ok(Some(format!(
                "{text} from {provenance} (the release under test is {newer_text})"
            )))
        },
    ) {
        return Ok(runner.failed());
    }

    if !runner.step(
        &format!("the older install ({older_text}) boots and writes its home"),
        || tools.booted(&install_root, &home, ctx.port + 2.0, ctx.boot_timeout_s),
    ) {
        return Ok(runner.failed());
    }

    let before = if support::exists(&memory_root) {
        databases(&memory_root)?
    } else {
        Vec::new()
    };
    let Some(first) = before.first() else {
        // Nothing to carry across is not "the upgrade preserved state".
        return Ok(runner.not_run(format!(
            "the older install created no databases under {memory_root}, so there is no state whose survival an upgrade could prove"
        )));
    };

    let chosen = if before.iter().any(|n| n == "memory.db") {
        "memory.db"
    } else {
        first
    };
    let sentinel = sb_js::path::join(&[&memory_root, chosen]);
    let note = format!("written by {older_text}");
    if !runner.step("plant a sentinel row in the older install's database", || {
        let db = open(&sentinel, false)?;
        sb_sqlite::exec(
            &db,
            "CREATE TABLE IF NOT EXISTS strada_acceptance_sentinel (id INTEGER PRIMARY KEY, note TEXT)",
        )
        .map_err(db_error)?;
        sb_sqlite::run(
            &db,
            "INSERT INTO strada_acceptance_sentinel (id, note) VALUES (1, ?)",
            &[Value::from(note.as_str())],
        )
        .map_err(db_error)?;
        Ok(Some(format!(
            "{chosen} ({} database(s) present: {})",
            before.len(),
            before.join(", ")
        )))
    }) {
        return Ok(runner.failed());
    }

    if !runner.step("lay the new file set over the installed one", || {
        let staging = sb_js::path::join(&[&ctx.root, "upgrade-new"]);
        let fresh = tools.install_packed(tarball, &staging)?;
        for entry in machinery::read_dir(&fresh)? {
            if entry == "node_modules" {
                continue;
            }
            machinery::copy_tree(
                &sb_js::path::join(&[&fresh, &entry]),
                &sb_js::path::join(&[&install_root, &entry]),
                0,
            )?;
        }
        let installed = machinery::shown(&version_of(&install_root)?);
        assert(compare_versions(&installed, &older_text) > 0, || {
            format!("install root still reports {installed}, which is not newer than {older_text}")
        })?;
        Ok(Some(format!("{older_text} -> {installed}")))
    }) {
        return Ok(runner.failed());
    }

    if !runner.step("the upgraded install boots against the SAME home", || {
        tools.booted(&install_root, &home, ctx.port + 4.0, ctx.boot_timeout_s)
    }) {
        return Ok(runner.failed());
    }

    if !runner.step(
        "state written before the upgrade is still readable afterwards",
        || {
            {
                let db = open(&sentinel, true)?;
                let row = sb_sqlite::get(
                    &db,
                    "SELECT note FROM strada_acceptance_sentinel WHERE id = 1",
                    &[],
                )
                .map_err(db_error)?;
                let found = row.as_ref().and_then(|r| r.get("note"));
                assert(found == Some(&Value::from(note.as_str())), || {
                    let row = row.clone().map_or(Value::Undefined, Value::Object);
                    let shown = match row {
                        Value::Undefined => "undefined".to_owned(),
                        row => sb_js::json::stringify(&row).unwrap_or_default(),
                    };
                    format!("sentinel row is {shown}")
                })?;
            }
            let after = databases(&memory_root)?;
            let lost: Vec<&str> = before
                .iter()
                .filter(|n| !after.contains(n))
                .map(String::as_str)
                .collect();
            assert(lost.is_empty(), || {
                format!("databases lost across the upgrade: {}", lost.join(", "))
            })?;
            for name in &after {
                let file = sb_js::path::join(&[&memory_root, name]);
                integrity_check(&file)?;
            }
            Ok(Some(format!(
                "sentinel intact; {} database(s) pass integrity_check",
                after.len()
            )))
        },
    ) {
        return Ok(runner.failed());
    }

    runner.unmeasured(
        "the auto-updater's own download and restart",
        "the file set was laid over the install directly; `npm i -g strada-brain@latest` and the updater's restart path were not exercised".to_owned(),
    );
    runner.unmeasured(
        "the previous release's own dependency tree",
        format!(
            "node_modules was symlinked from this checkout, so {older_text} booted against THIS release's dependencies; a dependency upgrade that breaks the older code is not visible here"
        ),
    );
    Ok(runner.proven())
}

fn seed_database(file: &str, rows: &[(f64, &str)]) -> Result<(), String> {
    machinery::make_dirs(&sb_js::path::dirname(file))?;
    let db = open(file, false)?;
    sb_sqlite::exec(
        &db,
        "CREATE TABLE IF NOT EXISTS acceptance (id INTEGER PRIMARY KEY, payload TEXT)",
    )
    .map_err(db_error)?;
    for (id, payload) in rows {
        sb_sqlite::run(
            &db,
            "INSERT INTO acceptance (id, payload) VALUES (?, ?)",
            &[Value::Number(*id), Value::from(*payload)],
        )
        .map_err(db_error)?;
    }
    Ok(())
}

fn read_rows(file: &str) -> Result<Vec<Object>, String> {
    let db = open(file, true)?;
    sb_sqlite::all(&db, "SELECT id, payload FROM acceptance ORDER BY id", &[]).map_err(db_error)
}

fn rows_text(rows: Vec<Object>) -> String {
    sb_js::json::stringify(&Value::Array(rows.into_iter().map(Value::Object).collect()))
        .unwrap_or_default()
}

fn scenario_restore(ctx: &Context) -> Result<ScenarioResult, String> {
    let mut runner = ScenarioRun::new(scenario("restore")?);
    let tools = ctx.tools;
    let join = |parts: &[&str]| sb_js::path::join(parts);
    let home = join(&[&ctx.root, "restore-home"]);
    let strada_home = join(&[&home, ".strada"]);
    let memory_root = join(&[&strada_home, "memory"]);
    let project = join(&[&ctx.root, "restore-project"]);
    let backup_dir = join(&[&ctx.root, "backups"]);
    let memory_db = join(&[&memory_root, "memory.db"]);
    let campaigns_db = join(&[&memory_root, "campaigns.db"]);
    let hub_owners_db = join(&[&strada_home, "hub-owners.db"]);
    let project_db = join(&[&project, ".strada", "delivery-packages.db"]);
    let mut expected = (Vec::new(), Vec::new(), Vec::new());
    let mut archive = String::new();

    let backup_script = join(&[&tools.repo_root, "scripts", "backup.sh"]);
    let restore_script = join(&[&tools.repo_root, "scripts", "restore.mjs"]);
    if !support::exists(&backup_script) {
        return Ok(runner.not_run(format!(
            "{backup_script} is absent — nothing produces an archive to restore from"
        )));
    }

    if !runner.step(
        "seed a temporary installation with real SQLite databases",
        || {
            seed_database(
                &memory_db,
                &[
                    (1.0, "campaign state"),
                    (2.0, "learned lesson"),
                    (3.0, "identity"),
                ],
            )?;
            seed_database(&campaigns_db, &[(1.0, "sprint ladder")])?;
            seed_database(&hub_owners_db, &[(1.0, "chat->channel binding")])?;
            seed_database(&project_db, &[(1.0, "delivery revision")])?;
            expected = (
                read_rows(&memory_db)?,
                read_rows(&campaigns_db)?,
                read_rows(&hub_owners_db)?,
            );
            Ok(Some(format!(
                "{memory_root} (memory.db, campaigns.db), {strada_home} (hub-owners.db)"
            )))
        },
    ) {
        return Ok(runner.failed());
    }

    let redirected = |names: &[(&str, &str)]| {
        let mut env = tools.env.clone();
        env.extend(
            names
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
        env
    };

    if !runner.step("scripts/backup.sh produces a verified archive", || {
        // HOME and STRADA_HOME are redirected on purpose: an acceptance run must never
        // read, or later restore over, the operator's real databases.
        let env = redirected(&[
            ("HOME", &home),
            ("USERPROFILE", &home),
            ("STRADA_HOME", &strada_home),
            ("MEMORY_DB_PATH", &memory_root),
            ("UNITY_PROJECT_PATH", &project),
            ("BACKUP_DIR", &backup_dir),
            ("RETENTION_DAYS", "3650"),
            ("KEEP_COUNT", "0"),
            ("RCLONE_REMOTE", ""),
            ("AWS_S3_BUCKET", ""),
            ("DISCORD_WEBHOOK_URL", ""),
            ("SLACK_WEBHOOK_URL", ""),
        ]);
        let result = machinery::run(
            "bash",
            &[&backup_script],
            &RunOptions {
                cwd: &tools.repo_root,
                env: &env,
                timeout_ms: 300_000.0,
            },
        )?;
        assert(result.code == Some(0), || {
            format!(
                "backup.sh exited {}: {}",
                result.code_text(),
                result.tail(1200)
            )
        })?;
        let archives: Vec<String> = machinery::read_dir(&backup_dir)?
            .into_iter()
            .filter(|n| n.ends_with(".tar.gz"))
            .collect();
        let [only] = archives.as_slice() else {
            return Err(format!(
                "expected one archive in {backup_dir}, found {}",
                archives.len()
            ));
        };
        archive = join(&[&backup_dir, only]);
        Ok(Some(format!(
            "{only} ({} databases copied)",
            result.output.matches("Database backed up").count()
        )))
    }) {
        return Ok(runner.failed());
    }

    if !runner.step(
        "lose data: rows deleted and a whole database file removed",
        || {
            {
                let db = open(&memory_db, false)?;
                sb_sqlite::exec(&db, "DELETE FROM acceptance").map_err(db_error)?;
            }
            for suffix in ["", "-wal", "-shm"] {
                let file = format!("{campaigns_db}{suffix}");
                match fs::remove_file(&file) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(support::fs_error(&e, "unlink", &file));
                    }
                    _ => {}
                }
            }
            assert(read_rows(&memory_db)?.is_empty(), || {
                "memory.db still has rows after the delete".to_owned()
            })?;
            assert(!support::exists(&campaigns_db), || {
                "campaigns.db still exists after the delete".to_owned()
            })?;
            Ok(Some("memory.db emptied, campaigns.db deleted".to_owned()))
        },
    ) {
        return Ok(runner.failed());
    }

    if !runner.step(
        "the checksum gate refuses a tampered copy instead of overwriting",
        || {
            let tampered = join(&[&ctx.root, "tampered"]);
            machinery::make_dirs(&tampered)?;
            machinery::tar(&tools.env, &tools.cwd, &["-xzf", &archive, "-C", &tampered])?;
            let extracted = machinery::read_dir(&tampered)?
                .into_iter()
                .find(|name| support::exists(&join(&[&tampered, name, "databases.manifest.json"])));
            let Some(extracted) = extracted else {
                return Err(format!(
                    "extracted archive has no databases.manifest.json: {tampered}"
                ));
            };
            let dir = join(&[&tampered, &extracted]);
            let manifest = machinery::read_json(&join(&[&dir, "databases.manifest.json"]))?;
            let list = machinery::property(&manifest, "databases")?;
            let first = match &list {
                Value::Array(items) => items.first().cloned().unwrap_or(Value::Undefined),
                other => machinery::property(other, "0")?,
            };
            let backup = machinery::property(&first, "backup")?;
            let Value::String(backup) = &backup else {
                return Err(format!(
                    "The \"path\" argument must be of type string. Received {}",
                    machinery::shown(&backup)
                ));
            };
            let victim = join(&[&dir, &backup.to_string_lossy()]);
            fs::write(&victim, "corrupted").map_err(|e| support::fs_error(&e, "open", &victim))?;
            let result = tools.run(
                &tools.node(),
                &[&restore_script, "--backup-dir", &dir],
                &tools.repo_root,
                300_000.0,
            )?;
            assert(result.code == Some(1), || {
                format!(
                    "restore accepted a tampered copy (exit {}): {}",
                    result.code_text(),
                    result.tail(600)
                )
            })?;
            assert(
                result
                    .output
                    .contains("refusing to overwrite live databases"),
                || format!("restore did not say why it refused: {}", result.tail(600)),
            )?;
            assert(read_rows(&memory_db)?.is_empty(), || {
                "the refused restore still wrote to memory.db".to_owned()
            })?;
            Ok(Some("exit 1, live databases untouched".to_owned()))
        },
    ) {
        return Ok(runner.failed());
    }

    if !runner.step("scripts/restore.mjs restores from the archive", || {
        let env = redirected(&[
            ("HOME", &home),
            ("USERPROFILE", &home),
            ("STRADA_HOME", &strada_home),
        ]);
        let result = machinery::run(
            &tools.node(),
            &[&restore_script, "--archive", &archive],
            &RunOptions {
                cwd: &tools.repo_root,
                env: &env,
                timeout_ms: 300_000.0,
            },
        )?;
        assert(result.code == Some(0), || {
            format!(
                "restore exited {}: {}",
                result.code_text(),
                result.tail(1200)
            )
        })?;
        assert(result.output.contains("checksum-verified"), || {
            format!(
                "restore did not report checksum verification: {}",
                result.tail(600)
            )
        })?;
        let restored = result.output.matches("restore: restored ").count();
        assert(restored > 0, || {
            "restore reported no restored databases".to_owned()
        })?;
        Ok(Some(format!("{restored} database(s) restored")))
    }) {
        return Ok(runner.failed());
    }

    if !runner.step(
        "every lost row is back and every database passes integrity_check",
        || {
            assert(support::exists(&campaigns_db), || {
                "campaigns.db was not restored".to_owned()
            })?;
            let memory = rows_text(read_rows(&memory_db)?);
            assert(memory == rows_text(expected.0.clone()), || {
                format!("memory.db rows after restore: {memory}")
            })?;
            assert(
                rows_text(read_rows(&campaigns_db)?) == rows_text(expected.1.clone()),
                || "campaigns.db rows do not match what was backed up".to_owned(),
            )?;
            assert(
                rows_text(read_rows(&hub_owners_db)?) == rows_text(expected.2.clone()),
                || "hub-owners.db rows do not match what was backed up".to_owned(),
            )?;
            let files = [&memory_db, &campaigns_db, &hub_owners_db];
            for file in files {
                integrity_check(file)?;
            }
            // A stale -wal sidecar left behind replays over the file.
            for file in files {
                assert(!support::exists(&format!("{file}-wal")), || {
                    format!("{}-wal survived the restore", sb_js::path::basename(file))
                })?;
            }
            Ok(Some(format!(
                "{} rows in memory.db, campaigns.db and hub-owners.db verified",
                expected.0.len()
            )))
        },
    ) {
        return Ok(runner.failed());
    }

    // Whether this build's backup covers project-owned databases is reported, never assumed.
    runner.unmeasured(
        "project-owned databases (<project>/.strada)",
        if support::exists(&project_db) {
            "seeded and left in place; this scenario verifies the memory root and the Strada home, not the project root"
        } else {
            "not present in the fixture"
        }
        .to_owned(),
    );
    Ok(runner.proven())
}

/// `new Date().toISOString()`.
fn iso_now() -> String {
    sb_js::date::to_iso_string(machinery::date_now()).unwrap_or_default()
}

fn write_report(tools: &Tools, file: &str, results: &[ScenarioResult]) -> Result<(), String> {
    let dir = sb_js::path::dirname(file);
    machinery::make_dirs(&dir)?;
    let node = tools.run(&tools.node(), &["--version"], &tools.repo_root, 120_000.0)?;
    let summary = summarize_acceptance(results);
    let list = |ids: &[String]| Value::Array(ids.iter().map(|i| i.as_str().into()).collect());
    let mut host = Object::default();
    host.insert(
        "platform",
        if cfg!(target_os = "macos") {
            "darwin"
        } else {
            std::env::consts::OS
        },
    );
    host.insert("node", sb_js::trim(&node.output).trim_start_matches('v'));
    let mut totals = Object::default();
    totals.insert("proven", list(&summary.proven));
    totals.insert("failed", list(&summary.failed));
    totals.insert("notRun", list(&summary.not_run));
    totals.insert("notProvableHere", list(&summary.not_provable_here));
    totals.insert("verdict", summary.verdict.as_str());
    let mut report = Object::default();
    report.insert("generatedAtIso", iso_now());
    report.insert("host", host);
    report.insert("summary", totals);
    report.insert(
        "scenarios",
        Value::Array(results.iter().map(ScenarioResult::json).collect()),
    );
    let text =
        sb_js::json::stringify_pretty(&Value::Object(report), "  ").map_err(|e| e.message)?;
    fs::write(file, format!("{text}\n")).map_err(|e| support::fs_error(&e, "open", file))
}

/// The script: `argv` are the arguments after the program's name.
pub fn main(
    argv: &[String],
    tools: &Tools,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    match run_matrix(argv, tools, out, err) {
        Ok(code) => code,
        Err(message) => {
            err(&format!("Error: {message}"));
            1
        }
    }
}

fn run_matrix(
    argv: &[String],
    tools: &Tools,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> Result<u8, String> {
    let flags = match parse_acceptance_args(argv, &tools.cwd) {
        Ok(flags) => flags,
        Err(message) => {
            err(&message);
            return Ok(2);
        }
    };
    // The binary runs the built `dist/`, so both have to be there.
    for needed in [
        sb_js::path::join(&[&tools.repo_root, "dist", "index.js"]),
        tools.binary.clone(),
    ] {
        if !support::exists(&needed) {
            err(&format!(
                "release-acceptance: {needed} missing — run `npm run build` first"
            ));
            return Ok(2);
        }
    }

    let root = support::make_temp(&tools.env, "strada-acceptance-")
        .map_err(|e| support::fs_error(&e, "mkdtemp", &support::tmp_dir(&tools.env)))?;
    let mut ctx = Context {
        tools,
        root: root.clone(),
        tarball: None,
        pack_failure: None,
        port: flags.port,
        boot_timeout_s: flags.boot_timeout_s,
        previous_release: flags.previous_release.clone(),
        previous_options: None,
    };
    let selected = |id: &str| {
        flags
            .only
            .as_ref()
            .is_none_or(|only| only.iter().any(|o| o == id))
    };

    if selected("clean-install") || selected("upgrade") {
        match tools.pack_published_file_set(&root) {
            Ok(tarball) => {
                out(&format!(
                    "release-acceptance: packed {}",
                    sb_js::path::basename(&tarball)
                ));
                ctx.tarball = Some(tarball);
            }
            Err(message) => {
                err(&format!("release-acceptance: npm pack failed — {message}"));
                ctx.pack_failure = Some(message);
            }
        }
    }

    let mut results = Vec::new();
    for scenario in &ACCEPTANCE_SCENARIOS {
        if !scenario.runnable_here {
            let why = scenario.why_not.map(str::to_owned);
            results.push(ScenarioResult::of(scenario, State::NotRun, why));
            continue;
        }
        if !selected(scenario.id) {
            let why = Some("not selected by --only".to_owned());
            results.push(ScenarioResult::of(scenario, State::NotRun, why));
            continue;
        }
        out(&format!("release-acceptance: running {}…", scenario.id));
        let implementation = match scenario.id {
            "clean-install" => scenario_clean_install,
            "upgrade" => scenario_upgrade,
            _ => scenario_restore,
        };
        // An unexpected throw is a failure of the scenario, not a silent pass.
        let result = implementation(&ctx).unwrap_or_else(|message| {
            let reason = Some(format!("unexpected error: {message}"));
            ScenarioResult::of(scenario, State::Failed, reason)
        });
        out(&format!(
            "release-acceptance: {} → {}",
            scenario.id,
            result.state.label()
        ));
        results.push(result);
    }

    out(&format_acceptance_report(&results));

    if let Some(file) = &flags.json {
        write_report(tools, file, &results)?;
        out(&format!("release-acceptance: report written to {file}"));
    }

    if flags.keep {
        out(&format!("release-acceptance: temp root kept at {root}"));
    } else {
        support::remove_all(&root);
    }

    Ok(exit_code_for_acceptance(&results))
}
