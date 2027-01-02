- Start: Sat Jan  2 11:41:40 UTC 2027

# W12-BACK1: programs for backup and restore, and the way between the two engines

Linux, Node 26.15.0. Paths are under `rust/crates/` unless they start with `rust/`.

## Items

| Id | How it ended | Proof |
|---|---|---|
| F3.19 | repaired | `sb-app/src/data_commands.rs`: `__database-backup`, `__restore`, `__backup-roots`. `sb-app/tests/w12_back1_commands.rs` replays 28 cases of the original (`rust/fixtures/sb-app/W12-BACK1/commands.json`), an old-format archive among them. A backup and a restore by the built program: `sb-app/tests/w12_back1/runbook.sh`. Pointing `backup.sh` and `restore:db` at it is W10-FLIP1 |
| W10-BACK1.1 | test added; macOS not possible here | `STRADA_PROGRAM=<built strada> bash rust/crates/sb-app/tests/w12_back1/runbook.sh`: passed on Linux. macOS: the same command on a Mac. The service, container and pm2 steps need a machine with a system service, Docker or pm2 |
| W10-BACK1.2 | test run | Statement points, 1166 kills and 274 last-time kills, all the same. Sweeps below |
| W10-BACK1.3 | repaired | The delegate note's hash is named `<hash>` in `sb-app/tests/w10_back1/files.rs` and `sb-replay/node/crash.mjs`. Survey of `delegation`: 2 kills, 2 the same (both were "not reached" before) |
| F508.1 | test added | As W10-BACK1.1, the shell-install steps, both directions |
| F508.2 | test run | All points: 1166 statement kills and 769 file kills, all the same. Sweeps below |
| F507.1 | SWEEP-3 | Sweeps below |
| F168.3 | test added; one difference found and repaired | `SB_BACK1=goals` (`sb-app/tests/w10_back1/goals.rs`), also part of the default run. Difference below |
| W6-GOAL.6 | test added | `sb-goals/tests/interop.rs` with `rust/fixtures/sb-goals/W6-GOAL/driver.ts`, both ways, `integrity_check` included. It fails when the port writes no node error |
| F168.4 | test added | `sb-goals/tests/locked.rs` against `rust/fixtures/sb-app/W12-BACK1/locked.json` (6 cases). It fails with a `busy_timeout` of 1000 ms |
| F197.5 | repaired, the pointing left to W10-FLIP1 | As F3.19. `package.json` (`restore:db`), `docs/RUNBOOK.md`, the step of `RECORD-W10-BACK1.md` and the release acceptance (`sb-devtools` `scenarios.rs`) follow the flip; `RECORD-W10-BACK1.md` step 2 names the program's commands |

The program W10-FLIP1 points at is `node_modules/.strada-native/<version>/strada`, with the
command first: `strada __database-backup`, `strada __restore <arguments of restore.mjs>`,
`strada __backup-roots`.

## The difference F168.3 found

The original's start reads its configuration with `loadConfig()` and no override, which
keeps it. The port read it from a map, which keeps nothing, so `getCachedConfig()` had
nothing until a browser had opened a session. The dashboard finds `web-identities.db`
through it: until then `/api/monitor/dag` showed a browser with no identity a person's
task, where the original shows `{"dag":null}`. The start now keeps what it read
(`sb_config::config::config::load_process_config`; `sb-config/tests/process_config.rs`,
`SB_BACK1=goals`).

The same holds before the start and for the commands beside it: the root launcher, `status`,
`version-info`, `restart`, `supervise`, the updater and the doctor each ask for the one kept
configuration, so a warning of its reading is printed once
(`a_command_reads_its_configuration_once` in `sb-app/tests/w10_swt1_cli.rs`). The commands of
`storage_world.rs` read it once per process and keep nothing.

## Differences the check of the commands found

- `__backup-roots` with a relative `STRADA_HOME`: both roots start from the working directory,
  or from `STRADA_LAUNCH_CWD` (two recorded cases, `roots of a ... strada home`).
- A working directory that is gone: a relative root is refused with the original's words, where
  the port took it from `/` (`a_relative_path_is_refused_where_the_working_directory_is_gone`).
  `__backup-roots` prints the message without Node's stack.

The original has no `/goal status`: every word after `/goal` but `list` and `cancel` is a
goal of its own. The test reads the saved tree from the dashboard, `/api/goals?rootId=`.

## Sweeps

Linux, 4 kills at a time. None differed, failed, stuck or was not reached in any run below.

| Kinds | Points | Mode | Kills, all the same |
|---|---|---|---|
| `written` | `sql` | `kill` | 296 |
| `cancel` | `sql` | `kill` | 422 |
| `project` | `sql` | `kill` | 448 |
| `written`, `project`, `cancel` | `sql` | `kill-last` | 274 |
| `written`, `project`, `cancel` | `fs ` | `kill` | 385 + 384 = 769 (`SB_BACK1_PART=0/2`, `1/2`) |

A background command here stops after two hours: a job that was cut printed no result, is not
counted, and was run again. `written` and `cancel` at `sql` ran before the configuration repairs
(F168.3 and the check's), which touch no store; the others ran on the repaired build, before
`feat/rust-next` was merged.

F507.1:
F507

## Platform notes

- `rust/fixtures/sb-app/W12-BACK1/commands.json` is read with `sb_replay::load_here`.
- `sb-app/tests/w12_back1_commands.rs` is Unix only.
