- Start: Thu Dec 31 06:48:07 UTC 2026

# W10-SWT1: the root commands in Rust, behind `STRADA_ENGINE=rust`

`STRADA_ENGINE` unset or `node` goes through `sb-door` exactly as before. `rust` runs
`sb_app::index::run`: the launcher's preparation, then what `src/index.ts` does.

## Files

| original | port | lines |
|---|---|---|
| `src/index.ts` 1-496 | `src/index/mod.rs`, `args.rs`, `modules.rs` | 414, 499, 372 |
| `src/index.ts` 497-805 | `src/index/start.rs` | 648 |
| `src/index.ts` 806-862 | `src/index/launcher.rs` | 148 |
| `src/index.ts` 863-894 | `src/index/update.rs` | 257 |
| `src/index.ts` 895-1093 | `src/index/process.rs` | 438 |
| `src/core/backup-roots.ts` | `src/core/backup_roots.rs` | 133 |

Tests: `tests/w10_swt1_{replay,start,cli,backup_roots}.rs`, `tests/w10_swt1_world/`.
Recordings: `rust/fixtures/sb-app/W10-SWT1/` (`record.ts` → `root.json`, 155 cases;
`record-machine.ts` → `machine.json`, 1 case; `ported-tests.txt`). Node 26.15.0.

## Changes outside the unit's files

- `sb-values/src/cli.rs` (additive): `action_program_help`; `suggest_similar` is public.
- `sb-launcher/.../source_launcher/commands.rs` (additive): `prepare_for`, which `dispatch` calls.
- `sb-app/src/core/auto_updater/runtime_inspect.rs` (W10-UPD1): a process line that starts with
  this program's own path followed by `start`, `cli` or `supervise` is a runtime too. Node's
  pattern is untouched. Without it `kill` misses a Rust supervisor, which restarts its child
  (`tests/w10_swt1_cli.rs::kill_stops_a_supervisor_and_the_runtime_it_started`).
- `sb-app/src/main.rs`, `lib.rs`, `core/mod.rs`, `Cargo.toml` (`sb-launcher`, `sb-backup`).
- `sb-channels/.../cli/stdio.rs` (W10-SET1, a porting error): the interface delivered input that
  was already there before the question had been asked, which `readline` never does; under load
  the launcher menu lost its text or its answer. Test:
  `input_that_is_there_already_waits_for_the_code_that_opened_the_interface`.
- `W10-BOOT2` and `feat/rust-next` are merged, nothing changed in their units. See "Gates".

## Left out or folded, with the proof

- `createContainer` and the two `registerInstance` calls (lines 643, 726, 727): nothing reads the
  container. `grep -rnE "container\.(resolve|get)\b|\.container\b" src --include=*.ts |
  grep -v "test\|di-container.ts"` prints nothing.
- The Node version guard (lines 9-18): there is no Node process to guard. The launcher's own check
  still runs through `prepare_for`.
- [W10-34] updater construction (lines 395-396, 398-401, 403): one `create_cli_auto_updater` for
  `update`, `version-info`, `status`, `kill`, `restart` and `start`. Proof rerun: lines 299-307
  and 395-403 are the same construction. The other lines it prints are the install request check
  (`setup-wizard.ts`) and the process check (`auto-updater.ts`), neither ported by this unit.
- `uninstall` as the first argument never reaches `index.ts`, in the original or here: the launcher
  takes it. Its cases are recorded through `scripts/source-launcher.mjs`.

## Differences from the original

- Failure log lines carry no stack; `error.context` is not logged.
- The supervisor starts its child through `/usr/bin/env`, so the command line names this program.
- Runtimes of the two engines: a Node-engine command finds a Rust runtime only through the runtime
  lock, not in the process list. A Rust runtime started by a relative path is found the same way.
