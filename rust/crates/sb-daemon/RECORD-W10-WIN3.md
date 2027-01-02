# W10-WIN3: Rust on Windows, the daemon, the campaign and the start-up

- Start: Fri Jan  1 15:41:12 UTC 2027

## The original's win32 branches in the files these crates port

Paths: TypeScript under `src/`, Rust under `rust/crates/`.

| TS | Rust | State | Checked on Windows by |
|---|---|---|---|
| index.ts (root commands, wrapper, `supervise`) | sb-app/src/index/{mod,process}.rs | built for Windows (was Unix only); the checkout's `strada` under Git Bash is a `posix` wrapper | w10_cli1_*, w10_win3_wrapper |
| index.ts:896 `warnIfWindows` | sb-app/src/index/process.rs | same | preset replay |
| gateway/daemon.ts:98 (stop message, and `fork`) | sb-app/src/gateway/daemon/system_windows.rs, core/shutdown_handlers/system.rs | new: job as libuv's, kill read as its signal, exit codes unsigned, SIGINT heard throughout, the message over a named pipe | w10_win3_supervisor |
| core/terminal-wizard.ts:608-622 `cmd /c start` | sb-app/src/core/terminal_wizard/ | same (arguments verbatim) | w10_win3_wrapper::a_detached_program_gets_verbatim_arguments |
| core/setup-wizard (folder browser, static files) | sb-app/src/core/setup_wizard/ | real paths as Node gives them; static files under the root with `\` | wizard tests |
| core/auto-updater.ts:309,563,613,2033,2074 | sb-app/src/core/auto_updater/ | same; links are copied and removed as Node does them | updater replays, copy-links fixture |
| daemon/deployment/bounded-process.ts:52-110 | sb-proc (W10-WIN1), sb-daemon deploy | same | deployment tests |
| daemon/triggers/file-watch-trigger.ts (`sep`) | sb-daemon/src/daemon/triggers/file_watch_trigger.rs | same | file_watch_trigger_real_watcher_test |
| campaign/campaign-manager.ts:11283 | sb-campaign project_repo.rs | same; real paths without `\\?\` | campaign worlds |
| campaign/campaign-manager.ts:11308-11384 (containment, discovery) | gdd_repository.rs, delivery/gdd.rs | repaired: segments split on `\`, `~/` reads `USERPROFILE` | W9-CAM2 modules and manager |
| campaign git probes, fingerprint | git_run.rs, fingerprint.rs | `git` looked for in the call's folder first; links read as made; file times round as Node's | tests_win3 |
| core/runtime-unity-project.ts, runtime-lock.ts, process-start-time.ts | sb-app runtime inspection | ported by W10-UPD1 | updater replays |
| campaign/playthrough-verdict.ts:31-33 (`path.join` constants) | sb-acceptance/src/campaign/playthrough_verdict.rs | repaired: `\` on Windows | W9-CAM4 part3 |
| gateway/daemon.ts `nameAsTheApp` (from the base, Unix only there) | sb-app/src/main.rs | not called: Windows' listing of running runtimes finds none by command line | preset replay |
| scripts/native-binary.mjs `handOff` (the port's own) | same file | the win32 refusal is gone; the waiting Node also holds through Ctrl+Break | w10_pkg1_install |

## Recorded on Windows

`rust/ci/record-windows.mjs` records the original for the preset, shell-command, task,
delegation, campaign, updater, command-line, start-up, setup-wizard, logger, exit-code and
link-copy fixtures of these crates;
`<name>.windows.json` lies beside a fixture where the answers differ.

## Changed outside these crates

- `sb-replay/src/shadow/mod.rs`: `PATIENCE` exists on Windows too; the base did not build there.
- `sb-replay/node/record.mjs`: hands the `sh` shim's path to the recorders.
- `sb-log/src/logger/mod.rs`: a log line ends with `\r\n` on Windows, on the console and in the
  file, as winston's `os.EOL`; `tests/common/mod.rs` there reads the Windows recording.
  `logger/file.rs`: on Windows the log's folder is named with `\`, as Node resolves it.
- `sb-acceptance/src/campaign/playthrough_verdict.rs`: the two verdict paths, as above.
- `sb-retrieval/src/vault/watcher/native.rs` (another unit's crate): on Windows the target of a
  followed link is not watched. The original reports no change to it
  (`sb-app/W10-BOOT1/check.windows.json`), and the file trigger runs over this watcher.

## Tests that are Unix only (`cfg(unix)` on the test, never on a file)

| Tests | Why | What checks it on Windows |
|---|---|---|
| sb-daemon validate_script_path_test (2), readiness_checker_test (1), deployment_executor_realfs_test (3) | a script without the execute bit | the `on_windows_*` tests beside them: a missing bit is accepted, a script that cannot start fails |
| sb-app w10_swt1_cli `kill_stops_a_supervisor_and_the_runtime_it_started` | `strada kill` is not available on Windows | `status` asserts the warning; w10_win3_supervisor stops the supervisor's child |
| sb-app w10_env1_process (2) | an inherited descriptor and `ulimit` | nothing: Windows has neither |
| sb-tasks executor_replay, the case of a `git` that answers nothing | the stand-in is a shell script killed by signal | nothing |
| sb-app w10_cli1_sigint | reads a Unix signal disposition | the `raiseAfterLooks` cases of cli1_replay |
| sb-app prepare_home_test | a `HOME` in `.env` moves the home folder; Windows reads `USERPROFILE` | w10_env1_heldout without `STRADA_HOME` |
| sb-app w10_pkg1_install (1, and the signal and mode assertions) | SIGTERM and a 0755 mode | the other tests of the file |

Tests that were Unix only on the base (PTY, `ps`, signal tests) keep their `cfg(unix)`.

## Known

- `xtask --test fix_guarded_rewrite_test` (3 tests) and 3 tests of `src/tests/fix-guarded.test.ts`
  fail on the Linux machine used, whose git is older than 2.44; not from this unit.
- The four `sb-testkit` golden runs fail on Linux on any day but 2027-01-01: their recordings,
  made on the base, hold that date.
- `sb-agent/tests/ported_ag2_turns_messages.rs`, as merged from `feat/rust-next`, uses
  `std::os::unix` and does not build for Windows; not a crate of this unit.
