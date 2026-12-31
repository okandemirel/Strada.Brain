# W10-ENV1: .env values reach every crate that reads the environment

- Start: Thu Dec 31 06:48:50 UTC 2026

## What this unit does

The original's `dotenv.config` writes `process.env`, so every reader and every child sees the
`.env` values. The port lays the map `sb_app::prepare_environment` builds over the process
environment, in `sb_log::runtime_paths`. The process's own environment is never changed
(`rust/clippy.toml` bans `set_var`): readers ask `env_var`, `env_var_os`, `env_vars`,
`process_env` or `home_dir`; a child that inherits is given the difference by `apply_env`.
`sb-js`, which is below `sb-log`, is told a `.env`'s `TZ` by `set_process_tz`.

Where Node reads a variable itself while it starts, before any `.env`, the reader asks
`startup_env_var_os`: `NODE_EXTRA_CA_CERTS` (`sb-net`, the Telegram and Slack TLS set-up), the
`NODE_USE_ENV_PROXY` start-up proxy of `sb-net`, and `scripts/restore.mjs`'s temp folder.

`environment::start_as_node` ports what Node does to itself at start and its children inherit
(`sb-proc/RECORD-W1-PROC.md`): descriptors above 2 are close-on-exec, the open-file limit is
raised. It is not for a command handed to Node with `exec`, which must keep the descriptors.

The original loads a `.env` a second time, when the setup wizard has saved one
(`reloadEnvAfterSetup` in `index.ts`): `environment::reload`. Three values are read as their
module is imported and keep the first load: `PROVIDER_MIN_REQUEST_INTERVAL_MS` (the limiter asks
`loaded_env_var_os`), and `OPENCODE_MAX_TOKENS` and `OPENCODE_CONTEXT_WINDOW`, which
`sb-providers` takes from the map its caller gives: after a reload that map holds the new values.
That difference is not ported.

## Lines the other units add

`main.rs` (W10-SWT1), on a route that runs in this program and before the first date is made or
a cached value read, not on `Route::Node`:

```rust
let (_, mut env) = sb_app::prepare_environment(runtime_paths::process_env(), root, &all)?;
sb_app::environment::start_as_node();
sb_app::environment::adopt(&env);
```

The start command, after each `SetupWizard` save, where `index.ts` calls `reloadEnvAfterSetup`
(the path is `resolve_dotenv_path`, the keys the wizard's removed ones):

```rust
sb_app::environment::reload(&mut env, &path, &removed_keys)?;
```

`env` is the `HostOptions::env` of the composition (W10-BOOT2); its constructor needs nothing
else from this unit. Until `main` has these lines the program behaves as before.

## Files

- `rust/crates/sb-app/src/environment.rs`: 98 lines
- `rust/crates/sb-app/tests/w10_env1_replay.rs`: 260 lines
- `rust/crates/sb-app/tests/w10_env1_process.rs`: 53 lines
- `rust/crates/sb-app/tests/w10_env1_reads.rs`: 174 lines
- `rust/fixtures/sb-app/W10-ENV1/record.ts`: 193 lines
- `rust/fixtures/sb-app/W10-ENV1/env.json`: 14 lines
- `rust/fixtures/sb-app/W10-ENV1/ported-tests.txt`: 19 lines
- `rust/crates/sb-log/src/runtime_paths.rs`: 393 lines
- `sb-app/src/lib.rs`: `prepare_environment`; `prepare` calls it.

## Changes in other crates

Additive: `sb-log/src/runtime_paths.rs` (`lay_env`, `env_var`, `env_var_os`, `env_vars`,
`apply_env`, `startup_env_var_os`, `loaded_env_var_os`; `process_env` and `home_dir` answer from
what was laid), `sb-js/src/date` (`set_process_tz`), `sb-proc/Cargo.toml` (needs `sb-log`).

Environment reads only, now through those lookups: `sb-retrieval` (`env_helpers`, the vault
watchers), `sb-workspace` (`lease_copy_excludes`, `lease_head_log`, lease `replay`),
`sb-instance` (`daemon_mode`), `sb-budget` (`budget_config_store`), `sb-net` (`env_proxy`,
`connect`, `limiter`), `sb-channels` (Telegram and Slack TLS, the Slack app's environment),
`sb-learning` (`tool_failure_archive`), `sb-goals` (`decomposition_failure_archive`),
`sb-browser`, `sb-providers` (catalog path, `cli_process`), `sb-codeintel` (prompt generator,
API sync, git), `sb-engine` (`setup/prompt`), `sb-extensions` (`env`), `sb-nodehost` (MCP
client), `sb-proc` (`host/system`), `sb-unity` (`assets_local/machine`), `sb-verify`
(`write_judge`), `sb-tools` (`shell_sensitive_paths`: the home folder), `sb-backup` (restore),
`sb-log` (host name).

Children that inherit, now given `apply_env`: `sb-acceptance`, `sb-campaign` (`git_run`),
`sb-codeintel` (`process`), `sb-nodehost` (helper), `sb-providers` (`cli_process`), `sb-rt`
(`process_start_time`), `sb-toolset` (version probe).

`sb-devtools` (`audit_env_coverage`): the pattern of Rust reads knows the new lookups.

W10-BOOT2 was merged from `claude/rust-composition-root-avtnql`; nothing in it was changed.

## The guard

`tests/w10_env1_reads.rs` fails when a product file asks `std::env` for variables and is not in
`ALLOWED` (the lookups, the launcher's `main.rs` and `sb-launcher`, the Windows drive folder,
`sb-js` for `TZ`), or starts a child without `apply_env`, `env_clear` or `env_vars` and is not in
`UNCHANGED_CHILDREN` (the hand-over to Node, the launcher, the restore script). The reasons stand
beside the names.

## Left out or not proven

- A skill's environment (`sb_extensions::env::ProcessEnv`, the port of the env injector's writes
  to `process.env`) is a copy of its own: the lookups do not see what a skill sets. This is how
  `sb-extensions` already stood (`env.rs`: the injector changes its own vector); it is not an
  `.env` value.
- A library that asks the process itself (a TLS root folder, a proxy variable) does not see a
  `.env` value; which of the dependencies do so was not searched.
- `sb-js` keeps the zone it reads first, so `adopt` has to come before the first date.
- The recorded case `what a child is left` (`w10_env1_process.rs`) depends on the system's limit
  calls; it asks only whether descriptor 5 is closed and the limit raised.
- Windows: names are compared as written; nothing was run there.
- macOS: nothing was run there. `record.ts` needs `openssl`; the limit search of `start_as_node`
  differs from Linux only there.
- This machine has git 2.43: `xtask --test fix_guarded_rewrite_test` (3 tests) and
  `src/tests/fix-guarded.test.ts` (3 of 20) fail here for that reason.

## Await points

None: no function of this unit is async, and no await was added or removed.
