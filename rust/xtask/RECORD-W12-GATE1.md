# W12-GATE1 record

- Start: Sat Jan  2 11:43:07 UTC 2027

## Items

| Id | How it ended | Proof |
|---|---|---|
| F102.2 | repaired: fix-guarded counts Rust tests and runs them with cargo | `tests/rust_fix_guarded_test.rs` |
| F362.4 | repaired: both change gates read `#[test]`, `#[ignore]`, `assert!` | `tests/rust_test_reading_test.rs`, `tests/rust_fix_guarded_test.rs`, `tests/rust_rules_replay_test.rs` |
| F494.1 | repaired: both contract rules have a Rust detector | `tests/rust_contract_rules_test.rs` |
| F494.2 | repaired: gates and hooks run the Rust checks beside the TypeScript ones | `tests/rust_gates_test.rs`, `tests/rust_hooks_test.rs` |
| M8.1 | repaired: `rust/xtask` is governed in both checkers | `tests/rust_test_reading_test.rs`; W11-GATE1 cases recorded again |
| W11-GATE3.1 | repaired: the Rust baselines are pins; a skip baseline was added (`tests/rust_skip_ratchet_test.rs`) | `tests/rust_test_reading_test.rs` (loosening each pin is refused) |
| W11-GATE3.2 | repaired: `cargo xtask gates` runs fmt, clippy, the changed crates' tests and `cargo xtask checks` | `tests/rust_gates_test.rs` |
| W11-GATE3.3 | repaired: AGENTS.md routes to `rust/repo_map.yaml` | `src/repo-map.test.ts` still passes |
| W11-GATE1.1 | test added: `prepublishOnly` stays the node script while the npm package is published | `tests/rust_package_test.rs::the_publish_lock_check_is_this_packages_prepublish_step` |
| W11-GATE1.2 | already closed: nothing to port, the scripts go with the TypeScript tree | `rust/fixtures/xtask/W11-GATE1/ported-tests.txt` |
| F343.1 | repaired: CI runs the Rust test-integrity step, `cargo xtask audit-gate`, fmt, clippy, checks and the four shards | `tests/rust_workflows_test.rs` |
| F133.2 | repaired: CI release-smokes the native program; the publish check of the shrinkwrap runs through cargo | `tests/rust_workflows_test.rs` |
| F133.3 | already closed for the CLI smoke (`strada-dev cli-release-smoke` reaches its mock through the proxy settings; run here with `STRADA_ENGINE=rust`: passed). Release acceptance keeps running the npm file set under Node, as the original does | CI job `native-smoke` |
| M15.4 | accepted: `publish` waits for the native builds, because the package it installs back must fetch the program | `tests/rust_workflows_test.rs::a_failed_native_build_stops_the_package` |
| M15.5 | repaired: a `plan` job decides before any native build | `tests/rust_workflows_test.rs::nothing_is_built_when_there_is_nothing_to_publish` |
| M15.6 | repaired: an install fetches the native program only when the engine is asked for, or was started before by this install | `tests/rust_package_test.rs` |
| M13.1 | repaired: `devEngines` warns below Node 22.15; `engines` is unchanged | `tests/rust_package_test.rs` |
| W11-FIX1.2 | as M13.1 | as M13.1 |
| F3.20 | repaired for CI, hooks and `gates.rs`. `package.json` keeps the node scripts that installs and publishing run without cargo. `learning-eval` and `compaction-replay` stay until the TypeScript tree goes: removing them now fails `npx vitest run src/tests/unit/runbook-contract.test.ts src/tests/integration/entry-guard-symlink.test.ts` on any system | `tests/rust_workflows_test.rs` |
| F3.24 | repaired: the stale rows name their tests; the missing cases are ported | the six `ported-tests.txt`, four new test files |
| F201.4 | already closed: the three cases need git 2.44 or newer. git 2.43.0: 3 fail, 17 pass; git 2.51.0: 20 pass | `npx vitest run src/tests/fix-guarded.test.ts` |

