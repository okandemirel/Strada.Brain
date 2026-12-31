# W10-ENV1: .env values reach every crate that reads the environment

- Start: Thu Dec 31 06:48:50 UTC 2026

## What this unit does

The original's `dotenv.config` writes `process.env`, which is the process's own environment. The
port does the same with the map `sb_app::prepare_environment` builds: `environment::adopt` writes
it into the process environment, so child processes, the C library and library code see the
`.env` values, and `sb_log::runtime_paths::{env_var, env_var_os}` answer from it. Where Node
reads a variable itself while it starts, before any `.env`, the reader asks
`startup_env_var_os`: `NODE_EXTRA_CA_CERTS` (`sb-net`, the Telegram and Slack TLS set-up) and the
`NODE_USE_ENV_PROXY` start-up proxy of `sb-net`.

`environment::start_as_node` ports what Node does to itself at start and its children inherit
(`sb-proc/RECORD-W1-PROC.md`): descriptors above 2 are close-on-exec, the open-file limit is
raised. It is not for a command handed to Node with `exec`, which must keep the descriptors.

## Lines the other units add

`main.rs` (W10-SWT1), on a route that runs in this program and before any thread is started (the
logger, the runtime, the first date, the first read of a cached value), not on `Route::Node`:

```rust
let (_, env) = sb_app::prepare_environment(runtime_paths::process_env(), root, &all)?;
sb_app::environment::start_as_node();
// SAFETY: no other thread is running yet.
#[allow(unsafe_code)]
unsafe {
    sb_app::environment::adopt(&env)
};
```

`env` is then the `HostOptions::env` of the composition (W10-BOOT2); its constructor needs
nothing else from this unit. Until `main` has these lines the program behaves as before.

## Files

- `rust/crates/sb-app/src/environment.rs`: 75 lines
- `rust/crates/sb-app/tests/w10_env1_replay.rs`: 199 lines
- `rust/crates/sb-app/tests/w10_env1_process.rs`: 52 lines
- `rust/crates/sb-app/tests/w10_env1_reads.rs`: 166 lines
- `rust/fixtures/sb-app/W10-ENV1/record.ts`: 145 lines
- `rust/fixtures/sb-app/W10-ENV1/env.json`: 11 lines
- `rust/fixtures/sb-app/W10-ENV1/ported-tests.txt`: 16 lines
- `sb-app/src/lib.rs`: `prepare_environment`; `prepare` calls it.

## Changes in other crates

Additive, `sb-log/src/runtime_paths.rs`: `lay_env`, `env_var`, `env_var_os`,
`startup_env_var_os`; `process_env` and `home_dir` include what was laid.

Environment reads only, now through those lookups: `sb-retrieval` (`env_helpers`, the vault
watchers), `sb-workspace` (`lease_copy_excludes`), `sb-instance` (`daemon_mode`), `sb-budget`
(`budget_config_store`), `sb-net` (`env_proxy`, `connect`, `limiter`), `sb-channels` (Telegram
and Slack TLS), `sb-learning` (`tool_failure_archive`), `sb-goals`
(`decomposition_failure_archive`), `sb-browser`, `sb-providers` (catalog path, `cli_process`),
`sb-codeintel` (prompt generator, API sync), `sb-engine` (`setup/prompt`).

`sb-devtools` (`audit_env_coverage`): the pattern of Rust reads knows the new lookups.

W10-BOOT2 was merged from `claude/rust-composition-root-avtnql`; nothing in it was changed.

## Who still asks `std::env`, and why

The list is `ALLOWED` in `tests/w10_env1_reads.rs`; the test fails on any other product file. It
holds the lookups themselves, `adopt`, the launcher and scripts that load no `.env` (`main.rs`,
`sb-launcher`, `sb-backup` restore), two names no `.env` sets (the Windows drive folder, the host
name), `sb-js` for `TZ` (below `sb-log`), and the files that copy the whole environment for a
child or a store, after `adopt`.

## Left out or not proven

- A skill's environment (`sb_extensions::env::ProcessEnv`, the port of the env injector's writes
  to `process.env`) is a copy of its own: `env_var` readers do not see what a skill sets. This is
  how the ports below already stood; it is not an `.env` value.
- `sb-js` keeps the zone it reads first, so `adopt` has to come before the first date.
- Windows: names are compared as written; nothing was run there.
- macOS: nothing was run there. `record.ts` needs `openssl`; the limit search of
  `start_as_node` differs from Linux only there.

## Await points

None: no function of this unit is async, and no await was added or removed.
