# sb-app: unit W12-APP1 record

- Start: Sat Jan  2 11:41:18 UTC 2027

Unit W12-APP1: the open items of start, environment, Node path and updates.
Node 26.15.0, Linux. Recordings: `rust/fixtures/sb-app/W12-APP1/` and
`rust/fixtures/sb-proc/W12-APP1-doubled.*`.

| Item | Ended | Proof |
|---|---|---|
| M4.1 | repaired | `tests/w10_back1/lock.rs` `two_starts_that_share_a_port` (failed at round 11 without the repair; 100 rounds after it) |
| M15.3 | repaired | `scripts/native-binary.mjs` `proxiedFetch`; `w10_pkg1_install::the_download_goes_through_the_proxy_the_environment_names` |
| F485.1 | repaired | `scripts/native-binary.mjs` `storeDir`, `src/native.rs` `store_dir`; `w10_pkg1_install::an_update_of_the_npm_package_keeps_the_program_before` |
| W10-SWT1.2 | repaired | `w12_app1_node_version` (recording `node-version`) |
| W2-LAUNCH.4 | repaired | `RUNS_FROM_SOURCE` is gone from `src/lib.rs`; `launcher_replay`, `launcher_test` |
| F203.1 | repaired | `sb-daemon` `ProcessEnvSource`, read at each run; `w12_app1_env` |
| W1-PROC.8 | repaired | `EnvHost::system` takes `STRADA_NODE_PATH`; `w12_app1_node_path` |
| W10-ENV1.1 | repaired | `runtime_paths::set_env_var`, `ProcessEnv::process`; `w12_app1_env` (recording `env`) |
| W10-ENV1.7 | repaired | `runtime_paths::same_name`; `sb-extensions` `w12_app1_env_names` (Windows only, not run: see below) |
| W10-CMP3.7 | repaired (stack); already no difference (context) | `w12_app1_log_stack` (recording `log-stack`); context below |
| F47.3 | test added | `sb-instance` `setup_env_reload_test` (three daemon mode cases) |
| F86.3 | repaired (test helper) | `tests/common` `spawn`; `front_door::a_program_that_is_still_open_for_writing_is_started_once_it_is_closed` |
| W1-PROC.9 | run | `a_signal_that_is_refused` as root on Linux passed; noted in `RECORD-W1-PROC.md` |
| F117.2 | test added | `w12_app1_daemon_proxy` (fails with the global client in `direct_fetch`) |
| F3.18 | test added | the same test: one GET and one POST, operator token and bearer, nothing at the proxy |
| W1-PROC.5 | test added | `w12_app1_doubled_env` in `sb-proc` and `sb-providers` (both fail when the last value is kept) |
| F370.2 | test added | `w12_app1_root_deps` (recording `root-deps`): 27 options to the root, 18 to a delegate, on both sides |
| F471.1 | item does not hold | below |
| W10-TMS1.1 | repaired (recording) | `preset.json` case "set with a lock held by a host with a lone surrogate": lock time set 10 minutes ahead; only the input of the case changed |
| W10-CLI1.8 | test added, one difference repaired | `w12_app1_wire` (recording `wire`): request bytes and words for an answer, a cut one, none and a refusal; `w12_app1_errno` |
| F3.15 | test added | `w12_app1_budget_legacy` (fails without the migration, and when a row without an arrival time condemns its owner) |

## Notes on items

- **F471.1.** Nothing after `adopt` on the `preset` route reads the environment:
  `grep -rn "runtime_paths\|std::env\|env_var" rust/crates/sb-config/src/env_file
  rust/crates/sb-config/src/preset_cli.rs` prints nothing, the original's `preset` actions and
  `setup-env-persistence.ts` do not read `process.env`, and all 276 recorded runs of
  `preset_replay` pass with the call removed. No `.env` can make it visible, so no test can fail.
  The call is left.
- **W10-CMP3.7, context.** No `AppError` thrown on the start path carries a context: the
  `new AppError` of `src/core/bootstrap-*`, `src/index.ts`, `launcher.ts` and
  `stage-daemon.ts` pass none. The one that does (`provider-manager.ts`, `ProviderError`) is
  thrown for a chat, not at start.
- **W10-CLI1.8.** On a Linux without IPv6, connecting to an IPv4-mapped address fails with
  `EAFNOSUPPORT` in Node; Rust named it `UNKNOWN`. `sb-log` `node_fs` has the name now.