## Differences, and what a user sees

- The `.mjs` checkers do not read Rust: `scripts/ci/check-fix-guarded.mjs` still counts TypeScript tests only.
  Rust tests are counted by `cargo xtask fix-guarded` and `cargo xtask test-integrity`.
- `cargo xtask gates` takes longer on a change that touches Rust: it also builds and tests.
- The Rust readers read tokens. A test made by a macro of the file is not counted as a case; a path
  built into `dist/` from a root or part known only at run time is not followed.
- An install without `STRADA_ENGINE=rust` no longer downloads the native program. The first start that
  asks for the engine downloads it.
- Read with the Rust rules, the commits of the port against `main` hold weakening findings that cannot
  be justified after the fact (pushed commits are not amended): 702 commits, 73 weakened, 6 justified, when
  this unit measured. The CI step for the Rust tree therefore only warns while the base commit has no
  Rust checker, and gates from the next push on. The pre-push hook likewise skips the Rust check when
  the base holds no Rust hook.
- One commit of this unit (`test(rust): bring the stale ported-tests rows ...`) adds a unix-only test
  file without a `Test-Weakened:` line; the Rust rules count its `#![cfg(unix)]` as a skip.

## Independent check

Compared the two test-integrity commands on an invented repository (the same output and exit codes),
replayed the recorded cases, and ran `cargo xtask fix-guarded` with real cargo on an invented
workspace. Repaired, with `tests/rust_gates_check_test.rs`: a doc comment on a method or field and a
braced `#[cfg(test)] use` counted as code; pins in hex, octal or binary read as 0; the dist detector
missed a qualified `repo_root()` and a helper defined below its use; cargo started by the gates did
not take the toolchain of `rust/`; the pre-push hook refused a new branch of the port for commits
older than the rules; a new module with inline tests was reported as unguarded; the reader's module
was named like a test (now `rust_reader.rs`); `replay_test` and `gates_dist_build_test` ran the real
Rust checks (now a fake cargo).

Before that last repair, the checker's runs of those two programs let rustup download a toolchain into
temporary folders. The runs were stopped and the folders deleted.

## Left

- After a force-push whose base commit is gone, the Rust step of CI only warns; the TypeScript step
  still gates.
- The pre-commit format check covers the whole workspace.
- Inline tests in a nested module are not kept when `fix-guarded` reverts a file; the tree has none.

## Known failures

With git older than 2.44: `xtask --test fix_guarded_rewrite_test` (3) and
`src/tests/fix-guarded.test.ts` (3 of 20).

`sb-app --test w10_back1` and `sb-app --test w10_cmp2_shadow` fail here, in the shards, alone, and on
`feat/rust-next` at ba438516 without this unit's commits, with the same first differences. This unit
changes no code they run.

## First runs waited for

The workflow files were checked as text and parsed as YAML; none has run on GitHub. Waited for: the
first CI run with the jobs `rust-checks`, `rust-test` (4 parts) and `native-smoke` and the two new
`verify` steps, and the first "Publish to npm" run with the `plan` job.

## Last gates

Base: `feat/rust-next` at ba438516, merged. Linux, Node 26.15.0, git 2.51.0.

| Command | Result |
|---|---|
| `cargo fmt --all --check` | passes |
| `cargo clippy --workspace --all-targets -- -D warnings` | passes |
| `python3 ci/shard.py 0 4` | 3636 pass at first; `w10_back1` and `w10_cmp2_shadow` fail (above) |
| `python3 ci/shard.py 1 4` | 5325 pass, none fails |
| `python3 ci/shard.py 2 4` | 4921 pass, none fails |
| `python3 ci/shard.py 3 4` | 4262 pass, none fails |
| `cargo xtask checks` | passes |
| `npx vitest run` over 15 files that pin texts this unit touches, `provider-key-literals.test.ts` among them | 191 pass |

The recordings of this unit were replayed in the shards, beside the other test programs.

- End: Sat Jan  2 16:04:12 UTC 2027
