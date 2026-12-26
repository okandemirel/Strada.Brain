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

## Waits for other machines

- launchd and systemd restarts.
- Windows: the shell and `taskkill` paths of `process.rs`, the IPC shutdown message, the PowerShell listing
  (its text is parsed in the recorded cases, never produced), and `gateway/daemon/system.rs` is Unix only.
- macOS: the tests are to be run again there.

## Await points (the original's; the port keeps them)

`auto-updater.ts`: fetchPublishedVersion 2, runPostUpdateHealthCheck 3, installProjectDependencies 1, resolveProcessCwd 3,
detectRunningLocalRuntimes 3, inspectLocalRuntimes 1, getPostUpdateNotice 1, refreshSourceLauncherBindings 2,
resolveGitUpstream 1, checkForUpdate 8, performUpdate 2, pulledRevision 1, uncommittedEdits 1, abortUnfinishedMerge 2,
performGitUpdate 28, performNpmUpdate 11, init 0, requestImmediateCheck 1, runUpdateCheck 1.
`launcher.ts`: promptLauncherAction 1. `daemon.ts`: start 0, stop 0. `supervisor-death.ts`: announceSupervisorDeath 1.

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
  millisecond by its own lists; the clock of `record-edges.ts` orders them by age, so a seed that makes two meet can differ.
- `tests/upd_crash.rs`: the updater killed before each durable write of six runs (63 kills), then started again by the
  port and by the original on the same files.
- Ported test cases: `ported-tests-updater.txt`, `ported-tests-rest.txt`, indexed by `ported-tests.txt`.
