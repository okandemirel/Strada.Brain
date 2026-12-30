- Start: Sat Dec 26 19:54:25 UTC 2026

## Files and line counts

| Original (src/daemon) | lines | Port (rust/crates/sb-daemon/src/daemon) | lines |
| --- | ---: | --- | ---: |
| deployment/deployment-executor.ts | 443 | deployment/deployment_executor.rs | 727 |
| deployment/deployment-types.ts | 102 | deployment/deployment_types.rs | 136 |
| deployment/readiness-checker.ts | 272 | deployment/readiness_checker.rs | 343 |
| deployment/validate-script-path.ts | 53 | deployment/validate_script_path.rs | 78 |
| triggers/deploy-approval-bridge.ts | 60 | triggers/deploy_approval_bridge.rs | 100 |
| triggers/deploy-trigger.ts | 242 | triggers/deploy_trigger.rs | 328 |
| daemon-cli.ts, lines 108-140 | 33 | propose_deployment.rs | 46 |

Also `deployment/mod.rs` (8) and `deployment/logger.rs` (45, the logger the classes are given).

Tests (rust/crates/sb-daemon/tests, lines): deploy_approval_bridge_test 261, deploy_replay 965,
deploy_trigger_test 519, deployment_executor_test 277, deployment_executor_realfs_test 286,
readiness_checker_test 303, validate_script_path_test 161, validate_script_path_realfs_test 36,
deploy_common/mod.rs 306, deploy_common/masks.rs 50, deploy_edges/mod.rs 179.
Fixtures (rust/fixtures/sb-daemon/W9-DMN4): worlds.ts 183, deploy.ts 282, edges.ts 135,
ported-tests.txt 113 and the three recordings.

The feature is on the owner list (W9-02). To remove it: `deployment/`, `triggers/deploy_*.rs`,
`propose_deployment.rs`, their `mod` lines, the `tests/deploy*`, `tests/readiness_*` and
`tests/validate_*` files, `Child::leave_stderr` in sb-proc and `rust/fixtures/sb-daemon/W9-DMN4`.

Changed outside these files, all additive:
- `sb_config::config::config::realpath_sync` made public (Node's `realpathSync`).
- `sb-proc`: `Child::leave_stderr`, a provided method, for a child whose stderr nobody reads
  (the git checks).
- `daemon/security/approval_queue.rs`: `random_uuid` is `pub(crate)`.
- `sb-daemon/Cargo.toml`: sb-config, sb-proc and sb-sqlite are dependencies now; libc (for
  `access(X_OK)`).

## Seams

`ReadinessChecker` and `DeploymentExecutor` are given the process host and the environment map
(`child_process`, `process.env`). `DeployTrigger` takes the checker and the executor as the
traits `ReadinessSource` and `DeploymentRunner`, and the approval bridge its trigger as
`DeployApprovalHandler`, as the original's structural types do.

## Not wired

The deployment stage of `bootstrap-stages/stage-agents.ts` belongs to another unit.

## Left out

Nothing of the listed files.

## Await points

- `check_readiness`: `start(run_test_command)`, the `git status` task (with a clean tree
  required), the `git rev-parse` task. None for a cached result.
- `run_test_command`: the bounded process. None for a command that does not parse.
- `execute`: `start(run_script)`; then on success with a post-verify script
  `start(run_post_verify)` and on its failure `start(run_rollback)`; on a failed script
  `start(run_rollback)`. None for a refusal.
- `run_rollback`: `start(run_script)`. None without a rollback script or with one that fails
  validation.
- `run_post_verify`: `start(run_script)`. None for a script that fails validation.
- `run_script`: the bounded process.
- `on_approval_decided`: `start(execute)`. None for a denial.
- `trigger_readiness_check`: `start(check_readiness)`.
- The bridge's listener starts the decision and handles its failure detached.

## Recorded and replayed

`rust/fixtures/sb-daemon/W9-DMN4`: `worlds.ts` holds invented project folders with their
scripts, links, a fake `git`, environments and steps; `deploy.ts` runs them on the original.
`deploy.json` (77 worlds), `edges.json` (95 worlds of the independent check, from `edges.ts`:
a throwing logger, a failing database, cancel and concurrent approvals among them) and
`system.json` (5 worlds whose outcome is the system's own; recorded with `SB_SEED=system`).
`tests/deploy_replay.rs` compares each step's answer, every spawn with its whole environment
key by key, its options, the log lines and the events. Times and ids are blanked. The
deployment rows are compared through `getHistory` and `getStats`.

All use real processes, so no clock is pinned.

## Cases

`rust/fixtures/sb-daemon/W9-DMN4/ported-tests.txt`: 106 of the original's cases. The tests of
the files that need `#!` scripts are compiled on Unix only, as are the replays.

## Independent check

A checker who did not write the port compared both sides on inputs of its own: the worlds of
`edges.json`, about 15 slow or timing-dependent worlds not kept, 1,250 random worlds, 100,000
command lines and 7,000 script paths. No difference was traced to the port's sources in the
random worlds. Five of the first 250, all with auto-approved deploys still running, had differed:
in four the comparison harness was at fault (both sides' traces, repaired, with the edge world
"cannot be started, approved at once"); in one `cancel` arrives as the script exits, and the
original itself answers either way. In a wider run of 650 worlds 8 differed in such races; with
`cancel` or the steps a few milliseconds later the original gave the port's results in all 8.

Four differences were found and repaired, each held by a test:

- What the logger throws now takes the original's way instead of being swallowed.
- Git's stderr is left unread, as the original leaves it.
- A branch name cut inside a surrogate pair no longer equals a target that ends in U+FFFD.
- `on_fired` and the readiness adapter keep the error's name.

Differences that remain:

- The classes are given the environment map once; the original reads `process.env` at each run.
  Whoever wires the deployment stage hands in the current map.
- The test command and git get the names sorted: the map has no order of its own.
- `NODE_V8_COVERAGE` is passed on from the process environment, not from the map.
- Approval `params` that are not an object (written only by hand) were not compared.

## What waits

- Windows: `taskkill` and `windowsHide`, the `npm`/`npx` shim of the test command, the win32
  `path.resolve` and `\` in the containment check, what `X_OK` means there, and the
  environment names without regard to case. None of the tests of this unit runs there.
- macOS: the run of the tests and replays. If `system.json` differs there, its own outcomes go
  into `system.macos.json`.

## Gates

On Linux with Node 26.15.0, after the last merge of `origin/feat/rust-next`:

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo test --no-fail-fast`, whole workspace: 13333 passed, 1 failed, 13 ignored. The one is
  `records_consent_for_a_strada_mcp_the_operator_installed_through_the_wizard_cor_12` (sb-app,
  another unit's): its port was already in use. Its test binary then passed 3 times of 3
  (25 tests).
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.
- Under 50 busy loops on 4 cores: `deploy.json`, `system.json` and `edges.json` re-recorded from
  the original byte for byte, and `deploy_replay` passed (3 tests).

- End: Wed Dec 30 07:28:40 UTC 2026
