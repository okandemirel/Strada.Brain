- Start: Sat Jan  2 09:08:53 UTC 2027

# Port record: W11-COMPACT1 (first-run rehearsal and provider smoke)

## Files

| Original (lines) | Rust (lines) | `strada-dev` command |
|---|---|---|
| `scripts/ci/first-run-rehearsal.mjs` (299) | `src/scripts/ci/first_run_rehearsal.rs` (572) | `first-run-rehearsal` |
| `scripts/provider-smoke.mjs` (219) | `src/scripts/provider_smoke.rs` (456) | `provider-smoke` |

Tests: `tests/first_run_rehearsal_test.rs`, `tests/provider_smoke_test.rs` (its own `main`: each case
runs in a copy of the test program, as the logger and the `.env` are read once a process).

The compaction replay and the bench gate were dropped by the owner and are not ported.

## What the port calls instead

- `npx tsx src/index.ts doctor`: the `strada` binary beside `strada-dev` (or `STRADA_DEV_BINARY`),
  with `doctor`, the same folder and the same environment. Which engine answers is the binary's
  choice, as for the other smokes: `STRADA_ENGINE=rust` for the native one.
- `setup-env-persistence.ts` imported by a child `tsx --eval`: `sb_config::env_file::persist_setup`,
  in the process.
- `dist/config/config.js`, `core/provider-config.js`, `agents/providers/provider-registry.js`,
  `utils/logger.js`: `sb-config`, `sb-app`'s `core::provider_config`, `sb-providers`, `sb-log`.
- `doctor`, the persistence, `fetch` and the console are handed to the modules by `main.rs`.

## Changes to lower crates (additive)

- `sb-proc`: `exec_file_buffered`, `execFile` with the caller's `maxBuffer` (the rehearsal's is
  20 MiB).
- `sb-budget`: `tests/billed_call_tripwire_test.rs` allows the one provider call of
  `provider_smoke.rs`.
- `sb-devtools` now depends on `sb-app`, and on `sb-config` outside tests too.

## Await points

| Original async function | In the port |
|---|---|
| `doctor` | `doctor`: awaits the child |
| `unityProject` | `unity_project`: awaits `git init` |
| `main` (rehearsal) | `rehearsal`, which awaits `unity_project`, then `rehearse`: `doctor`, the persistence (`write_config`), `doctor` |
| `missingTool`, `parseArgs`, `step` | `fn`s |
| the smoke's top level | `run`, a `fn`; its waits are `walk` and `probe`, which await each `provider.chat` in turn inside `sb_rt::run` |
| the four `importDist` awaits | no counterpart: the code is linked in |

## Left out

- The four dynamic imports of the smoke and the `REHEARSAL_*` variables of the persistence child:
  the code is linked in. Proof: `grep -n "importDist\|REHEARSAL_" scripts/provider-smoke.mjs
  scripts/ci/first-run-rehearsal.mjs` finds only those.

## Checks that change meaning

- The `dist/` check of the smoke is kept with its text, although the binary loads nothing from it.
- With no `doctor` program the original marks all three steps NOT RUN (its persistence needs `npx`
  too); here the persistence runs. The text `npx (or node) is not on PATH` is kept for a program that
  cannot be started.
- A failed persistence is reported as `Name: message`; the original's is the child's stack, cut at
  300 UTF-16 units, which has Node's file lines. Output the child could not parse has no counterpart.
- An uncaught error prints its one line, without Node's stack.
- With `SMOKE_LOG_LEVEL` empty the original's logger throws at its first line. The port's logger
  does not: a call that gets as far as `fetch` sends nothing and fails with the logger's message, and
  a call that fails before that keeps its own error. The ChatGPT subscription's call sends first and
  logs what came of it: it fails with the logger's message after an answer, before a second try and
  after a token refresh, and keeps its own error otherwise.
- The smoke opens the log file with the first call. The original's opens when the script first waits,
  so `--list` and a run with nothing to call make its folder and no file.

## Differences that remain, in lower crates

- `sb-providers` holds a token count as a number. For a reply that leaves one out or sends it as a
  text, the original prints `?` or the text, the port `NaN`
  (`provider_smoke_test.rs`, `COUNTS_THE_PROVIDERS_LOSE`).

- `sb-log` opens its file at once. A call that fails before it waits for anything leaves an empty log
  file, where the original ends before its file is opened.
- `sb-providers` holds a reply's text as a text. For a `content` that is an array the original prints
  the provider's name and then counts the call as failed; the port prints `[object Object]`, exit 0.

## Platforms

- Nothing recorded depends on the system's words but the errors of the two `--json` writes, which are
  Node's. The rehearsal test is `cfg(unix)` (its fakes are shell); the smoke test does nothing on
  Windows.

- The cases marked `plain` need a user whom a file's mode refuses; as root the test names them and
  goes on (`setpriv --bounding-set -dac_override,-dac_read_search <test program>` runs them).
- `json-full-disk` runs where there is a `/dev/full`.

## Proof

- Recorded from the original with `rust/fixtures/sb-devtools/W11-COMPACT1/record.ts` (Node 26.15.0;
  `npx` and `git` are fakes, providers a local sink, nothing else reachable).
- `rust/fixtures/sb-devtools/W11-COMPACT1/ported-tests.txt`: neither script has a test of its own.
- By hand, both sides on this machine: `strada-dev first-run-rehearsal` with the built `strada`, with
  `STRADA_ENGINE=rust` and `=node`, and the original: all three PROVEN, exit 0.
