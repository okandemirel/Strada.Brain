# Port record W10-UPD1

- Start: Sat Dec 26 01:18:27 UTC 2026

## Files

| Original | Port (`rust/crates/sb-app/src`) |
| --- | --- |
| `core/auto-updater.ts` (2126) | `core/auto_updater/{mod,process,runtime_inspect,lock,records,scheduler,error,js,hooks}.rs`, `source/{git,npm_global,npm_local}.rs` (about 3560) |
| `core/update-history.ts` | `core/update_history.rs` (281) |
| `core/channel-activity-registry.ts` | `core/channel_activity_registry.rs` (113) |
| `core/launcher.ts` | `core/launcher.rs` (220) |
| `core/boot-report.ts` | `core/boot_report.rs` (1194) |
| `gateway/daemon.ts` | `gateway/daemon.rs` (419), `gateway/daemon/system.rs` (251) |
| `gateway/supervisor-death.ts` | `gateway/supervisor_death.rs` (178) |

`core/crash.rs` holds the named points of the crash proof; without the `test-hooks` feature they are empty.
`sb-replay` is an optional dependency that only `test-hooks` turns on. No lower crate changed.

## Declared for a later unit

`sb_app::gateway::daemon::SHUTDOWN_IPC_MESSAGE` (`core/shutdown-handlers.ts`): W10-BOOT2 uses this one.

## Left out

- W10-21: `AutoUpdater.getChannel` and `Daemon.getRestartCount`. `grep -rnw "getChannel\|getRestartCount" src --include=*.ts`
  finds the two definitions and three assertions of `gateway/daemon.test.ts`.
- W10-34: one implementation of the runtime command filter for the `ps` and PowerShell listings.

## Differences

- `UpdateCheckResult` (`sb-contracts`) holds text: a `version` in the remote `package.json` that is not a string is
  handed out as its text, where the original hands out the value.
- `ChannelActivityRegistry`'s `maxEntries` is an integer.

## Not done

- The launcher's menu takes a `Prompt`; the adapter over the real standard input belongs to composition.
- The crate is not wired into the binary. Composition gives `SystemHost` the path of `node` as `exec_path`.

## Removed from a recorder

- `record-updater.ts` has no case with a numeric remote `version` (the first difference above).

## Waits for other machines

- launchd and systemd restarts.
- Windows: the shell and `taskkill` paths of `process.rs`, the IPC shutdown message, the PowerShell listing
  (its text is parsed in the recorded cases, never produced), and `gateway/daemon/system.rs` is Unix only.
- macOS: the tests are to be run again there.

## Await points

Counted in the original, closures on their own, and compared with the port by reading both. An `.await` of the port on a
body it calls inline (`check_body`, `apply_git`, a `try` block) is not one of them.

| Function | Awaits | Port |
| --- | --- | --- |
| `fetchPublishedVersion` | 2 | `fetch_published_version` |
| `runPostUpdateHealthCheck` | 3 | `run_post_update_health_check` |
| `installProjectDependencies` | 1 | `install_project_dependencies` |
| `resolveProcessCwd` | 3 | `resolve_process_cwd` |
| `detectRunningLocalRuntimes` | 3 | `detect_running_local_runtimes`; also awaits the inspector the original returns |
| `inspectLocalRuntimes`, `getPostUpdateNotice` | 1 each | same names |
| `refreshSourceLauncherBindings` | 2 | `refresh_source_launcher_bindings` |
| `resolveGitUpstream` | 1 | `resolve_git_upstream` |
| `checkForUpdate` | 8 | 6 in `check_git`, 2 in `check_npm` |
| `performUpdate` | 2 | `perform_update` |
| `pulledRevision`, `uncommittedEdits` | 1 each | same names |
| `abortUnfinishedMerge` | 2 | `abort_unfinished_merge` |
| `performGitUpdate` | 20 | `perform_git_update` and `apply_git` |
| its `popStash`, `rollbackTo`, `rollBack` | 2, 3, 3 | `pop_stash`, `rollback_to`, `roll_back_git` |
| `performNpmUpdate` | 8 | `perform_npm_update` |
| its `rollbackCommand`, `rollBack` | 2, 1 | `roll_back_install`, `roll_back_npm` |
| `requestImmediateCheck`, `runUpdateCheck` | 1 each | `request_immediate_check`, `run_update_check` |
| `init` | 0 | `init` |
| `promptLauncherAction` | 1 | `prompt_launcher_action` |
| `Daemon.start`, `Daemon.stop` | 0 | `start`, `stop` |
| `announceSupervisorDeath` | 1 | `announce_supervisor_death` |

## Proof

- `rust/fixtures/sb-app/W10-UPD1/updater.json` (`record-updater.ts`, `drive.ts`): 290 scripted runs on git, npm-global and
  npm-local installs; replayed by `tests/upd_replay.rs`.
- `system.json` (`record-system.ts`): 174 cases of process listings, the death marker and Telegram notice, a real crash
  loop under the supervisor, boot reports; replayed by `tests/upd_replay_system.rs`.
- `signals-linux.json`: a real child ended by each signal (19 cases). The signals and their names are the system's own,
  so it is replayed on Linux only. `tests/upd_edges.rs` is Linux only too: file modes, links and process identity.
- One ported lock case (wall clock stepped) reads `/proc` and is Linux only.
- `edges.json` (`record-edges.ts`): 453 cases of locks of every shape, copied packages with links and modes, odd git output,
  delayed commands under a fake clock, and really spawned commands with deadlines; replayed by `tests/upd_edges.rs`.
- `around.json` (`record-around.ts`): 698 cases of the daemon over a scripted `fork`, the launcher's choices, menu and
  prompt, boot reports with a dependency scan and a connected bridge, versions and update sentences; replayed by
  `tests/upd_around.rs`.
- Each recorder takes `SB_SEED` for other random inputs. Node orders timers of different delays that fall due in the same
  millisecond by its own lists; the clock of `record-edges.ts` orders them by age. Seed 7 differed in one case, which is
  taken to be that (not confirmed against real Node timers).
- `tests/upd_crash.rs`: the updater killed before each durable write of six runs (63 kills), then started again by the
  port and by the original on the same files.
- Every original test case, ported or left with the reason: `ported-tests.txt` (198 ported, 1 left).

## Gates

On Linux with Node 26.15.0, after merging `feat/rust-port`: `cargo fmt --check` and
`cargo clippy --all-targets -- -D warnings` pass; `npx vitest run src/tests/provider-key-literals.test.ts` passes.
`cargo test --no-fail-fast` has one failing target, outside this unit and equal to `feat/rust-port`:
`sb-devtools --test recorded_tools_test`, where `tar` names itself `tar:` and the recording holds `/usr/bin/tar:`.

- End: Sat Dec 26 03:54:01 UTC 2026