- The dashboard is called with an agent of its own (`Client::agent_with_ca`, no certificate).
- On a terminal the menu's line is edited by the terminal itself, not redrawn as `readline` does:
  no cursor sequences, and Ctrl+C shows as `^C`. What follows an answer is the same.
- `process.exit` right after a start of the logger can lose the original's log file (seen with an
  invalid channel after the setup wizard); here the lines are written.
- `backup-roots` has no entry point; `scripts/backup.sh` still runs the Node module.
- The Teams channel: refused by the existing `bootstrap_channels` message, "The Teams channel is
  not available in this build of Strada.Brain"
  (`tests/w10_swt1_cli.rs::a_start_on_the_teams_channel_is_refused`).

## Windows

The root commands are not built into Windows yet: `STRADA_ENGINE=rust` changes nothing there.
`preset` runs in Rust through the door as before, and the door cannot yet start Node, so no
fallback to Node is promised. All process behaviour on Windows waits, and nothing of this unit
has been compiled for Windows.

## Independent check

About 500 cases of the checker's own, run on both sides. Two porting errors, repaired with tests:
the setup address lost its query for a port out of range; `--version` printed `0.0.0` for a
version that is not a string. Not run by it: `assets-local-setup` beyond unknown models,
`backup-roots` side by side, real sign-ins.

Seen outside this unit, not changed: with the self vault indexing the full `src/`, the debug
build took about 210 s to be ready against about 4 s for Node (measured before the last merge of
W10-BOOT2, not on a release build).

## Gates

Linux x64, Node 26.15.0, git 2.43.0, on `feat/rust-next` at `96f0889c` with
`claude/rust-composition-root-avtnql` at `59ac3a97` merged. The record of W10-BOOT2 had no `End:`
line at that commit.