- **F3.15.** The item asks for a row of the test's own pid. The original uses the parent's pid,
  and with the own pid the wallet's heartbeat writes over the row before it is judged, so the
  parent's is used.
- **M15.3 / F485.1.** The item's files were made by W10-PKG1; this unit changed
  `scripts/native-binary.mjs`, `.github/workflows/publish-npm.yml` (where it looks for the
  program) and `w10_pkg1_install`. `RECORD-W10-PKG1.md` still says that `fetch` follows no proxy
  and that an update loses the program: both are closed here. `RECORD-W10-SWT1.md` still says the
  Node guard is left out and that no stack is logged: likewise.
- **F117.2 / F3.18.** The original's case addresses the dashboard as `[::ffff:127.0.0.1]` and
  fails on a machine without IPv6, this container included. The Rust test uses that address where
  the machine has it and `127.0.0.2` otherwise.

## Differences that stay

- A JavaScript stack cannot be had: `stack` holds the first line and one place name, and
  "Command failed" names the error `Error`.
- The native program now lives in `node_modules/.strada-native` beside the package;
  `npm uninstall -g` leaves that folder behind.
- A variable set while the program runs takes its place in name order in the environment handed
  to children, not at the end.

## Check

Found by the second reader, each repaired with a test that fails without it:

- `scripts/native-binary.mjs` named port 80 in the `Host` of an https request over the tunnel, and
  followed a redirect of a host that `NO_PROXY` names without the proxy:
  `sb-devtools` `w12_app1_native_proxy`.
- `replay_env_changes` wrote every change since the start again at each reload, so a variable that
  a save had removed came back: `sb-log` `w12_app1_replayed_once`.
- A skill's `TZ` did not change the zone of the process: `sb-log` `w12_app1_zone`.
- The boot stages after the skills read the environment from before them: `w12_app1_skill_boot`
  (recording `skill-env`).
- The portal (`WEB_TRUSTED_ORIGINS`, the environment of a check), Slack's connection (the proxy
  variables), the dashboard (`STRADA_AGENT_NAME`) and the providers (`OPENCODE_REASONING_EFFORT`,
  `OPENCODE_FIRST_RESPONSE_TIMEOUT_MS`, `OPENAI_MODEL`, `ANTHROPIC_*`, `CODEX_HOME` and the home
  folder, `PROVIDER_HEALTH_MAX_QUOTA_COOLDOWN_MS`, `PROVIDER_HEALTH_RECOVERY_WAIT_MS`) held the
  environment of the start; they now look it up when the original does: `w12_app1_live_env`. What
  the original reads as it builds a channel, a server or the health registry, all before the
  skills, is still read there.
- `sb-devtools` did not compile, `w10_boot2_host` failed, and clippy, the repo map and the
  wall-clock check refused files of this unit.

`w10_back1` fails here with and without this unit: on the base `ba438516` too, one campaign id is
drawn two places earlier on one side (20 rows differ at step 1).

## Not run here

- `cargo test -p sb-extensions --test w12_app1_env_names` needs Windows (the MSVC target is not
  installed).
- `w12_app1_env`, `w12_app1_node_path`, `w12_app1_daemon_proxy`, `w12_app1_wire`,
  `w12_app1_budget_legacy` and the doubled-name tests are Unix only.
- The closure in `compose/daemon.rs` that reads the environment for each deployment run is not
  driven by a test of its own.
- `xtask --test fix_guarded_rewrite_test` (3 tests) and `src/tests/fix-guarded.test.ts` (3 of 20)
  fail here: git is older than 2.44.

## Gates

Run on the unit's head with `feat/rust-next` at `ba438516` (already its base, nothing to merge).

- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `python3 ci/shard.py 0 4`: 3373 passed at first; `sb-app` `w10_back1` and `w10_cmp2_shadow`
  fail. Both were run on the base `ba438516` too and fail there: `w10_cmp2_shadow` reports the
  same 212 differences in its first scenario.
- `python3 ci/shard.py 1 4`: 4968 passed at first; only `xtask` `fix_guarded_rewrite_test` fails.
- `python3 ci/shard.py 2 4`: 5499 passed. `python3 ci/shard.py 3 4`: 4195 passed.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 4 passed.
- The `w12_app1_*` tests of `sb-app` and `preset_replay` under a load of about 20, and the
  doubled-name tests likewise: passed.

