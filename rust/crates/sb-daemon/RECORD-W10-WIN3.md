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
| scripts/native-binary.mjs `handOff` | (not a Rust file) | see "Not done" | — |

## Recorded on Windows

`rust/ci/record-windows.mjs` records the original for the preset, shell-command, task,
delegation, campaign, updater, exit-code and link-copy fixtures of these crates;
`<name>.windows.json` lies beside a fixture where the answers differ.

## Changed outside these crates

- `sb-replay/src/shadow/mod.rs`: `PATIENCE` exists on Windows too; the base did not build there.
