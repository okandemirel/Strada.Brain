# W10-ENV1: .env values reach every crate that reads the environment

- Start: Thu Dec 31 06:48:50 UTC 2026

## What this unit does

The original's `dotenv.config` writes `process.env`, so every reader and every child sees the
`.env` values. The port lays the map `sb_app::prepare_environment` builds over the process
environment, in `sb_log::runtime_paths`. The process's own environment is never changed
(`rust/clippy.toml` bans `set_var`): readers ask `env_var`, `env_var_os`, `env_vars`,
`process_env` or `home_dir`; a child that inherits is given the difference by `apply_env`.
`sb-js`, which is below `sb-log`, is told a `.env`'s `TZ` by `set_process_tz`, again at a reload.
Once a `.env` was laid `sb-config` loads none of its own (`loaded_env`): the original resolves the
path and asks for `DOTENV_KEY` once, before the file is read.

Where Node reads a variable itself while it starts, before any `.env`, the reader asks
`startup_env_var_os`: `NODE_EXTRA_CA_CERTS` (`sb-net`, the Telegram and Slack TLS set-up), the
`NODE_USE_ENV_PROXY` start-up proxy of `sb-net`, and `scripts/restore.mjs`'s temp folder.

`environment::start_as_node` ports what Node does to itself at start and its children inherit
(`sb-proc/RECORD-W1-PROC.md`): descriptors above 2 are close-on-exec, the open-file limit is
raised. It is not for a command handed to Node with `exec`, which must keep the descriptors.

The original loads a `.env` a second time, when the setup wizard has saved one
(`reloadEnvAfterSetup` in `index.ts`): `environment::reload`. Three values are read as their
module is imported and keep the first load: `PROVIDER_MIN_REQUEST_INTERVAL_MS` (the limiter asks
`loaded_env_var_os`), and `OPENCODE_MAX_TOKENS` and `OPENCODE_CONTEXT_WINDOW` (`opencode.rs` asks
`loaded_env`, and the map its caller gives where nothing was laid).

Playwright runs in the original's process and in the port in one of its own. `sb-browser` starts
that driver itself, with `apply_env`: `PlaywrightServer::launch` takes no environment.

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
- `rust/crates/sb-app/tests/w10_env1_reads.rs`: 181 lines
- `rust/fixtures/sb-app/W10-ENV1/record.ts`: 193 lines
- `rust/fixtures/sb-app/W10-ENV1/env.json`: 14 lines
- `rust/fixtures/sb-app/W10-ENV1/ported-tests.txt`: 19 lines
- `rust/crates/sb-app/tests/w10_env1_heldout.rs`, `rust/fixtures/sb-app/W10-ENV1/heldout.ts` and
  `heldout.json`: 33 cases of the independent check, a `.env` of any shape and reloads
- `rust/crates/sb-browser/tests/driver_environment.rs`,
  `rust/crates/sb-providers/tests/opencode_after_reload.rs`
- `rust/crates/sb-log/src/runtime_paths.rs`: 411 lines
- `sb-app/src/lib.rs`: `prepare_environment`; `prepare` calls it.

## Changes in other crates

Additive: `sb-log/src/runtime_paths.rs` (`lay_env`, `env_var`, `env_var_os`, `env_vars`,
`apply_env`, `startup_env_var_os`, `loaded_env_var_os`, `loaded_env`; `process_env` and `home_dir` answer from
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
  `.env` value. Searched in the sources of the dependencies: `reqwest` is built without its proxy
  look-up, `rmcp` asks only for a zone (`jiff`), and `playwright-rs` looks for its driver
  (`PLAYWRIGHT_DRIVER_PATH`, `npm root`, `which node`) in the process's own environment.
- A date written before `adopt` has the zone the program was started with; `adopt` has to come
  before the first one. A logger keeps the zone it was made with.
- The Node helper and the Playwright driver stand for code that the original runs in its own
  process. Node reads `NODE_OPTIONS` or `NODE_EXTRA_CA_CERTS` of a `.env` when they start; in the
  original it had started before the `.env` was loaded.
- SQLite asks the process itself for `SQLITE_TMPDIR` and `TMPDIR`. The databases keep their
  temporary data in memory (`temp_store = memory`), so only one that sets no such pragma differs.
- A name of the process's environment that is not UTF-8, or that stands there twice, was compared
  by hand only: `tsx` ends on the first. Node's `process.env` does not list a name that is not
  UTF-8, `process_env` lists it with U+FFFD; an inheriting child gets that form on both sides. A reader gets the first value of a name; a child of Node
  gets both entries, one of the port may get one.
- The recorded case `what a child is left` (`w10_env1_process.rs`) depends on the system's limit
  calls; it asks only whether descriptor 5 is closed and the limit raised.
- Windows: names are compared as written; nothing was run there.
- macOS: nothing was run there. `record.ts` needs `openssl`; the limit search of `start_as_node`
  differs from Linux only there.
- This machine has git 2.43: `xtask --test fix_guarded_rewrite_test` (3 tests) and
  `src/tests/fix-guarded.test.ts` (3 of 20) fail here for that reason.

## Await points

None: no function of this unit is async, and no await was added or removed.

## Gates

Linux, Node 26.15.0, on the head that holds `feat/rust-next` at bde3a35a and W10-BOOT2 at
7c9d970b. Both moved on while the tests ran (`feat/rust-next` by W10-NODE1); a text merge of
either has no conflict and adds no line the guard looks for. Not tested together.

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- `ci/shard.py 0 4` to `3 4`: 4893, 4293, 4178 and 4048 tests passed. One program fails for
  good, `xtask --test fix_guarded_rewrite_test` (3 tests, git 2.43).
- `src/tests/provider-key-literals.test.ts`: 3 passed.
- `env.json` and `heldout.json`, recorded again while the tests loaded the machine: the same
  bytes.

- End: Thu Dec 31 09:38:08 UTC 2026
