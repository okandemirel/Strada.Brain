//! `scripts/ci/gates.mjs`: the gates every agent runs before it pushes. Every gate runs, even
//! after one fails; 0 only when all passed.

use std::path::Path;
use std::process::Stdio;
use std::time::Instant;

use crate::dist_build::{self, Gate as DistGate, dist_build_gate, vitest_related};
use crate::fix_guarded::rounded_seconds;
use crate::support::{
    Ctx, Env, Result, arg_value, command_in, matches, node_path, node_shell, npm_tool, re,
    without_git,
};

/// The contracts' detectors: docs/contracts/README.md lists what each one holds.
pub const DETECTORS: [&str; 16] = [
    "src/contracts.test.ts",
    "src/test-integrity.test.ts",
    "src/file-size-ratchet.test.ts",
    "src/path-containment-ratchet.test.ts",
    "src/no-require-in-esm.test.ts",
    "src/universality.test.ts",
    "src/goals/gate-askers.test.ts",
    "src/team-memory.test.ts",
    "src/governance.test.ts",
    "src/tests/clean-checkout.test.ts",
    "src/tests/dist-readers.test.ts",
    "src/tests/wall-clock-assertions.test.ts",
    // provider-call-billing: parses src/ and imports none of it, so `vitest related` never selects it.
    "src/agents/providers/billed-call-tripwire.test.ts",
    // Scans every script and src file, so `vitest related` never selects it.
    "src/tests/integration/entry-guard-symlink.test.ts",
    // fix-needs-a-red-test: imports only the script it pins, which src/ never imports.
    "src/tests/fix-guarded.test.ts",
    // provider-key-literals: reads every publishable file and imports none of the tests it guards.
    "src/tests/provider-key-literals.test.ts",
];

pub enum Action {
    Skip,
    Command(Vec<String>),
    Build,
}

pub struct Gate {
    pub name: &'static str,
    pub why: String,
    pub action: Action,
}

fn words(command: &[&str]) -> Vec<String> {
    command.iter().map(|s| (*s).to_owned()).collect()
}

/// The gates in their order. `xtask` is the program that holds the two checks of commits.
#[must_use]
pub fn gates(base: &str, changed_src: &[String], dist: DistGate, xtask: &str) -> Vec<Gate> {
    let npx = npm_tool("npx");
    let with_changed = |lead: &[&str]| {
        let mut command = words(lead);
        command.extend_from_slice(changed_src);
        Action::Command(command)
    };
    let any = !changed_src.is_empty();
    let gate = |name, why: &str, action| Gate {
        name,
        why: why.to_owned(),
        action,
    };
    let lint = if any {
        gate(
            "lint (changed)",
            &format!("{} changed src file(s)", changed_src.len()),
            with_changed(&[&npx, "eslint"]),
        )
    } else {
        gate("lint (changed)", "no src file changed", Action::Skip)
    };
    let related = if any {
        gate(
            "related tests",
            "tests that import what changed",
            with_changed(&[&npx, "vitest", "related", "--run", "--passWithNoTests"]),
        )
    } else {
        gate("related tests", "no src file changed", Action::Skip)
    };
    let dist = match dist {
        DistGate::Skip(why) => gate(dist_build::NAME, &why, Action::Skip),
        DistGate::Run(why) => gate(dist_build::NAME, &why, Action::Build),
    };
    let mut detectors = words(&[&npx, "vitest", "run"]);
    detectors.extend(words(&DETECTORS));
    vec![
        gate(
            "typecheck",
            "the whole src tree compiles",
            Action::Command(words(&[&npm_tool("npm"), "run", "typecheck:src"])),
        ),
        lint,
        // Before the vitest gates: a fresh worktree has no dist/.
        dist,
        gate(
            "contract detectors",
            "every docs/contracts rule",
            Action::Command(detectors),
        ),
        gate(
            "repo map",
            "docs/architecture/repo_map.yaml matches the imports",
            Action::Command(words(&["node", "scripts/repo-map-doctor.mjs"])),
        ),
        related,
        gate(
            "test integrity",
            "no commit since the base weakens a test unsaid",
            Action::Command(words(&[
                xtask,
                "test-integrity",
                "--base",
                base,
                "--head",
                "HEAD",
            ])),
        ),
        gate(
            "fix guarded",
            "each fix commit since the base has a test that fails without it",
            Action::Command(words(&[
                xtask,
                "fix-guarded",
                "--base",
                base,
                "--head",
                "HEAD",
            ])),
        ),
    ]
}