`STRADA_ENGINE` unset, `node` and `rust` for start, stop, restart and update:
`tests/w10_swt1_cli.rs::start_stop_restart_and_update_go_where_strada_engine_says`.

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`: clean.
- `python3 ci/shard.py 0 4` … `3 4`: 3709, 5426, 4165 and 4232 tests passed. The one failure:
  `xtask --test fix_guarded_rewrite_test` (3 tests), which needs git 2.44.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.
- Recordings made again at load 48 are byte for byte the same (no file of the original changed
  since); after the terminal repair and the last merge the four `w10_swt1_*` test files passed
  under load.
- `src/tests/fix-guarded.test.ts` was not run here (known to fail with this git).

## Waits

Windows process behaviour; a macOS run; the machine-dependent recording is Linux x64 only.

## Await points

Every `await` of the original is a `.await` of a started task, or `yield_now` for an
`await import`.

- `program`, `own`: the one command started.
- `start_app` (`run`): the retry after a failed load; `wizard.start`, `wizard.shutdown` (per
  attempt); `already_running`; `start_in_try`; `wizard.listen`; `lock.release`; the retry.
- `already_running`: the updater, `inspectLocalRuntimes`, the lock holder, `isTcpPortBusy` twice.
- `start_in_try`: `acquireRuntimeLock`; the lock holder when refused; `import` of bootstrap;
  `bootstrap`; the promise that never settles. `before_channel_connect`: `wizard.shutdown`.
- `retry_after_next_setup_save`: `waitForCompletion`, `startApp`.
- `run_setup_flow`: `import`, `runTerminalWizard`, `startApp`.
- `run_status_command`: updater, inspection, lock holder, both ports, `import`, the report.
- `run_kill_command`: updater, inspection, lock holder, `stopRuntimeProcesses`.
- `run_restart_command`: updater, inspection, lock holder, stop, the two port waits together, then
  the daemon or `startApp`. `supervise`, `run_daemon`: `daemon.start`, then until it stops.
- `create_cli_auto_updater`: two `import`s. `update_command`: updater, `checkForUpdate`,
  `inspectLocalRuntimes`, `performUpdate`, the notice. `version_info_command`: updater,
  inspection, `checkForUpdate`.
- `run_root_launcher`, `run_launcher_action`: the question, then the action.
- `sync`, `doctor`, `assets_local_setup`: `import`, the command. `unity_link`: two `import`s,
  `runUnityLink`. `run` (command groups): the group's own `run`.

- End: Thu Dec 31 12:42:37 UTC 2026

## Follow-up: W10-ENV1's environment wired

- Start: Fri Jan  1 00:23:37 UTC 2027

`index::run` does `environment::start_as_node()` first, as Node does before the launcher's own
steps start a child, and `environment::adopt` right after `prepare_environment`. `main.rs` does
both for `preset` on the route that does not go to Node. `start.rs` reloads with
`environment::reload`. `publish()`, its `set_var` and the second copy of the preparation
(`prepare_env`) are gone. `Cli::env` is the map that is laid.

The difference listed above until now, a reloaded environment that only this program's map
held, is gone.

Tests, each failing without its wiring:
- `tests/w10_swt1_cli.rs`: `a_name_of_the_dotenv_reaches_a_product_lookup`,
  `..._reaches_a_child`, `..._reaches_the_node_helper`. The helper is also handed the map with
  each skill import, so only what it was started with shows the wiring: the skill reads
  `/proc/self/environ`, on Linux only.
- `tests/w10_swt1_reload.rs`: a save through the real wizard, then a shared lookup and a child.

### Independent check of the follow-up

Both programs started through the real launcher, the children's environments noted by fake
programs: `doctor`, `status`, `version-info`, `update --check`, `unity-link`, `skill`, `metrics`,
`preset` on its three routes, a refused `start` with proxies, zones and repeated names in `.env`,
`supervise` (its child's environment and open-file limit), and a `start` through the setup wizard
with a key removed that the shell had too, a zone added to the file, a start that failed and one
that came up. Porting errors, repaired with tests that fail without the repair:

- The launcher's `STRADA_NODE_PATH` was never set, so a `.env` chose the Node of `doctor`, the
  updater and the helper, and children did not get it; a `STRADA_LAUNCHER_PATH` from outside was
  kept. `runNode` sets both. The value is `process.execPath`, as `sb-launcher` finds it.
- `doctor` gave its `node --version` the `.env`: a `NODE_OPTIONS` there made the Node check fail.
  It has the environment of the start now, as `process.versions.node` is of a Node that runs.
  `a_name_of_the_dotenv_reaches_a_child` measured this child; it asks `npm root -g` now.
- The wizard read the environment it was made with after a reload. A wizard that serves on after
  a failed start listed the providers of before the save. `SetupWizard::set_env`.
- A `HOME` that only the `.env` names did not move the configuration folder.

`sb_app::prepare` is gone: only a test called it.

Changes outside this unit's files, not only additive: `sb_launcher::strada::exec_path` is `pub`
and asks a Node linked under another name for its path; `WizardDeps::env` is shared and can be
replaced (`setup_wizard/*`, `terminal_wizard/*`); `RECORD-W10-ENV1.md` and `RECORD-W2-LAUNCH.md`
follow these two.

The child test asks `git` of `sync` now: `npm root -g` is handed the map, and passed without
`adopt`. With `adopt` out, the three `..._reaches_...` tests fail; with the old reload,
`w10_swt1_reload` fails.

Gates. At 5d3612d3, on a clean build: `cargo fmt --check`, workspace clippy with
`--all-targets -D warnings`, the provider-key test and the tests of sb-app, sb-log, sb-launcher,
sb-nodehost, sb-browser and sb-config passed; of the four shards, 0, 2 and 3 passed and 1 failed
only in `fix_guarded_rewrite_test` (3 tests, git older than 2.44). After that came a merge of
`feat/rust-next` (one test line), its rustfmt and the child test: `w10_swt1_cli`, clippy of sb-app
and fmt ran again.

- End: Fri Jan  1 02:49:07 UTC 2027
