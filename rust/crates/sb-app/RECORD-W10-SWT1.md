- Start: Thu Dec 31 06:48:07 UTC 2026

# W10-SWT1: the root commands in Rust, behind `STRADA_ENGINE=rust`

`STRADA_ENGINE` unset or `node` goes through `sb-door` exactly as before. `rust` runs
`sb_app::index::run`: the launcher's preparation, then what `src/index.ts` does.

## Files

| original | port | lines |
|---|---|---|
| `src/index.ts` 1-496 | `src/index/mod.rs`, `args.rs`, `modules.rs` | 428, 499, 348 |
| `src/index.ts` 497-805 | `src/index/start.rs` | 651 |
| `src/index.ts` 806-862 | `src/index/launcher.rs` | 148 |
| `src/index.ts` 863-894 | `src/index/update.rs` | 257 |
| `src/index.ts` 895-1093 | `src/index/process.rs` | 439 |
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
- W10-BOOT2: merged, nothing changed in it. Its record had no `End:` line when merged.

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

- Skill and tool modules are not imported (`NoToolModules`, `NoSttModules`): W10-BOOT2's own gap.
- Failure log lines carry no stack; `error.context` is not logged.
- The environment the setup wizard reloads stays in the program's own map; programs started later
  get it from there, `std::env` keeps the values of the start.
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
  not available in this build of Strada.Brain".

## Windows

The root commands are not built into Windows yet: `STRADA_ENGINE=rust` changes nothing there.
`preset` runs in Rust through the door as before, and the door cannot yet start Node, so no
fallback to Node is promised. All process behaviour on Windows waits, and nothing of this unit
has been compiled for Windows.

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
