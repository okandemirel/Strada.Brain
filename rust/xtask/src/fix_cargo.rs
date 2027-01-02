//! The Rust half of `cargo xtask fix-guarded`: which `cargo test` targets a changed Rust test
//! belongs to, and their run.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use crate::fix_guarded::{RunResult, VITEST_TIMEOUT, child_env, run_program, run_vitest};
use crate::rust_reader::is_rust;
use crate::support::{self, Env};

/// Longest one `cargo test` may take, its build included.
pub const CARGO_TIMEOUT: Duration = Duration::from_secs(3600);

/// The test targets of one package.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Targets {
    /// A test in `src/`: the unit tests of the library and the programs.
    pub units: bool,
    /// Integration test programs, sorted.
    pub tests: Vec<String>,
}

/// The integration test programs of a package that hold `tests/<inside>`.
fn programs(package: &Path, inside: &str) -> Vec<String> {
    let tests = package.join("tests");
    let Some((folder, _)) = inside.split_once('/') else {
        return inside
            .strip_suffix(".rs")
            .map(str::to_owned)
            .into_iter()
            .collect();
    };
    if tests.join(folder).join("main.rs").exists() {
        return vec![folder.to_owned()];
    }
    // A module of one or more programs: each top-level file that declares or includes it.
    let declares = [format!("mod {folder};"), format!("\"{folder}/")];
    let Ok(listed) = std::fs::read_dir(&tests) else {
        return Vec::new();
    };
    listed
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let program = name.strip_suffix(".rs")?.to_owned();
            let text = std::fs::read_to_string(e.path()).ok()?;
            declares.iter().any(|d| text.contains(d)).then_some(program)
        })
        .collect()
}

/// The targets, by package, that run the Rust tests among `tests` in the checkout at `dir`. A
/// file that is gone or that no program holds has none.
#[must_use]
pub fn targets(dir: &Path, tests: &[String]) -> BTreeMap<String, Targets> {
    let mut found: BTreeMap<String, Targets> = BTreeMap::new();
    for path in tests.iter().filter(|p| is_rust(p)) {
        let Some(rest) = path.strip_prefix("rust/") else {
            continue;
        };
        let (folder, rest) = match rest.strip_prefix("crates/") {
            Some(rest) => match rest.split_once('/') {
                Some((name, rest)) => (format!("crates/{name}"), rest),
                None => continue,
            },
            None => match rest.strip_prefix("xtask/") {
                Some(rest) => ("xtask".to_owned(), rest),
                None => continue,
            },
        };
        let package = folder.rsplit('/').next().unwrap_or(&folder).to_owned();
        let root = dir.join("rust").join(&folder);
        if !dir.join(path).exists() {
            continue;
        }
        if let Some(inside) = rest.strip_prefix("tests/") {
            let programs = programs(&root, inside);
            if !programs.is_empty() {
                let of = found.entry(package).or_default();
                of.tests.extend(programs);
                of.tests.sort();
                of.tests.dedup();
            }
        } else if rest.starts_with("src/") {
            found.entry(package).or_default().units = true;
        }
    }
    found
}

/// The words of `cargo test` for one package of the checkout at `dir`.
#[must_use]
pub fn words(dir: &Path, package: &str, targets: &Targets) -> Vec<String> {
    let mut words = vec!["test".to_owned(), "-p".to_owned(), package.to_owned()];
    if targets.units {
        let mut root = dir.join("rust/crates").join(package).join("src");
        if package == "xtask" {
            root = dir.join("rust/xtask/src");
        }
        if root.join("lib.rs").exists() {
            words.push("--lib".to_owned());
        }
        if root.join("main.rs").exists() || root.join("bin").exists() {
            words.push("--bins".to_owned());
        }
    }
    for test in &targets.tests {
        words.extend(["--test".to_owned(), test.clone()]);
    }
    words
}

/// The tests of a fix commit in the checkout at `dir`: the vitest files as before, the Rust
/// ones under `cargo test`. Ok when all of them passed. The build of `repo` is shared.
#[must_use]
pub fn run_tests(
    env: &Env,
    repo: &Path,
    dir: &Path,
    tests: &[String],
    node_modules: &Path,
) -> RunResult {
    let (rust, other): (Vec<String>, Vec<String>) = tests.iter().cloned().partition(|t| is_rust(t));
    let mut all = RunResult {
        ok: true,
        output: String::new(),
    };
    let mut add = |run: RunResult| {
        all.ok &= run.ok;
        all.output.push_str(&run.output);
    };
    if !other.is_empty() {
        add(run_vitest(env, dir, &other, node_modules, VITEST_TIMEOUT));
    }
    let mut env = child_env(env);
    env.insert(
        "CARGO_TARGET_DIR".into(),
        repo.join("rust/target/fix-guarded").into_os_string(),
    );
    for (name, value) in [
        ("CARGO_INCREMENTAL", "0"),
        ("CARGO_PROFILE_DEV_DEBUG", "0"),
        ("CARGO_PROFILE_TEST_DEBUG", "0"),
    ] {
        env.entry(name.into()).or_insert_with(|| value.into());
    }
    for (package, targets) in targets(dir, &rust) {
        let mut cargo = support::cargo(&env);
        cargo
            .args(words(dir, &package, &targets))
            .current_dir(dir.join("rust"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        add(run_program(cargo, "cargo", CARGO_TIMEOUT));
    }
    all
}

/// How many tests passed, by what the test programs said.
#[must_use]
pub fn passed(output: &str) -> usize {
    output
        .lines()
        .filter_map(|line| line.strip_prefix("test result: ok. ")?.split(' ').next())
        .filter_map(|count| count.parse::<usize>().ok())
        .sum()
}
