- Start: Sat Dec 26 04:47:41 UTC 2026

# Port record: W11-DEV1 (live provider checks, retrieval corpus and quality, memory index)

## Files

| Original (lines) | Rust (lines) | `strada-dev` command |
|---|---|---|
| `scripts/ci/live-verify-providers.mjs` (494) | `src/scripts/ci/live_verify_providers.rs` (934) | `live-verify-providers` |
| `scripts/ci/live-verify-weights.mjs` (526) | `src/scripts/ci/live_verify_weights.rs` (1234) and `network_guard.rs` (278) | `live-verify-weights` |
| `scripts/bench/make-corpus.mjs` (156) | `src/scripts/bench/make_corpus.rs` (336) | `make-corpus` |
| `scripts/bench/retrieval-quality.mjs` (470) | `src/scripts/bench/retrieval_quality.rs` (790) | `retrieval-quality` |
| `scripts/memory-index.mjs` (175) | `src/scripts/memory_index.rs` (587) | `memory-index` |

## Changes to lower crates (additive)

- `sb-log`: `create_logger_with_console(level, log_file, console)`; `create_logger` calls it with stdout.
  The provider check passes a console that redacts the key.
- `sb-unity`: `LocalModelRunner::fetch_weights_only` (the runner's private weights fetch, which the
  script reaches by name); `installer::fetch_weights` is `pub(super)`.
- `sb-unity`: `assets_local::set_env` is built into the product (it was a test hook). The weights
  check uses it where the script writes `process.env`, which the workspace does not allow.

- `sb-budget`: `tests/billed_call_tripwire_test.rs` allows the four provider calls of
  `live_verify_providers.rs`. The TypeScript tripwire scans `src/` only, so the script was never
  under it.

## Left out

- [W11-09] The direct-execution check (`live-verify-providers.mjs` 479-488, `live-verify-weights.mjs`
  513-522). Proof, run again: `grep -n -A8 "^function isDirectExecution" scripts -r` shows the same
  body in each, only the own-path name differing. A binary started by a symlinked path runs (tested
  for both commands).
- `runnerFetch` and `RUNNER_FETCH_METHODS`: they look the runner's methods up by name at run time.
  The command calls `fetch_weights_only`, so a missing method does not compile.
- The provider script's `setTimeout(() => process.exit(), 5000).unref()`: the command ends when its
  work does, so no socket kept alive can hold it.

## Checks that change meaning

- `dist/` must exist: kept in both live checks with the same text, although the binary loads nothing
  from it. `retrieval-quality` has no such check (the script fails on the import itself).
- The network guard is the system's, not replaced globals. Linux (x86_64, aarch64): a seccomp filter
  on the calling thread hands `socket`, `connect`, `execve`, `execveat`, `clone`, `clone3`, `fork` and
  `vfork` to a supervisor thread, which records the call and answers `EPERM`; the attempts listed are
  those names. macOS: `sandbox_init` denies network and new processes and reports nothing, so the
  attempt list there is always empty. Other systems: no guard, and the self-test says so.
- The five self-test probes keep the script's names; each does the nearest native thing.

## Await points

| Original async function | In the port |
|---|---|
| `checkCompletion` | `check_completion`: awaits `provider.chat` |
| `checkStream` | `check_stream`: awaits `provider.chat_stream` |
| `checkTool` | `check_tool`: awaits `provider.chat`, then `provider.chat` with the tool result |
| `verifyProvider` | `verify_provider`: awaits the three checks, one after another |
| `importDist` (both live checks) | no counterpart: the code is linked in |
| `main` (provider check) | a `fn`; its one wait, `verify_provider`, runs inside `sb_rt::run` |
| `selfTest` | `network_guard::self_test`, a `fn`: the probes are synchronous calls |
| `CheckRun.run` | a `fn`: of the six checks only the download waits |
| the download check | `LocalModelRunner::fetch_weights_only` inside `sb_rt::run`, on a thread of its own so that progress lines print as they arrive; the caller waits for it |
| `adoptPhase`, `main` (weights check) | `fn`s |
| `measure` (`retrieval-quality`) | a `fn`: it awaits only imports |

`make-corpus.mjs` and `memory-index.mjs` have no async function.

## Unsafe code and new dependencies

- `network_guard.rs` allows `unsafe_code` in its system modules: the seccomp filter and its
  notifications on Linux, `sandbox_init` on macOS. The standard library offers neither.
- `sb-devtools` gained `getrandom`, `hashlink`, `libm`, `sha2`, the workspace crates `sb-contracts`,
  `sb-unity`, `sb-providers`, `sb-retrieval`, and `async-trait` for tests.

## Platforms

- The guard test lists the recorded calls on Linux; on macOS the list is empty.
- The adoption cases (recorded and ported) need the guard: Linux x86_64 or aarch64, or macOS.
- The held-out tests, the process tests in `live_verify_weights.rs` and the replay of the recording
  are `cfg(unix)`.

## Proof

- Recorded from the original with `rust/fixtures/sb-devtools/W11-DEV1/record.ts` (Node 26.15.0, stub
  server and local sink only): library functions, the corpus for each size (compared byte for byte),
  the memory index, retrieval scores, the provider check's requests and output, the weights check.
- `rust/fixtures/sb-devtools/W11-DEV1/ported-tests.txt` lists every original case.

## Independent check

Both sides were run on held-out inputs. The differences found in this package are repaired, each with a
test (`tests/developer_checks_held_out_test.rs`, the end of `live_verify_weights.rs`,
`tests/memory_index_test.rs`).

Differences that remain, in lower crates this unit does not change:

- `sb-net`: with `NODE_USE_ENV_PROXY=1` Node sends through the proxy itself; the port connects directly.
- `sb-providers`: a tool call without an `id` is sent back as `"id":""`; the original leaves the field
  out.
- `sb-providers`: tool arguments that are not an object become `_rawArguments` (recorded in
  `RECORD-W3-PRV2.md`).

## Gates, on the tree with `origin/feat/rust-port` merged

Linux, Node 26.15.0: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` pass;
`cargo test`: 887 test groups, 10489 passed, 0 failed. `provider-key-literals.test.ts` passes.

## Not done here

- The live runs with real keys and the real Hugging Face hub.
- macOS: the sandbox guard module was type-checked for `aarch64-apple-darwin` on its own, never linked or
  run; the recorded and ported tests are to be run
  there.

- End: Sat Dec 26 07:15:26 UTC 2026