/// The gates of Node's own programs, `node` being its full path, which the original hands the shell
/// without quotes. Cut at a space it is no program, or another: then the two checks of commits are
/// the original's lines too, and fail as they do. Else `xtask` holds them.
fn with_node(list: &mut [Gate], node: &str) {
    for gate in list {
        let Action::Command(words) = &mut gate.action else {
            continue;
        };
        let script = match gate.name {
            "repo map" => None,
            "test integrity" if node.contains(' ') => Some("scripts/ci/check-test-integrity.mjs"),
            "fix guarded" if node.contains(' ') => Some("scripts/ci/check-fix-guarded.mjs"),
            _ => continue,
        };
        node.clone_into(&mut words[0]);
        if let Some(script) = script {
            script.clone_into(&mut words[1]);
        }
    }
}

/// `git(args)` of the gates: the trimmed output, or "" when it fails.
fn git(cwd: &Path, env: &Env, args: &[&str]) -> String {
    command_in("git", &without_git(env), cwd)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| sb_js::trim(&String::from_utf8_lossy(&o.stdout)).to_owned())
        .unwrap_or_default()
}

/// The changed `src/**.ts` files since the base, committed or not.
#[must_use]
pub fn changed_src(cwd: &Path, env: &Env, base: &str) -> Vec<String> {
    let range = format!("{base}...HEAD");
    let committed = git(
        cwd,
        env,
        &["diff", "--name-only", "--diff-filter=ACMR", &range],
    );
    let open = git(
        cwd,
        env,
        &["diff", "--name-only", "--diff-filter=ACMR", "HEAD"],
    );
    let mut source = re(r"^src\/.*\.ts$", "");
    let mut found: Vec<String> = Vec::new();
    for file in committed.split('\n').chain(open.split('\n')) {
        if !file.is_empty() && matches(&mut source, file) && !found.iter().any(|f| f == file) {
            found.push(file.to_owned());
        }
    }
    found
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Skip,
    Pass,
    Fail,
}

impl Status {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Status::Skip => "skip",
            Status::Pass => "pass",
            Status::Fail => "FAIL",
        }
    }
}

/// One line of the summary.
#[must_use]
pub fn summary_line(status: Status, name: &str, seconds: u64, why: &str) -> String {
    format!("  {:<4}  {name:<20} {seconds:>4}s  {why}", status.name())
}

pub fn main(ctx: &mut Ctx<'_>, args: &[String]) -> Result<i32> {
    let base = match arg_value(args, "--base") {
        None => "origin/main",
        // A `--base` with no value: the commands are handed `undefined`, which the line Windows'
        // shell is given has nothing for.
        Some(v) => v.unwrap_or("undefined"),
    };
    let cwd = ctx.cwd.clone();
    let changed = changed_src(&cwd, &ctx.env, base);
    let dist = dist_build_gate(
        &cwd,
        &DETECTORS,
        &changed,
        &mut |root, changed, candidates| vitest_related(root, &mut ctx.env, changed, candidates),
    )?;
    let xtask = std::env::current_exe()?.to_string_lossy().into_owned();
    let mut results = Vec::new();
    let handed = match arg_value(args, "--base") {
        Some(None) if cfg!(windows) => "",
        _ => base,
    };
    let mut list = gates(handed, &changed, dist, &xtask);
    if let Some(node) = node_path(&ctx.env, &cwd) {
        with_node(&mut list, &node);
    }
    for gate in list {
        if matches!(gate.action, Action::Skip) {
            results.push((Status::Skip, gate.name, 0, gate.why));
            continue;
        }
        ctx.log(&format!("\n=== {}: {}", gate.name, gate.why));
        let started = Instant::now();
        let ok = match &gate.action {
            Action::Build => dist_build::build(ctx, &cwd, &npm_tool("npm")),
            Action::Command(words) => words.split_first().is_some_and(|(program, rest)| {
                // This program works from a folder with a space; Node, as in the original, does not.
                let program = if cfg!(windows) && *program == xtask && program.contains(' ') {
                    format!("\"{program}\"")
                } else {
                    program.clone()
                };
                let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
                node_shell(&program, &rest, &ctx.env, &cwd)
                    .status()
                    .is_ok_and(|s| s.success())
            }),
            Action::Skip => true,
        };
        let status = if ok { Status::Pass } else { Status::Fail };
        results.push((status, gate.name, rounded_seconds(started), gate.why));
    }
    ctx.log("\n=== gates summary");
    for (status, name, seconds, why) in &results {
        ctx.log(&summary_line(*status, name, *seconds, why));
    }
    let failed = results.iter().filter(|r| r.0 == Status::Fail).count();
    if failed == 0 {
        ctx.log("  all gates passed");
        Ok(0)
    } else {
        ctx.log(&format!(
            "  {failed} gate(s) failed — fix them before you push; do not bend a test to pass one"
        ));
        Ok(1)
    }
}
